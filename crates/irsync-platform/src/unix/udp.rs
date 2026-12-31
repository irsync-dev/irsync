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

/// The receive queues of this process's UDP sockets bound to `addrs`.
/// `None` where the system does not report them, or the report cannot be
/// read.
#[cfg(target_os = "freebsd")]
pub fn udp_socket_use(addrs: &[SocketAddr]) -> Option<Vec<UdpSocketUse>> {
    Some(
        freebsd::socket_fds()?
            .into_iter()
            .filter_map(freebsd::udp_use)
            .filter(|u| addrs.iter().any(|a| same_addr(a, &u.addr)))
            .collect(),
    )
}

/// Not read on this system yet.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
pub fn udp_socket_use(_addrs: &[SocketAddr]) -> Option<Vec<UdpSocketUse>> {
    None
}

/// The datagrams this machine did not deliver because a socket's receive
/// queue was full, since it started: the kernel's `udps_fullsock`. It
/// counts every program's sockets together, so a rise is this process's
/// only while its own queue is full (ADR-0077).
/// `None` when the kernel's answer is too short to hold it.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub fn udp_full_drops() -> Option<u64> {
    use nix::libc;

    // `struct udpstat` in `<netinet/udp_var.h>`: `udps_fullsock` is the
    // seventh field of 32 bits on macOS, and the eighth of 64 on FreeBSD.
    #[cfg(target_os = "macos")]
    const AT: usize = 6 * 4;
    #[cfg(target_os = "macos")]
    const WIDTH: usize = 4;
    #[cfg(target_os = "freebsd")]
    const AT: usize = 7 * 8;
    #[cfg(target_os = "freebsd")]
    const WIDTH: usize = 8;

    let mut b = [0u8; 1024];
    let mut len = b.len();
    // SAFETY: `b` is writable for `len` bytes, the name is a C string, and
    // no new value is set. The kernel copies bytes out, so `b` needs no
    // alignment, and it sets `len` to what it wrote.
    let rc = unsafe {
        libc::sysctlbyname(
            c"net.inet.udp.stats".as_ptr(),
            b.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len < AT + WIDTH {
        return None;
    }
    let mut n = [0u8; 8];
    n[..WIDTH].copy_from_slice(&b[AT..AT + WIDTH]);
    Some(if WIDTH == 4 {
        u64::from(u32::from_ne_bytes([n[0], n[1], n[2], n[3]]))
    } else {
        u64::from_ne_bytes(n)
    })
}

/// `None`: Linux counts the drops of each socket, and the others are not
/// read.
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
pub fn udp_full_drops() -> Option<u64> {
    None
}

/// The same address and port; an IPv6 scope or flow label does not count,
/// since the kernel's report has none.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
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

#[cfg(target_os = "freebsd")]
mod freebsd {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    use nix::libc;

    use crate::UdpSocketUse;

    /// This process's descriptors that are sockets, from the
    /// `kern.proc.filedesc` sysctl: a row of `struct kinfo_file`, each as
    /// long as its first field says.
    pub fn socket_fds() -> Option<Vec<libc::c_int>> {
        let pid = libc::c_int::try_from(std::process::id()).ok()?;
        let mib = [
            libc::CTL_KERN,
            libc::KERN_PROC,
            libc::KERN_PROC_FILEDESC,
            pid,
        ];
        let mut need: libc::size_t = 0;
        // SAFETY: a null buffer asks for the size needed, which goes into
        // `need`; nothing else is written.
        let rc = unsafe {
            libc::sysctl(
                mib.as_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &raw mut need,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        // Some room for descriptors opened in between; the rest wait for
        // the next call.
        let mut b = vec![0u8; need + need / 3 + 4096];
        let mut len: libc::size_t = b.len();
        // SAFETY: `b` is writable for `len` bytes. The kernel copies bytes
        // out, so `b` needs no alignment, and sets `len` to what it wrote.
        let rc = unsafe {
            libc::sysctl(
                mib.as_ptr(),
                mib.len() as libc::c_uint,
                b.as_mut_ptr().cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        Some(socket_fds_in(b.get(..len)?))
    }

    /// The socket descriptors in a row of `struct kinfo_file`, which starts
    /// with `kf_structsize`, `kf_type` and `kf_fd`, an `int` each.
    pub(super) fn socket_fds_in(mut rows: &[u8]) -> Vec<libc::c_int> {
        let int = |b: &[u8], at: usize| {
            let four: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
            Some(libc::c_int::from_ne_bytes(four))
        };
        let mut fds = Vec::new();
        while let (Some(size), Some(kind), Some(fd)) = (int(rows, 0), int(rows, 4), int(rows, 8)) {
            // A descriptor below zero is not one: the working directory,
            // the program's text and the like.
            if kind == libc::KF_TYPE_SOCKET && fd >= 0 {
                fds.push(fd);
            }
            let Some(rest) = usize::try_from(size)
                .ok()
                .filter(|n| *n >= 12)
                .and_then(|n| rows.get(n..))
            else {
                break;
            };
            rows = rest;
        }
        fds
    }

    /// An `int` socket option of `fd`.
    fn option(fd: libc::c_int, name: libc::c_int) -> Option<libc::c_int> {
        let mut v: libc::c_int = 0;
        let mut len = size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: `v` is writable for `len` bytes, the size of the `int`
        // these options hold. A descriptor closed or reused meanwhile gives
        // an error or another socket's value, which the caller tells apart
        // by the address.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                name,
                (&raw mut v).cast(),
                &raw mut len,
            )
        };
        (rc == 0).then_some(v)
    }

    /// The address `fd` is bound to, when it is an IPv4 or IPv6 socket.
    fn bound_to(fd: libc::c_int) -> Option<SocketAddr> {
        // SAFETY: all zeros is a valid `sockaddr_storage`.
        let mut ss: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: `ss` is writable for `len` bytes and large enough for
        // any address.
        let rc = unsafe { libc::getsockname(fd, (&raw mut ss).cast(), &raw mut len) };
        if rc != 0 {
            return None;
        }
        match libc::c_int::from(ss.ss_family) {
            libc::AF_INET => {
                // SAFETY: the kernel wrote a `sockaddr_in` for this family,
                // and `sockaddr_storage` is at least as large and as
                // strictly aligned.
                let a: libc::sockaddr_in = unsafe { std::ptr::read((&raw const ss).cast()) };
                let ip = Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes());
                Some(SocketAddr::new(ip.into(), u16::from_be(a.sin_port)))
            }
            libc::AF_INET6 => {
                // SAFETY: as above, for a `sockaddr_in6`.
                let a: libc::sockaddr_in6 = unsafe { std::ptr::read((&raw const ss).cast()) };
                let ip = Ipv6Addr::from(a.sin6_addr.s6_addr);
                Some(SocketAddr::new(ip.into(), u16::from_be(a.sin6_port)))
            }
            _ => None,
        }
    }

    /// The receive queue of `fd`, when it is (still) a UDP socket.
    pub fn udp_use(fd: libc::c_int) -> Option<UdpSocketUse> {
        if option(fd, libc::SO_TYPE)? != libc::SOCK_DGRAM {
            return None;
        }
        let addr = bound_to(fd)?;
        let mut queued: libc::c_int = 0;
        // SAFETY: `FIONREAD` writes one `int`, into `queued`.
        let rc = unsafe { libc::ioctl(fd, libc::FIONREAD, &raw mut queued) };
        if rc != 0 {
            return None;
        }
        Some(UdpSocketUse {
            addr,
            // The descriptor: a socket bound again gets its drops from the
            // machine's counter, which needs no socket told apart.
            id: u64::try_from(fd).ok()?,
            queued: u64::try_from(queued).ok()?,
            limit: Some(u64::try_from(option(fd, libc::SO_RCVBUF)?).ok()?),
            drops: None,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_socket_descriptors_are_listed() {
            let row = |size: i32, kind: i32, fd: i32| {
                let mut b = vec![0u8; size as usize];
                for (at, v) in [(0, size), (4, kind), (8, fd)] {
                    b[at..at + 4].copy_from_slice(&v.to_ne_bytes());
                }
                b
            };
            let rows = [
                row(64, 1, 0),
                row(200, libc::KF_TYPE_SOCKET, 7),
                row(16, libc::KF_TYPE_SOCKET, -1),
                row(12, libc::KF_TYPE_SOCKET, 9),
            ]
            .concat();
            assert_eq!(socket_fds_in(&rows), [7, 9]);
            // A row cut short, or one that claims no length, ends the list.
            assert_eq!(socket_fds_in(&rows[..70]), []);
            assert_eq!(socket_fds_in(&row(12, libc::KF_TYPE_SOCKET, 3)[..11]), []);
            let mut endless = row(12, libc::KF_TYPE_SOCKET, 3);
            endless[..4].copy_from_slice(&0i32.to_ne_bytes());
            assert_eq!(socket_fds_in(&endless), [3]);
        }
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
    /// where the system counts them, with drops, of the socket or of the
    /// machine. Another socket is not reported.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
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
            let machine = udp_full_drops();
            assert_eq!(machine.is_some(), cfg!(not(target_os = "linux")));
            for _ in 0..20_000 {
                // A full buffer may refuse on some systems; that is full too.
                let _ = sender.send_to(&[7; 1200], addr);
            }
            let full = one("full");
            assert_eq!(full.id, empty.id);
            // FreeBSD's sockets start at 42,080 bytes.
            assert!(full.queued > 30_000, "{full:?}");
            if let Some(limit) = full.limit {
                assert!(full.queued * 10 >= limit * 9, "{full:?}");
            }
            if let Some(drops) = full.drops {
                assert!(drops > 0, "{full:?}");
            }
            if let Some(before) = machine {
                assert!(udp_full_drops() > Some(before), "{before}");
            }
        }
    }
}
