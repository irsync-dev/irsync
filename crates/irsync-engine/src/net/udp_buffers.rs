//! What UDP buffer size the kernel grants irsync's sockets.
//!
//! iroh's `netwatch` asks for [`REQUESTED`] bytes on each UDP socket it
//! binds. A kernel caps that at its own limit (`net.core.rmem_max` and
//! `wmem_max` on Linux, `kern.ipc.maxsockbuf` on macOS and FreeBSD), and
//! Linux does so without an error. A socket of our own, asking for the same
//! size, shows what irsync's real sockets get.

use std::io;

/// The buffer size netwatch asks for: `SOCKET_BUFFER_SIZE` in
/// `netwatch` 0.20.2, `src/udp.rs`. Check it when netwatch changes.
pub const REQUESTED: u64 = 7 << 20;

/// The system a probe ran on, for the commands that raise its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOs {
    Linux,
    MacOs,
    FreeBsd,
    OtherUnix,
}

impl ProbeOs {
    /// The system this build runs on; `None` on Windows, which caps no
    /// UDP buffer.
    pub const CURRENT: Option<ProbeOs> = match crate::platform::Os::CURRENT {
        crate::platform::Os::Linux => Some(ProbeOs::Linux),
        crate::platform::Os::MacOs => Some(ProbeOs::MacOs),
        crate::platform::Os::FreeBsd => Some(ProbeOs::FreeBsd),
        crate::platform::Os::OtherUnix => Some(ProbeOs::OtherUnix),
        crate::platform::Os::Windows => None,
    };
}

/// What the kernel granted a UDP socket that asked for [`REQUESTED`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferProbe {
    /// Receive buffer, bytes.
    pub recv: u64,
    /// Send buffer, bytes.
    pub send: u64,
    pub os: ProbeOs,
}

impl BufferProbe {
    /// The kernel gave less than irsync asks for, in either direction.
    pub fn capped(&self) -> bool {
        self.recv < REQUESTED || self.send < REQUESTED
    }
}

/// What a socket can use, from what the kernel reports: Linux reports
/// twice what it reserved, for its own bookkeeping.
fn granted(readback: u64, os: ProbeOs) -> u64 {
    match os {
        ProbeOs::Linux => readback / 2,
        _ => readback,
    }
}

/// Probes a fresh UDP socket. `None` on Windows, which has no such cap,
/// and when no socket opens.
pub fn probe() -> Option<BufferProbe> {
    #[cfg(feature = "test-hooks")]
    if let Some(p) = probe_override() {
        return Some(p);
    }
    ProbeOs::CURRENT?;
    let p = probe_with(open_socket);
    tracing::debug!(?p, "UDP buffer probe");
    p
}

/// `IRSYNC_TEST_UDP_BUFFERS`: `uncapped`, or `RECV,SEND` in bytes (Linux).
#[cfg(feature = "test-hooks")]
fn probe_override() -> Option<BufferProbe> {
    let v = std::env::var("IRSYNC_TEST_UDP_BUFFERS").ok()?;
    let (recv, send) = match v.as_str() {
        "uncapped" => (REQUESTED, REQUESTED),
        s => {
            let (r, w) = s.split_once(',')?;
            (r.trim().parse().ok()?, w.trim().parse().ok()?)
        }
    };
    Some(BufferProbe {
        recv,
        send,
        os: ProbeOs::Linux,
    })
}

fn open_socket() -> io::Result<socket2::Socket> {
    use socket2::{Domain, Protocol, Socket, Type};
    Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
}

/// Asks the socket `open` makes for [`REQUESTED`] bytes each way and reads
/// back what it got. A refused size (macOS and FreeBSD refuse one above
/// `kern.ipc.maxsockbuf`) leaves the socket's current size, which is read.
fn probe_with(open: impl FnOnce() -> io::Result<socket2::Socket>) -> Option<BufferProbe> {
    let sock = match open() {
        Ok(s) => s,
        Err(e) => {
            tracing::debug!("UDP buffer probe: no socket: {e}");
            return None;
        }
    };
    let want = REQUESTED as usize;
    let _ = sock.set_recv_buffer_size(want);
    let _ = sock.set_send_buffer_size(want);
    let os = ProbeOs::CURRENT?;
    let read = |what: &str, got: io::Result<usize>| match got {
        Ok(n) => Some(granted(n as u64, os)),
        Err(e) => {
            tracing::debug!("UDP buffer probe: cannot read the {what} buffer size: {e}");
            None
        }
    };
    let recv = read("receive", sock.recv_buffer_size())?;
    let send = read("send", sock.send_buffer_size())?;
    Some(BufferProbe { recv, send, os })
}

impl BufferProbe {
    /// The probe as `HelloAck.socket_buffers` carries it.
    pub fn to_wire(&self) -> irsync_proto::v1::SocketBuffers {
        use irsync_proto::v1::socket_buffers::Os;
        let os = match self.os {
            ProbeOs::Linux => Os::Linux,
            ProbeOs::MacOs => Os::Macos,
            ProbeOs::FreeBsd => Os::Freebsd,
            ProbeOs::OtherUnix => Os::OtherUnix,
        };
        irsync_proto::v1::SocketBuffers {
            recv: self.recv,
            send: self.send,
            os: os as i32,
        }
    }

