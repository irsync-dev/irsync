//! How full this process's UDP sockets are, as the kernel reports it. The
//! sockets belong to a library that does not hand them out, so they are
//! found by the address they are bound to.

use std::net::SocketAddr;

use crate::UdpSocketUse;

/// The receive queues of this process's UDP sockets bound to `addrs`.
/// `None` where the system does not report them, or the report cannot be
/// read.
#[cfg(target_os = "linux")]
pub fn udp_socket_use(addrs: &[SocketAddr]) -> Option<Vec<UdpSocketUse>> {
    let v4 = std::fs::read_to_string("/proc/net/udp").ok()?;
    // Absent when the kernel has no IPv6.
    let v6 = std::fs::read_to_string("/proc/net/udp6").unwrap_or_default();
    Some(
        v4.lines()
            .chain(v6.lines())
            .filter_map(parse_proc_line)
            .filter(|u| addrs.iter().any(|a| same_addr(a, &u.addr)))
            .collect(),
    )
}

/// The receive queues of this process's UDP sockets bound to `addrs`.
/// `None` where the system does not report them, or the report cannot be
/// read.
#[cfg(target_os = "macos")]
pub fn udp_socket_use(addrs: &[SocketAddr]) -> Option<Vec<UdpSocketUse>> {
    Some(
        macos::socket_fds()?
            .into_iter()
            .filter_map(macos::udp_use)
            .filter(|u| addrs.iter().any(|a| same_addr(a, &u.addr)))
            .collect(),
    )
}

/// Not read on this system yet.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn udp_socket_use(_addrs: &[SocketAddr]) -> Option<Vec<UdpSocketUse>> {
    None
}

/// The same address and port; an IPv6 scope or flow label does not count,
/// since the kernel's report has none.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn same_addr(a: &SocketAddr, b: &SocketAddr) -> bool {
    a.ip() == b.ip() && a.port() == b.port()
}

/// One line of `/proc/net/udp` or `udp6`; `None` for the heading.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_line(line: &str) -> Option<UdpSocketUse> {
    let f: Vec<&str> = line.split_whitespace().collect();
    let (ip, port) = f.get(1)?.split_once(':')?;
    let (_, queued) = f.get(4)?.split_once(':')?;
    Some(UdpSocketUse {
        addr: SocketAddr::new(parse_proc_ip(ip)?, u16::from_str_radix(port, 16).ok()?),
        id: f.get(9)?.parse().ok()?,
        queued: u64::from_str_radix(queued, 16).ok()?,
        limit: None,
        drops: Some(f.get(12)?.parse().ok()?),
    })
}

