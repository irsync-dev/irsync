//! Direct socket addresses given by hand: `ip:port`, `[ipv6]:port` or
//! `host:port`, resolved with the system resolver.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;

/// A socket address as written in a config file or on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostPort {
    /// A numeric address, IPv6 in brackets.
    Ip(SocketAddr),
    /// A hostname, resolved when used.
    Name { host: String, port: u16 },
}

#[derive(Debug, thiserror::Error)]
#[error("invalid address {0:?}: expected ip:port, [ipv6]:port or host:port")]
pub struct AddrError(pub String);

impl FromStr for HostPort {
    type Err = AddrError;

    fn from_str(s: &str) -> Result<Self, AddrError> {
        if let Ok(addr) = s.parse::<SocketAddr>() {
            return Ok(HostPort::Ip(addr));
        }
        let bad = || AddrError(s.to_string());
        let (host, port) = s.rsplit_once(':').ok_or_else(bad)?;
        if host.is_empty() || host.contains([':', '[', ']']) {
            return Err(bad());
        }
        // `u16::from_str` accepts a leading `+`.
        if port.starts_with('+') {
            return Err(bad());
        }
        let port = port.parse::<u16>().map_err(|_| bad())?;
        Ok(HostPort::Name {
            host: host.to_string(),
            port,
        })
    }
}

impl fmt::Display for HostPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostPort::Ip(addr) => write!(f, "{addr}"),
            HostPort::Name { host, port } => write!(f, "{host}:{port}"),
        }
    }
}

impl<'de> serde::Deserialize<'de> for HostPort {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl HostPort {
    pub fn port(&self) -> u16 {
        match self {
            HostPort::Ip(addr) => addr.port(),
            HostPort::Name { port, .. } => *port,
        }
    }

    /// Every address the system resolver yields, in resolver order; an
    /// `Ip` yields itself.
    pub async fn resolve(&self) -> std::io::Result<Vec<SocketAddr>> {
        match self {
            HostPort::Ip(addr) => Ok(vec![*addr]),
            HostPort::Name { host, port } => Ok(tokio::net::lookup_host((host.as_str(), *port))
                .await?
                .collect()),
        }
    }
}

/// The sockets a client in isolated mode binds: for each IP version among
/// `dial`, the local address the system sends from to reach the first
/// address of that version, with port 0. Bound to one address, the client
/// offers the daemon only that one for extra paths, instead of every
/// interface it has. An IP version with no route is left out; the dial to
/// it would fail anyway.
pub fn source_binds(dial: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut binds = Vec::new();
    for v6 in [false, true] {
        let Some(first) = dial.iter().find(|a| a.is_ipv6() == v6) else {
            continue;
        };
        match source_ip(*first) {
            Ok(ip) => binds.push(SocketAddr::new(ip, 0)),
            Err(e) => tracing::debug!(%first, "no source address: {e}"),
        }
    }
    binds
}

/// This machine's addresses in its local networks, each with the length of
/// the network's prefix, for the sockets a client binds beside the ones
/// bound to all addresses ([`EndpointOpts::subnet_binds`]). Empty when the
/// system does not list its networks.
///
/// [`EndpointOpts::subnet_binds`]: crate::net::EndpointOpts::subnet_binds
pub fn subnet_binds() -> Vec<(IpAddr, u8)> {
    match crate::platform::local_nets() {
        Ok(nets) => pick_subnet_binds(&nets, source_ip),
        Err(e) => {
            tracing::debug!("local networks not listed: {e}");
            Vec::new()
        }
    }
}

/// [`subnet_binds`] for the addresses in `nets`. `source` says which address
/// the system sends from: an interface often has several in one network,
/// some of them expired.
fn pick_subnet_binds(
    nets: &[(IpAddr, u8)],
    source: impl Fn(SocketAddr) -> std::io::Result<IpAddr>,
) -> Vec<(IpAddr, u8)> {
    let mut seen = Vec::new();
    let mut binds = Vec::new();
    for &(ip, len) in nets {
        let link_local = match ip {
            IpAddr::V4(ip) => ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_unicast_link_local(),
        };
        let bits = if ip.is_ipv4() { 32 } else { 128 };
        if ip.is_loopback() || link_local || len == 0 || len >= bits {
            continue;
        }
        let net = (network(ip, len), len);
        let in_net = |&&(ip, l): &&(IpAddr, u8)| l == len && network(ip, len) == net.0;
        if seen.contains(&net) {
            continue;
        }
        seen.push(net);
        // Any other address in the network will do, and any port: looking
        // up the route sends nothing.
        match source(SocketAddr::new(neighbour(ip), 9)) {
            Ok(from) if network(from, len) == net.0 => {
                // iroh dials from the first that fits, but may move to a
                // path from any other address of this machine (#1303).
                binds.push((from, len));
                for other in nets.iter().filter(in_net) {
                    if !binds.contains(other) {
                        binds.push(*other);
                    }
                }
            }
            Ok(from) => tracing::debug!(%ip, len, %from, "network is routed elsewhere"),
            Err(e) => tracing::debug!(%ip, len, "no source address: {e}"),
        }
    }
    binds
}

/// The first address of the network that `ip` is in, whose prefix is `len`
/// bits long.
fn network(ip: IpAddr, len: u8) -> IpAddr {
    let len = u32::from(len);
    match ip {
        IpAddr::V4(ip) => {
            let mask = u32::MAX.checked_shl(32 - len.min(32)).unwrap_or(0);
            std::net::Ipv4Addr::from_bits(ip.to_bits() & mask).into()
        }
        IpAddr::V6(ip) => {
            let mask = u128::MAX.checked_shl(128 - len.min(128)).unwrap_or(0);
            std::net::Ipv6Addr::from_bits(ip.to_bits() & mask).into()
        }
    }
}

/// The address next to `ip`, in the same network unless that holds only one.
fn neighbour(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(ip) => std::net::Ipv4Addr::from_bits(ip.to_bits() ^ 1).into(),
        IpAddr::V6(ip) => std::net::Ipv6Addr::from_bits(ip.to_bits() ^ 1).into(),
    }
}