    /// The probe a daemon sent; `None` when it names no system.
    pub fn from_wire(w: &irsync_proto::v1::SocketBuffers) -> Option<BufferProbe> {
        use irsync_proto::v1::socket_buffers::Os;
        let os = match w.os() {
            Os::Unspecified => return None,
            Os::Linux => ProbeOs::Linux,
            Os::Macos => ProbeOs::MacOs,
            Os::Freebsd => ProbeOs::FreeBsd,
            Os::OtherUnix => ProbeOs::OtherUnix,
        };
        Some(BufferProbe {
            recv: w.recv,
            send: w.send,
            os,
        })
    }
}

/// Which machine a probe was taken on, as the warning names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Machine<'a> {
    /// The client printing the warning.
    ThisClient,
    /// The daemon a client synced with, by the name typed.
    Server(&'a str),
    /// The daemon logging its own probe.
    ThisDaemon,
}

/// The limit to suggest: 16 MiB leaves room for the kernel's bookkeeping
/// above [`REQUESTED`].
const FIX: u64 = 16 << 20;

/// The warning for a capped probe, one line each, without the
/// `irsync: warning: ` prefix; empty when the kernel granted enough.
/// `dropped` is how many packets that machine has lost to a full buffer,
/// where the warning is about them (ADR-0077).
pub fn warning_lines(p: &BufferProbe, m: Machine<'_>, dropped: Option<u64>) -> Vec<String> {
    if !p.capped() {
        return Vec::new();
    }
    let on = match m {
        Machine::Server(name) => name.to_string(),
        Machine::ThisClient | Machine::ThisDaemon => "this machine".to_string(),
    };
    // Linux caps a larger request at its limit, so the size read back is
    // the limit. macOS and FreeBSD refuse it, and what is read back is the
    // socket's default, often far below the limit: only what irsync got.
    let got = size(p.recv.min(p.send));
    let first = match p.os {
        ProbeOs::Linux => format!("the kernel on {on} limits UDP buffers to {got}"),
        _ => format!("the kernel on {on} gives UDP buffers only {got}"),
    };
    let lost = match dropped {
        None => String::new(),
        Some(1) => " and has dropped 1 packet".to_string(),
        Some(n) => format!(" and has dropped {} packets", grouped(n)),
    };
    let mut lines = vec![
        format!("{first}{lost}; irsync asks for {}.", size(REQUESTED)),
        format!(
            "On a link with a long round trip, such as across an ocean, that loses \
             packets and slows the sync down. To fix it on {on}:"
        ),
        match p.os {
            ProbeOs::Linux => {
                format!("  sudo sysctl -w net.core.rmem_max={FIX} net.core.wmem_max={FIX}")
            }
            _ => format!("  sudo sysctl -w kern.ipc.maxsockbuf={FIX}"),
        },
    ];
    // A daemon's sockets keep the size they got at startup. `irsync pair`
    // leaves a running daemon of the same build alone, so it is no fix; a
    // restart or SIGHUP (which binds new sockets) is.
    match m {
        Machine::Server(_) if p.os == ProbeOs::Linux => {
            lines.push("  then restart the daemon there: systemctl --user restart irsync".to_string())
        }
        Machine::Server(_) => lines.push(
            "  then restart the daemon there, or send it SIGHUP: kill -HUP $(pgrep -f 'irsync daemon')"
                .to_string(),
        ),
        Machine::ThisDaemon => lines.push("  then restart this daemon, or send it SIGHUP".to_string()),
        Machine::ThisClient => {}
    }
    lines.push("see \"Tune the kernel for long-distance links\" in the manual".to_string());
    lines
}

