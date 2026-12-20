//! Building the iroh endpoint used by both client and daemon.

use std::ffi::OsStr;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use crate::config::dial::Dial;
use crate::config::settings::{Congestion, DaemonSettings, Relay};

use iroh::address_lookup::{DnsAddressLookup, PkarrPublisher, PkarrResolver};
use iroh::endpoint::{
    presets, AckFrequencyConfig, BindError, IdleTimeout, InvalidSocketAddr, PortmapperConfig,
    QuicTransportConfig, VarInt,
};
use iroh::{Endpoint, RelayMap, RelayMode, RelayUrl, SecretKey};
use iroh_mainline_address_lookup::DhtAddressLookup;
use iroh_mdns_address_lookup::MdnsAddressLookup;
use noq_proto::congestion::{Bbr3Config, ControllerFactory, CubicConfig};

const MIB: u32 = 1024 * 1024;

/// Everything needed to build an endpoint.
#[derive(Debug, Clone)]
pub struct EndpointOpts {
    pub secret: SecretKey,
    pub relay: Relay,
    /// Mainline DHT address lookup.
    pub dht: bool,
    /// n0 DNS / pkarr address lookup.
    pub dns: bool,
    /// Local-network mDNS address lookup.
    pub mdns: bool,
    /// Publish our address (daemon) or only resolve others (client). Applies to
    /// DHT and DNS publishing and also controls whether mDNS advertises us.
    pub publish: bool,
    /// Bind exactly these instead of iroh's unspecified IPv4/IPv6 defaults
    /// (tests use loopback). Empty keeps the defaults.
    pub bind_addrs: Vec<SocketAddr>,
    /// iroh's UPnP/PCP/NAT-PMP port mapper.
    pub portmap: bool,
    /// The congestion controller for what this endpoint sends.
    pub congestion: Congestion,
}