/// The local IP the system would send from to reach `to`. Connecting a UDP
/// socket only looks up the route; nothing is sent.
fn source_ip(to: SocketAddr) -> std::io::Result<IpAddr> {
    let any: SocketAddr = if to.is_ipv6() {
        (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
    } else {
        (std::net::Ipv4Addr::UNSPECIFIED, 0).into()
    };
    let sock = std::net::UdpSocket::bind(any)?;
    sock.connect(to)?;
    Ok(sock.local_addr()?.ip())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_binds_take_the_loopback_route() {
        let v4: SocketAddr = "127.0.0.1:4433".parse().unwrap();
        assert_eq!(source_binds(&[v4]), ["127.0.0.1:0".parse().unwrap()]);
    }

    #[test]
    fn source_binds_one_per_ip_version_from_the_first_of_each() {
        let dial: Vec<SocketAddr> = ["127.0.0.1:1", "127.0.0.2:2", "[::1]:3"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        let binds = source_binds(&dial);
        assert_eq!(binds[0], "127.0.0.1:0".parse().unwrap());
        // A host with IPv6 turned off has no route to ::1.
        if let Some(v6) = binds.get(1) {
            assert_eq!(*v6, "[::1]:0".parse().unwrap());
        }
        assert!(binds.len() <= 2);
    }

    fn nets(list: &[&str]) -> Vec<(IpAddr, u8)> {
        list.iter()
            .map(|n| {
                let (ip, len) = n.split_once('/').unwrap();
                (ip.parse().unwrap(), len.parse().unwrap())
            })
            .collect()
    }

    /// An interface often has several IPv6 addresses in one network, and iroh
    /// may pick a path from any of them. The one the system sends from comes
    /// first: iroh dials from the first that fits.
    #[test]
    fn subnet_binds_take_every_address_the_one_the_system_sends_from_first() {
        let have = nets(&[
            "10.0.0.5/24",
            "2001:db8::a/64",
            "2001:db8::b/64",
            "2001:db8::c/64",
        ]);
        let source = |to: SocketAddr| {
            Ok(match to {
                SocketAddr::V4(_) => "10.0.0.5".parse().unwrap(),
                SocketAddr::V6(_) => "2001:db8::b".parse().unwrap(),
            })
        };
        assert_eq!(
            pick_subnet_binds(&have, source),
            nets(&[
                "10.0.0.5/24",
                "2001:db8::b/64",
                "2001:db8::a/64",
                "2001:db8::c/64",
            ])
        );
    }

    /// Wi-Fi and a cable can be in the same network, and the list can name an
    /// address twice.
    #[test]
    fn subnet_binds_name_each_address_once() {
        let have = nets(&["10.0.0.5/24", "10.0.0.6/24", "10.0.0.5/24"]);
        let source = |_: SocketAddr| Ok("10.0.0.6".parse().unwrap());
        assert_eq!(
            pick_subnet_binds(&have, source),
            nets(&["10.0.0.6/24", "10.0.0.5/24"])
        );
    }

    /// Loopback needs no help, a link-local network is the same on every
    /// interface, a network of one address has nobody else in it, and a
    /// prefix of 0 would take over from the socket bound to all addresses.
    #[test]
    fn subnet_binds_leave_out_networks_a_socket_cannot_stand_for() {
        let have = nets(&[
            "127.0.0.1/8",
            "::1/128",
            "169.254.3.4/16",
            "fe80::1/64",
            "100.64.0.7/32",
            "2001:db8::7/128",
            "10.1.1.1/0",
        ]);
        let same = |to: SocketAddr| Ok(to.ip());
        assert_eq!(pick_subnet_binds(&have, same), []);
    }

    /// A VPN can take over the route to a local network: the system then
    /// sends from the VPN's address, and a socket bound to the other one
    /// would go past it.
    #[test]
    fn subnet_binds_leave_out_a_network_routed_elsewhere() {
        let have = nets(&["192.168.1.5/24", "10.0.0.5/24"]);
        let source = |to: SocketAddr| {
            if to.ip().to_string().starts_with("10.") {
                Err(std::io::Error::other("no route"))
            } else {
                Ok("100.64.0.7".parse().unwrap())
            }
        };
        assert_eq!(pick_subnet_binds(&have, source), []);
    }

    #[test]
    fn source_binds_of_nothing_is_nothing() {
        assert!(source_binds(&[]).is_empty());
    }
}