/// `n` with a comma between each three digits: `1,204`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `n` bytes in KiB below 1 MiB and in MiB from there, rounded down.
fn size(n: u64) -> String {
    if n < 1 << 20 {
        format!("{} KiB", n >> 10)
    } else {
        format!("{} MiB", n >> 20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn linux_readback_is_halved() {
        assert_eq!(granted(14_680_064, ProbeOs::Linux), 7_340_032);
        assert_eq!(granted(425_984, ProbeOs::Linux), 212_992);
    }

    #[test]
    fn bsd_readback_is_as_is() {
        assert_eq!(granted(7_340_032, ProbeOs::MacOs), 7_340_032);
        assert_eq!(granted(7_340_032, ProbeOs::FreeBsd), 7_340_032);
    }

    #[test]
    fn capped_below_requested() {
        let p = BufferProbe {
            recv: 212_992,
            send: REQUESTED,
            os: ProbeOs::Linux,
        };
        assert!(p.capped());
        let p = BufferProbe {
            recv: REQUESTED,
            send: 212_992,
            os: ProbeOs::Linux,
        };
        assert!(p.capped());
        let p = BufferProbe {
            recv: REQUESTED,
            send: REQUESTED,
            os: ProbeOs::Linux,
        };
        assert!(!p.capped());
    }

    #[test]
    fn probe_returns_none_when_socket_fails() {
        assert_eq!(probe_with(|| Err(io::Error::other("no socket"))), None);
    }

    #[cfg(unix)]
    #[test]
    fn real_probe_reads_something() {
        let p = probe_with(open_socket).expect("a UDP socket opens");
        assert!(p.recv > 0 && p.send > 0, "{p:?}");
    }

    fn capped_on(os: ProbeOs) -> BufferProbe {
        BufferProbe {
            recv: 212_992,
            send: 212_992,
            os,
        }
    }

    #[test]
    fn server_on_linux() {
        assert_eq!(
            warning_lines(&capped_on(ProbeOs::Linux), Machine::Server("aragorn"), None),
            [
                "the kernel on aragorn limits UDP buffers to 208 KiB; irsync asks for 7 MiB.",
                "On a link with a long round trip, such as across an ocean, that loses packets and slows the sync down. To fix it on aragorn:",
                "  sudo sysctl -w net.core.rmem_max=16777216 net.core.wmem_max=16777216",
                "  then restart the daemon there: systemctl --user restart irsync",
                "see \"Tune the kernel for long-distance links\" in the manual",
            ]
        );
    }

    #[test]
    fn this_client_on_linux() {
        assert_eq!(
            warning_lines(&capped_on(ProbeOs::Linux), Machine::ThisClient, None),
            [
                "the kernel on this machine limits UDP buffers to 208 KiB; irsync asks for 7 MiB.",
                "On a link with a long round trip, such as across an ocean, that loses packets and slows the sync down. To fix it on this machine:",
                "  sudo sysctl -w net.core.rmem_max=16777216 net.core.wmem_max=16777216",
                "see \"Tune the kernel for long-distance links\" in the manual",
            ]
        );
    }

    #[test]
    fn this_daemon_on_linux() {
        let lines = warning_lines(&capped_on(ProbeOs::Linux), Machine::ThisDaemon, None);
        assert_eq!(
            lines[0],
            "the kernel on this machine limits UDP buffers to 208 KiB; irsync asks for 7 MiB."
        );
        assert_eq!(lines[3], "  then restart this daemon, or send it SIGHUP");
        assert_eq!(lines.len(), 5);
    }

    #[test]
    fn server_on_macos_and_freebsd() {
        for os in [ProbeOs::MacOs, ProbeOs::FreeBsd] {
            let lines = warning_lines(&capped_on(os), Machine::Server("aragorn"), None);
            // What was read back is the socket's default, not the limit.
            assert_eq!(
                lines[0],
                "the kernel on aragorn gives UDP buffers only 208 KiB; irsync asks for 7 MiB."
            );
            assert_eq!(lines[2], "  sudo sysctl -w kern.ipc.maxsockbuf=16777216");
            assert_eq!(lines[3], "  then restart the daemon there, or send it SIGHUP: kill -HUP $(pgrep -f 'irsync daemon')");
        }
    }

    #[test]
    fn the_first_line_tells_the_drops() {
        let first = |os, dropped| {
            warning_lines(&capped_on(os), Machine::Server("aragorn"), Some(dropped)).remove(0)
        };
        assert_eq!(
            first(ProbeOs::Linux, 1_240_003),
            "the kernel on aragorn limits UDP buffers to 208 KiB and has dropped 1,240,003 packets; irsync asks for 7 MiB."
        );
        assert_eq!(
            first(ProbeOs::FreeBsd, 1),
            "the kernel on aragorn gives UDP buffers only 208 KiB and has dropped 1 packet; irsync asks for 7 MiB."
        );
        assert!(first(ProbeOs::MacOs, 999).contains(" dropped 999 packets;"));
        assert!(first(ProbeOs::MacOs, 1000).contains(" dropped 1,000 packets;"));
    }

    #[test]
    fn size_is_the_smaller_and_rounds_down() {
        let p = BufferProbe {
            recv: 3 << 20 | 5,
            send: REQUESTED,
            os: ProbeOs::Linux,
        };
        let lines = warning_lines(&p, Machine::ThisClient, None);
        assert!(
            lines[0].contains("limits UDP buffers to 3 MiB;"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn no_lines_when_not_capped() {
        let p = BufferProbe {
            recv: REQUESTED,
            send: REQUESTED,
            os: ProbeOs::Linux,
        };
        assert!(warning_lines(&p, Machine::Server("aragorn"), Some(3)).is_empty());
    }

    #[test]
    fn wire_round_trip() {
        for os in [
            ProbeOs::Linux,
            ProbeOs::MacOs,
            ProbeOs::FreeBsd,
            ProbeOs::OtherUnix,
        ] {
            let p = BufferProbe {
                recv: 212_992,
                send: REQUESTED,
                os,
            };
            assert_eq!(BufferProbe::from_wire(&p.to_wire()), Some(p));
        }
    }

    #[test]
    fn unspecified_os_reads_as_none() {
        let w = irsync_proto::v1::SocketBuffers {
            recv: 1,
            send: 1,
            os: 0,
        };
        assert_eq!(BufferProbe::from_wire(&w), None);
    }
}