impl EndpointOpts {
    /// No relay, no lookups, no publishing, no port mapper, default binds:
    /// an endpoint that talks to nobody but the peers it is pointed at.
    pub fn isolated(secret: SecretKey) -> EndpointOpts {
        EndpointOpts {
            secret,
            relay: Relay::Disabled,
            dht: false,
            dns: false,
            mdns: false,
            publish: false,
            bind_addrs: Vec::new(),
            portmap: false,
            congestion: Congestion::default(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("invalid bind address: {0}")]
    BindAddr(#[from] InvalidSocketAddr),
    #[error("binding endpoint: {0}")]
    Bind(#[from] BindError),
    #[cfg(feature = "netsim")]
    #[error("{0:#}")]
    NetSim(anyhow::Error),
}

/// The TLS crypto provider of every endpoint: aws-lc-rs, offering the
/// `X25519MLKEM768` hybrid key exchange first. The hybrid keeps a recorded
/// connection safe from a future quantum computer as long as either X25519
/// or ML-KEM holds. A peer that does not know it (an irsync built on ring,
/// a relay, a lookup server) picks one of the classical groups after it.
///
/// The list is set here because rustls puts the hybrid first only when it
/// is built with `prefer-post-quantum`.
///
/// On a CPU without AES instructions, ChaCha20-Poly1305 is the first cipher:
/// AES-GCM is slow there. Only the order changes, never what is on offer.
/// A daemon follows its client's order, so this decides the cipher on the
/// client only.
pub fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(crypto_provider_for(irsync_platform::has_aes_instructions()))
}

/// [`crypto_provider`] for a CPU with or without AES instructions.
fn crypto_provider_for(has_aes: bool) -> rustls::crypto::CryptoProvider {
    use rustls::crypto::aws_lc_rs::{self, kx_group};
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![
        kx_group::X25519MLKEM768,
        kx_group::X25519,
        kx_group::SECP256R1,
        kx_group::SECP384R1,
    ];
    if !has_aes {
        // A stable sort: the others keep their order.
        provider
            .cipher_suites
            .sort_by_key(|s| s.suite() != rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256);
    }
    provider
}

/// The key exchange group `conn`'s handshake agreed on, as rustls names it
/// (`X25519MLKEM768`, `X25519`); `None` if the connection does not say.
pub fn key_exchange(conn: &iroh::endpoint::Connection) -> Option<String> {
    let data = conn.handshake_data()?;
    let data = data
        .downcast::<noq_proto::crypto::rustls::HandshakeData>()
        .ok()?;
    data.negotiated_key_exchange_group.map(|g| format!("{g:?}"))
}

/// Whether `conn`'s handshake agreed on the post-quantum hybrid
/// (`X25519MLKEM768`). False too when the connection does not say.
pub fn has_pq_key_exchange(conn: &iroh::endpoint::Connection) -> bool {
    conn.handshake_data()
        .and_then(|d| {
            d.downcast::<noq_proto::crypto::rustls::HandshakeData>()
                .ok()
        })
        .and_then(|d| d.negotiated_key_exchange_group)
        == Some(rustls::NamedGroup::X25519MLKEM768)
}

/// The close code and reason of a daemon that requires the hybrid key
/// exchange and did not get it. The code is the one for a rejected
/// connection, which every client takes as final; an older client prints
/// the reason after "the daemon closed the connection: ".
pub const PQ_REQUIRED_CLOSE: (u32, &[u8]) = (
    2,
    b"this daemon requires post-quantum key exchange; upgrade irsync on the client",
);

/// The close code and reason of a daemon whose relay setting holds syncs
/// off n0's relays, when no other path came within its `direct_timeout`.
/// The code is a rejected connection's, final for a client, unless the
/// daemon acknowledged a session earlier in the same run (then it is
/// redialled, as after a lost connection).
pub const DIRECT_REQUIRED_CLOSE: (u32, &[u8]) = (
    2,
    b"this daemon allows syncs only over a direct path, and none was found; its owner can set relay to transfer or to a relay of their own",
);

/// Ask the peer to ACK every packet, within 1 ms. A data stream holds one
/// of the sender's send permits until `stopped()` resolves, which is when
/// the peer has ACKed every byte (see `data_stream.rs`, where the permit is held
/// across `stopped()`). With the default delayed ACKs (every second packet
/// or 25 ms) all permits go idle together and the sender stalls for the
/// delay.
fn immediate_acks() -> AckFrequencyConfig {
    let mut ack = AckFrequencyConfig::default();
    ack.ack_eliciting_threshold(VarInt::from_u32(0));
    ack.max_ack_delay(Some(Duration::from_millis(1)));
    ack
}

/// The ACKs this endpoint asks of its peer: [`immediate_acks`], except
/// that the fault build takes `acks=` from `IRSYNC_NETSIM` to measure the
/// choices against each other.
fn ack_frequency() -> Option<AckFrequencyConfig> {
    #[cfg(feature = "netsim")]
    if let Ok(Some(spec)) = crate::net::netsim::active() {
        return ack_frequency_for(spec.acks);
    }
    Some(immediate_acks())
}

/// The ACK config for one fault-build choice; `None` is irsync's own.
#[cfg(feature = "netsim")]
fn ack_frequency_for(acks: Option<crate::net::netsim::Acks>) -> Option<AckFrequencyConfig> {
    use crate::net::netsim::Acks;
    match acks {
        None | Some(Acks::Immediate) => Some(immediate_acks()),
        Some(Acks::Gentle) => {
            let mut ack = AckFrequencyConfig::default();
            ack.max_ack_delay(Some(Duration::from_millis(1)));
            Some(ack)
        }
        Some(Acks::PeerDefault) => None,
    }
}

/// Bytes each stream may receive ahead of what the application has read.
const STREAM_WINDOW: u32 = 8 * MIB;

/// QUIC transport tuned for bulk transfer: 60 s idle, 5 s keep-alive, large
/// windows, the congestion controller `congestion`, and immediate ACKs
/// asked of the peer (see [`immediate_acks`]).
pub fn transport_config(congestion: Congestion) -> QuicTransportConfig {
    transport_config_with(STREAM_WINDOW, congestion, ack_frequency())
}

/// [`transport_config`] with each stream's receive window `stream_window`
/// bytes and the ACKs `acks` asked of the peer.
fn transport_config_with(
    stream_window: u32,
    congestion: Congestion,
    acks: Option<AckFrequencyConfig>,
) -> QuicTransportConfig {
    let controller: Arc<dyn ControllerFactory + Send + Sync> = match congestion {
        Congestion::Bbr => Arc::new(Bbr3Config::default()),
        Congestion::Cubic => Arc::new(CubicConfig::default()),
    };
    QuicTransportConfig::builder()
        .max_idle_timeout(Some(
            IdleTimeout::try_from(Duration::from_secs(60)).expect("60 s fits in an IdleTimeout"),
        ))
        .keep_alive_interval(Duration::from_secs(5))
        .receive_window(VarInt::from_u32(64 * MIB))
        .stream_receive_window(VarInt::from_u32(stream_window))
        .send_window(64 * u64::from(MIB))
        .max_concurrent_uni_streams(VarInt::from_u32(256))
        .max_concurrent_bidi_streams(VarInt::from_u32(8))
        .congestion_controller_factory(controller)
        .ack_frequency_config(acks)
        .build()
}

/// The client's endpoint options for `dial`. Any address in it means
/// isolated mode: no relay, no lookups, no port mapper.
pub fn client_endpoint_opts(secret: SecretKey, dial: &Dial) -> EndpointOpts {
    if !dial.address.is_empty() {
        return EndpointOpts {
            congestion: dial.congestion,
            ..EndpointOpts::isolated(secret)
        };
    }
    EndpointOpts {
        secret,
        relay: dial.relay.clone(),
        dht: dial.dht,
        dns: dial.dns,
        mdns: dial.mdns,
        publish: false,
        bind_addrs: Vec::new(),
        portmap: true,
        congestion: dial.congestion,
    }
}

/// The daemon's endpoint options from its settings; `bind_addrs` are the
/// already resolved `listen` sockets.
pub fn daemon_endpoint_opts(
    cfg: &DaemonSettings,
    secret: SecretKey,
    bind_addrs: Vec<SocketAddr>,
) -> EndpointOpts {
    EndpointOpts {
        secret,
        relay: cfg.relay.clone(),
        dht: cfg.discovery.dht,
        dns: cfg.discovery.dns,
        mdns: cfg.discovery.mdns,
        publish: true,
        bind_addrs,
        portmap: cfg.portmap,
        congestion: cfg.congestion,
    }
}

/// Builds and binds the endpoint speaking [`irsync_proto::ALPN`].
pub async fn build_endpoint(opts: EndpointOpts) -> Result<Endpoint, NetError> {
    #[cfg(feature = "netsim")]
    if let Some(spec) = crate::net::netsim::active().map_err(NetError::NetSim)? {
        use std::net::{Ipv4Addr, SocketAddrV4};
        crate::net::netsim::log_active(spec);
        let bind = opts
            .bind_addrs
            .iter()
            .find_map(|a| match a {
                SocketAddr::V4(a) => Some(*a),
                SocketAddr::V6(_) => None,
            })
            .unwrap_or(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
        let wire = crate::net::netsim::WireChoice::Udp(bind);
        return build_netsim_endpoint(opts, spec, wire).await;
    }
    let transport = transport_config(opts.congestion);
    build(
        opts,
        transport,
        #[cfg(feature = "netsim")]
        None,
    )
    .await
}

/// [`build_endpoint`] with every packet going through the fault layer for
/// `spec`, carried by `wire`, whatever `IRSYNC_NETSIM` says: no IP socket,
/// no relay.
#[cfg(feature = "netsim")]
pub async fn build_netsim_endpoint(
    opts: EndpointOpts,
    spec: &crate::net::netsim::Spec,
    wire: crate::net::netsim::WireChoice,
) -> Result<Endpoint, NetError> {
    let acks = ack_frequency_for(spec.acks);
    let transport = transport_config_with(STREAM_WINDOW, opts.congestion, acks);
    let custom = crate::net::netsim::transport(spec, wire);
    build(opts, transport, Some(custom)).await
}

/// Test hook: [`build_endpoint`] with each stream's receive window
/// `stream_window` bytes instead of 8 MiB, so a test can fill the buffers
/// between two sides with fewer bytes (for one, where paths must be short).
#[cfg(feature = "test-hooks")]
pub async fn build_endpoint_with_stream_window(
    opts: EndpointOpts,
    stream_window: u32,
) -> Result<Endpoint, NetError> {
    let transport = transport_config_with(stream_window, opts.congestion, ack_frequency());
    build(
        opts,
        transport,
        #[cfg(feature = "netsim")]
        None,
    )
    .await
}

/// Whether `SSLKEYLOGFILE` (the value passed in) asks for a TLS key log:
/// any non-empty value does.
fn keylog_wanted(var: Option<&OsStr>) -> bool {
    var.is_some_and(|v| !v.is_empty())
}

/// Binds the endpoint; with `netsim`, on that transport alone.
async fn build(
    opts: EndpointOpts,
    transport: QuicTransportConfig,
    #[cfg(feature = "netsim")] netsim: Option<Arc<dyn iroh::endpoint::transports::CustomTransport>>,
) -> Result<Endpoint, NetError> {
    let keyfile = std::env::var_os("SSLKEYLOGFILE");
    let keylog = keylog_wanted(keyfile.as_deref());
    if keylog {
        tracing::warn!(
            "writing TLS secrets to {} (SSLKEYLOGFILE)",
            keyfile.as_deref().unwrap_or_default().to_string_lossy()
        );
    }
    let builder = match &opts.relay {
        Relay::Connect | Relay::Transfer => Endpoint::builder(presets::N0),
        Relay::Url(url) => Endpoint::builder(presets::N0).relay_mode(RelayMode::Custom(
            RelayMap::from(RelayUrl::from(url.clone())),
        )),
        Relay::Disabled => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
    };

    // Start from no lookups and add exactly what was asked for, so the N0
    // preset's own pkarr/DNS services are neither duplicated nor forced on.
    let mut builder = builder
        .keylog(keylog)
        .clear_address_lookup()
        .secret_key(opts.secret.clone())
        .crypto_provider(crypto_provider())
        .alpns(vec![irsync_proto::ALPN.to_vec()])
        .transport_config(transport);

    if opts.dns {
        if opts.publish {
            builder = builder.address_lookup(PkarrPublisher::n0_dns());
        }
        builder = builder
            .address_lookup(PkarrResolver::n0_dns())
            .address_lookup(DnsAddressLookup::n0_dns());
    }
    if opts.dht {
        let dht = DhtAddressLookup::builder();
        let dht = if opts.publish {
            dht.secret_key(opts.secret.clone())
        } else {
            dht.no_publish()
        };
        builder = builder.address_lookup(dht);
    }
    if opts.mdns {
        builder = builder.address_lookup(MdnsAddressLookup::builder().advertise(opts.publish));
    }
    #[cfg(feature = "netsim")]
    if let Some(custom) = netsim {
        // Every packet goes through the fault layer: no IP socket, no relay.
        builder = builder
            .clear_ip_transports()
            .clear_relay_transports()
            .add_custom_transport(custom);
        if !opts.portmap {
            builder = builder.portmapper_config(PortmapperConfig::Disabled);
        }
        return Ok(builder.bind().await?);
    }
    if !opts.bind_addrs.is_empty() {
        builder = builder.clear_ip_transports();
        for addr in &opts.bind_addrs {
            builder = builder.bind_addr(*addr)?;
        }
    }
    if !opts.portmap {
        builder = builder.portmapper_config(PortmapperConfig::Disabled);
    }

    Ok(builder.bind().await?)
}

#[cfg(test)]
mod keylog_tests {
    use super::*;

    #[test]
    fn keylog_follows_the_variable() {
        assert!(!keylog_wanted(None));
        assert!(!keylog_wanted(Some(OsStr::new(""))));
        assert!(keylog_wanted(Some(OsStr::new("/tmp/k.log"))));
    }
}

#[cfg(all(test, feature = "netsim"))]
mod netsim_tests {
    use super::*;
    use crate::net::netsim::Acks;

    #[test]
    fn each_ack_choice_asks_the_peer_for_its_setting() {
        let show = |a| format!("{:?}", ack_frequency_for(a));
        let immediate = format!("{:?}", Some(immediate_acks()));
        assert!(
            immediate.contains("ack_eliciting_threshold: 0"),
            "{immediate}"
        );
        assert!(
            immediate.contains("max_ack_delay: Some(1ms)"),
            "{immediate}"
        );
        assert_eq!(show(None), immediate);
        assert_eq!(show(Some(Acks::Immediate)), immediate);
        let gentle = show(Some(Acks::Gentle));
        assert!(gentle.contains("ack_eliciting_threshold: 1"), "{gentle}");
        assert!(gentle.contains("max_ack_delay: Some(1ms)"), "{gentle}");
        assert_eq!(show(Some(Acks::PeerDefault)), "None");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::CipherSuite;

    fn ciphers(has_aes: bool) -> Vec<CipherSuite> {
        crypto_provider_for(has_aes)
            .cipher_suites
            .iter()
            .map(|s| s.suite())
            .collect()
    }

    #[test]
    fn chacha20_is_the_first_cipher_without_aes_instructions() {
        assert_eq!(
            ciphers(false)[..3],
            [
                CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
                CipherSuite::TLS13_AES_256_GCM_SHA384,
                CipherSuite::TLS13_AES_128_GCM_SHA256,
            ]
        );
    }

    #[test]
    fn aes_256_is_the_first_cipher_with_aes_instructions() {
        assert_eq!(
            ciphers(true)[..3],
            [
                CipherSuite::TLS13_AES_256_GCM_SHA384,
                CipherSuite::TLS13_AES_128_GCM_SHA256,
                CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
            ]
        );
    }

    #[test]
    fn the_cpu_changes_only_the_order_of_the_ciphers() {
        let (mut with, mut without) = (ciphers(true), ciphers(false));
        with.sort_by_key(|s| u16::from(*s));
        without.sort_by_key(|s| u16::from(*s));
        assert_eq!(with, without);
    }
}
