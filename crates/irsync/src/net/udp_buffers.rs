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
    /// The system this build runs on.
    pub const CURRENT: ProbeOs = if cfg!(target_os = "linux") {
        ProbeOs::Linux
    } else if cfg!(target_os = "macos") {
        ProbeOs::MacOs
    } else if cfg!(target_os = "freebsd") {
        ProbeOs::FreeBsd
    } else {
        ProbeOs::OtherUnix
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
    if cfg!(windows) {
        return None;
    }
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
    Some(BufferProbe { recv, send, os: ProbeOs::Linux })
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
    let os = ProbeOs::CURRENT;
    let recv = granted(sock.recv_buffer_size().ok()? as u64, os);
    let send = granted(sock.send_buffer_size().ok()? as u64, os);
    Some(BufferProbe { recv, send, os })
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
        let p = BufferProbe { recv: 212_992, send: REQUESTED, os: ProbeOs::Linux };
        assert!(p.capped());
        let p = BufferProbe { recv: REQUESTED, send: 212_992, os: ProbeOs::Linux };
        assert!(p.capped());
        let p = BufferProbe { recv: REQUESTED, send: REQUESTED, os: ProbeOs::Linux };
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
}
