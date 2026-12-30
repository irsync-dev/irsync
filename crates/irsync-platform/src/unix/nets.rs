//! The networks this machine is on, as its interfaces' addresses say.

use std::io;
use std::net::IpAddr;

use nix::ifaddrs::getifaddrs;
use nix::net::if_::InterfaceFlags;
use nix::sys::socket::SockaddrStorage;

/// Every address of an interface that is up, with the length of its
/// network's prefix: `192.168.1.5` and 24.
pub fn local_nets() -> io::Result<Vec<(IpAddr, u8)>> {
    Ok(getifaddrs()
        .map_err(super::errno_of)?
        .filter(|i| i.flags.contains(InterfaceFlags::IFF_UP))
        .filter_map(|i| {
            let len = match ip_of(i.netmask.as_ref()?)? {
                IpAddr::V4(m) => m.to_bits().leading_ones(),
                IpAddr::V6(m) => m.to_bits().leading_ones(),
            };
            Some((ip_of(i.address.as_ref()?)?, u8::try_from(len).ok()?))
        })
        .collect())
}

/// The IP address in `addr`; `None` for another kind, such as a hardware
/// address.
fn ip_of(addr: &SockaddrStorage) -> Option<IpAddr> {
    match (addr.as_sockaddr_in(), addr.as_sockaddr_in6()) {
        (Some(v4), _) => Some(v4.ip().into()),
        (_, Some(v6)) => Some(v6.ip().into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loopback_network_is_listed_with_its_prefix() {
        let nets = local_nets().unwrap();
        assert!(
            nets.contains(&("127.0.0.1".parse().unwrap(), 8)),
            "{nets:?}"
        );
    }
}