/// An address as `/proc/net` prints it: each 32-bit word of the address in
/// memory, as a number in hex.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_ip(hex: &str) -> Option<std::net::IpAddr> {
    let word = |i: usize| {
        let w = hex.get(i * 8..i * 8 + 8)?;
        Some(u32::from_str_radix(w, 16).ok()?.to_ne_bytes())
    };
    match hex.len() {
        8 => Some(word(0)?.into()),
        32 => {
            let mut ip = [0u8; 16];
            for i in 0..4 {
                ip[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            Some(ip.into())
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::net::{IpAddr, SocketAddr};

    use nix::libc;

    use crate::UdpSocketUse;

    // From `<sys/proc_info.h>`; the `libc` crate has neither these nor
    // `struct socket_fdinfo`, whose fields are read by their offsets. The
    // layout is the same on arm64 and x86_64.
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const PROX_FDTYPE_SOCKET: u32 = 2;
    /// `sizeof(struct socket_fdinfo)`: the kernel returns this many bytes.
    const INFO_SIZE: usize = 792;
    const SOI_SO: usize = 160;
    const SOI_PROTOCOL: usize = 180;
    const SOI_FAMILY: usize = 184;
    /// `soi_rcv`: `sbi_cc`, `sbi_hiwat`, `sbi_mbcnt`, `sbi_mbmax`.
    const SOI_RCV: usize = 208;
    const INSI_LPORT: usize = 264 + 4;
    const INSI_LADDR: usize = 264 + 48;

    /// This process's descriptors that are sockets.
    pub fn socket_fds() -> Option<Vec<libc::c_int>> {
        let pid = libc::pid_t::try_from(std::process::id()).ok()?;
        let one = size_of::<libc::proc_fdinfo>();
        // SAFETY: a null buffer of size 0 asks for the size needed; nothing
        // is written.
        let need =
            unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        // Some room for descriptors opened in between; the rest wait for
        // the next call.
        let room = usize::try_from(need).ok().filter(|n| *n > 0)? / one + 32;
        let mut fds = vec![
            libc::proc_fdinfo {
                proc_fd: 0,
                proc_fdtype: 0,
            };
            room
        ];
        let size = libc::c_int::try_from(room * one).ok()?;
        // SAFETY: `fds` is writable for `size` bytes, and any bytes the
        // kernel writes make valid `proc_fdinfo` values (two integers).
        let got = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), size)
        };
        fds.truncate(usize::try_from(got).ok().filter(|n| *n > 0)? / one);
        Some(
            fds.iter()
                .filter(|f| f.proc_fdtype == PROX_FDTYPE_SOCKET)
                .map(|f| f.proc_fd)
                .collect(),
        )
    }

    /// The receive queue of `fd`, when it is (still) a UDP socket.
    pub fn udp_use(fd: libc::c_int) -> Option<UdpSocketUse> {
        let pid = libc::pid_t::try_from(std::process::id()).ok()?;
        let mut b = [0u8; INFO_SIZE];
        // SAFETY: `b` is writable for `INFO_SIZE` bytes, and the kernel
        // copies bytes out, so it needs no alignment. A descriptor closed
        // or reused meanwhile gives an error or another socket's figures,
        // which the caller tells apart by the address.
        let got = unsafe {
            libc::proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDSOCKETINFO,
                b.as_mut_ptr().cast(),
                INFO_SIZE as libc::c_int,
            )
        };
        // Any other size is a layout this code does not know.
        if usize::try_from(got) != Ok(INFO_SIZE) {
            return None;
        }
        let int = |at: usize| u32::from_ne_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        if int(SOI_PROTOCOL) != libc::IPPROTO_UDP as u32 {
            return None;
        }
        let ip: [u8; 16] = b[INSI_LADDR..INSI_LADDR + 16].try_into().ok()?;
        let ip: IpAddr = match int(SOI_FAMILY) as libc::c_int {
            // After 12 bytes of padding.
            libc::AF_INET => [ip[12], ip[13], ip[14], ip[15]].into(),
            libc::AF_INET6 => ip.into(),
            _ => return None,
        };
        // A network-order port in the first two bytes of an int.
        let port = u16::from_be_bytes([b[INSI_LPORT], b[INSI_LPORT + 1]]);
        let (bytes, max) = (u64::from(int(SOI_RCV)), u64::from(int(SOI_RCV + 4)));
        let (mem, mem_max) = (u64::from(int(SOI_RCV + 8)), u64::from(int(SOI_RCV + 12)));
        // The kernel drops at whichever limit is reached first: the bytes
        // queued, or the memory that holds them (many small packets).
        let (queued, limit) = if bytes * mem_max >= mem * max {
            (bytes, max)
        } else {
            (mem * max / mem_max.max(1), max)
        };
        Some(UdpSocketUse {
            addr: SocketAddr::new(ip, port),
            id: u64::from_ne_bytes(b[SOI_SO..SOI_SO + 8].try_into().ok()?),
            queued,
            limit: Some(limit),
            drops: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proc_line_gives_address_queue_and_drops() {
        let word = |ip: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(ip));
        let line = format!(
            " 1234: {}:1092 00000000:0000 07 00000000:007FF800 00:00000000 00000000  1000        0 567890 2 0000000000000000 16360",
            word([127, 0, 0, 1])
        );
        assert_eq!(
            parse_proc_line(&line),
            Some(UdpSocketUse {
                addr: "127.0.0.1:4242".parse().unwrap(),
                id: 567_890,
                queued: 8_386_560,
                limit: None,
                drops: Some(16_360),
            })
        );
        let v6 = [word([0; 4]), word([0; 4]), word([0; 4]), word([0, 0, 0, 1])].concat();
        assert_eq!(parse_proc_ip(&v6), Some("::1".parse().unwrap()));
    }

    #[test]
    fn a_heading_or_a_cut_line_is_skipped() {
        let heading = "   sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops";
        assert_eq!(parse_proc_line(heading), None);
        assert_eq!(parse_proc_line("  1: 0100007F:1092 00000000:0000 07"), None);
        assert_eq!(parse_proc_line(""), None);
    }

    /// A socket nobody reads, sent more than it can hold, reads as full;
    /// where the system counts them, with drops. Another socket is not
    /// reported.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_overfilled_socket_reads_as_full() {
        for local in ["127.0.0.1:0", "[::1]:0"] {
            let Ok(sock) = std::net::UdpSocket::bind(local) else {
                eprintln!("skipping: no {local} here");
                continue;
            };
            let addr = sock.local_addr().unwrap();
            let sender = std::net::UdpSocket::bind(local).unwrap();
            let one = |what: &str| {
                let all = udp_socket_use(&[addr]).expect("this system reports its sockets");
                assert_eq!(all.len(), 1, "{what}: {all:?}");
                all[0]
            };
            let empty = one("empty");
            assert_eq!((empty.addr, empty.queued), (addr, 0));
            for _ in 0..20_000 {
                // A full buffer may refuse on some systems; that is full too.
                let _ = sender.send_to(&[7; 1200], addr);
            }
            let full = one("full");
            assert_eq!(full.id, empty.id);
            assert!(full.queued > 100_000, "{full:?}");
            if let Some(limit) = full.limit {
                assert!(full.queued * 10 >= limit * 9, "{full:?}");
            }
            if let Some(drops) = full.drops {
                assert!(drops > 0, "{full:?}");
            }
        }
    }
}
