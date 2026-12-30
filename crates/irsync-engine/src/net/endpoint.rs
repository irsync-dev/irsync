//! Building the iroh endpoint used by both client and daemon.

use std::ffi::OsStr;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use crate::config::dial::Dial;
use crate::config::settings::{Ciphers, Congestion, DaemonSettings, Relay};

use iroh::address_lookup::{DnsAddressLookup, PkarrPublisher, PkarrResolver};
use iroh::endpoint::{
    presets, AckFrequencyConfig, BindError, BindOpts, IdleTimeout, InvalidSocketAddr,
    PortmapperConfig, QuicTransportConfig, VarInt,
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
    /// Local addresses to bind as well, each with the prefix length of its
    /// network. What goes to an address in that network is sent from there;
    /// everything else still leaves from the sockets above. Each gets the port
    /// of the socket bound to all addresses, so a peer sees one address and
    /// port whichever is used (#1303). An address that cannot be bound is left
    /// out.
    pub subnet_binds: Vec<(IpAddr, u8)>,
    /// iroh's UPnP/PCP/NAT-PMP port mapper.
    pub portmap: bool,
    /// The congestion controller for what this endpoint sends.
    pub congestion: Congestion,
    /// The ciphers on offer.
    pub ciphers: Ciphers,
    /// Ask the peer for one ACK per this many packets. The client's is its
    /// `ack_every` setting; the daemon asks for every packet (ADR-0024,
    /// decision 11).
    pub ack_every: u32,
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
            subnet_binds: Vec::new(),
            portmap: false,
            congestion: Congestion::default(),
            ciphers: Ciphers::default(),
            ack_every: 1,
        }
    }

    /// Whether `other` builds the same endpoint. Names every field, so a
    /// new one is not forgotten here.
    pub fn same_endpoint(&self, other: &EndpointOpts) -> bool {
        let EndpointOpts {
            secret,
            relay,
            dht,
            dns,
            mdns,
            publish,
            bind_addrs,
            subnet_binds,
            portmap,
            congestion,
            ciphers,
            ack_every,
        } = self;
        secret.public() == other.secret.public()
            && *relay == other.relay
            && (*dht, *dns, *mdns, *publish) == (other.dht, other.dns, other.mdns, other.publish)
            && *bind_addrs == other.bind_addrs
            && *subnet_binds == other.subnet_binds
            && *portmap == other.portmap
            && *congestion == other.congestion
            && *ciphers == other.ciphers
            && *ack_every == other.ack_every
    }
}

/// What most often keeps mDNS from starting.
const MDNS_PORT_HINT: &str = "Another program probably holds UDP port 5353 for itself.";

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("invalid bind address: {0}")]
    BindAddr(#[from] InvalidSocketAddr),
    #[error("binding endpoint: {0}")]
    Bind(#[from] BindError),
    /// mDNS cannot start and no other lookup is on.
    #[error(
        "mDNS cannot start, and no other lookup is on: {why}. {MDNS_PORT_HINT} \
         Free the port, or turn on another lookup: `irsync config set {table}.dns true`"
    )]
    OnlyMdns { why: String, table: &'static str },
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
/// is built with `prefer-post-quantum`. P-384 leads the classical groups
/// because a rustls server prefers it, whatever the client's order. A client
/// sends key shares for the hybrid and the first classical group only, so
/// with another group there such a server would have to ask again.
///
/// The ciphers: AES-256-GCM first, or ChaCha20-Poly1305 on a CPU without
/// AES instructions, where AES-GCM is slow. A daemon follows its client's
/// order, so this decides for the client only. A daemon with
/// [`Ciphers::Chacha20`] gets its way by leaving AES-256-GCM out; that is
/// why ChaCha20 always comes before AES-128-GCM.
pub fn crypto_provider(ciphers: Ciphers) -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(crypto_provider_for(
        irsync_platform::has_aes_instructions(),
        ciphers,
    ))
}

/// [`crypto_provider`] for a CPU with or without AES instructions.
fn crypto_provider_for(has_aes: bool, ciphers: Ciphers) -> rustls::crypto::CryptoProvider {
    use rustls::crypto::aws_lc_rs::{self, kx_group};
    use rustls::CipherSuite;
    let mut provider = aws_lc_rs::default_provider();
    provider.kx_groups = vec![
        kx_group::X25519MLKEM768,
        kx_group::SECP384R1,
        kx_group::X25519,
        kx_group::SECP256R1,
    ];
    let chacha20_first = !has_aes || ciphers == Ciphers::Chacha20;
    if ciphers == Ciphers::Chacha20 {
        // AES-128-GCM has to stay: QUIC's first packets use it.
        provider
            .cipher_suites
            .retain(|s| s.suite() != CipherSuite::TLS13_AES_256_GCM_SHA384);
    }
    // A stable sort: the TLS 1.2 ciphers (for HTTPS) keep their order.
    provider.cipher_suites.sort_by_key(|s| match s.suite() {
        CipherSuite::TLS13_CHACHA20_POLY1305_SHA256 if chacha20_first => 0,
        CipherSuite::TLS13_AES_256_GCM_SHA384 => 1,
        CipherSuite::TLS13_CHACHA20_POLY1305_SHA256 => 2,
        CipherSuite::TLS13_AES_128_GCM_SHA256 => 3,
        _ => 4,
    });
    provider
}

/// The key exchange group `conn`'s handshake agreed on, as rustls names it
/// (`X25519MLKEM768`, `secp384r1`); `None` if the connection does not say.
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

/// The client's `ack_every` when nothing sets it.
pub const DEFAULT_ACK_EVERY: u32 = 10;

/// Ask the peer for one ACK per `every` packets, and for every packet
/// within 1 ms.
///
/// The 1 ms matters for speed. A data stream holds one of the sender's send
/// permits until `stopped()` resolves, which is when the peer has ACKed
/// every byte (see `data_stream.rs`, where the permit is held across
/// `stopped()`). With the default delay of 25 ms all permits go idle
/// together and the sender stalls for the delay.
///
/// `every` matters for CPU: each ACK costs both sides work, and a peer
/// asked to ACK every packet may send one for every few it gets. A gap in
/// the packets is still reported at once when it is large enough for the
/// sender to treat the missing one as lost (`reordering_threshold`), so
/// waiting for more packets does not delay resending.
fn acks(every: u32) -> AckFrequencyConfig {
    let mut ack = AckFrequencyConfig::default();
    // The threshold is how many packets may wait without an ACK.
    ack.ack_eliciting_threshold(VarInt::from_u32(every.saturating_sub(1)));
    ack.max_ack_delay(Some(Duration::from_millis(1)));
    ack
}

/// The ACKs an endpoint asks of its peer: one per `every` packets, except
/// that the fault build takes `acks=` from `IRSYNC_NETSIM` to measure the
/// choices against each other.
fn ack_frequency(every: u32) -> Option<AckFrequencyConfig> {
    #[cfg(feature = "netsim")]
    if let Ok(Some(spec)) = crate::net::netsim::active() {
        return ack_frequency_for(spec.acks, every);
    }
    Some(acks(every))
}

/// The ACK config for one fault-build choice; `None` is the endpoint's own.
#[cfg(feature = "netsim")]
fn ack_frequency_for(
    choice: Option<crate::net::netsim::Acks>,
    every: u32,
) -> Option<AckFrequencyConfig> {
    use crate::net::netsim::Acks;
    match choice {
        None => Some(acks(every)),
        Some(Acks::Batched) => Some(acks(DEFAULT_ACK_EVERY)),
        Some(Acks::Immediate) => Some(acks(1)),
        Some(Acks::Gentle) => Some(acks(2)),
        Some(Acks::PeerDefault) => None,
    }
}

/// Bytes each stream may receive ahead of what the application has read.
const STREAM_WINDOW: u32 = 8 * MIB;

/// Data streams a peer may have open towards us at once. A sender frees a
/// `--parallel` slot once a stream's data is sent, while the stream itself
/// stays open about a round trip longer, until we acknowledge it; this limit,
/// four times the default of `--parallel`, leaves room for those (#1111).
pub const MAX_UNI_STREAMS: u32 = 1024;

/// QUIC transport tuned for bulk transfer: 60 s idle, 5 s keep-alive, large
/// windows, the congestion controller `congestion`, and an ACK for every
/// packet asked of the peer (see [`acks`]).
pub fn transport_config(congestion: Congestion) -> QuicTransportConfig {
    transport_config_with(STREAM_WINDOW, congestion, ack_frequency(1))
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
        .max_concurrent_uni_streams(VarInt::from_u32(MAX_UNI_STREAMS))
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
            ack_every: dial.ack_every,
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
        subnet_binds: Vec::new(),
        portmap: true,
        congestion: dial.congestion,
        ciphers: Ciphers::default(),
        ack_every: dial.ack_every,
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
        subnet_binds: Vec::new(),
        portmap: cfg.portmap,
        congestion: cfg.congestion,
        ciphers: cfg.ciphers,
        ack_every: 1,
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
    let acks = ack_frequency(opts.ack_every);
    let transport = transport_config_with(STREAM_WINDOW, opts.congestion, acks);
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
    let acks = ack_frequency_for(spec.acks, opts.ack_every);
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
    let acks = ack_frequency(opts.ack_every);
    let transport = transport_config_with(stream_window, opts.congestion, acks);
    build(
        opts,
        transport,
        #[cfg(feature = "netsim")]
        None,
    )
    .await
}

/// How long [`retry_relay_until_online`] first waits for a home relay
/// before it asks iroh to look again; each wait after doubles.
///
/// Longer than the 3 s iroh gives its own look: on a slow link the relay
/// often answers shortly after that, and asking again any sooner throws
/// that answer away. Over simulated 3G a first wait of 2 s made a start
/// 3 s slower on average; 5 s was the first that cost nothing (#1212).
const RELAY_RETRY_FIRST: Duration = Duration::from_secs(5);

/// Past this, [`retry_relay_until_online`] stops: iroh's own next look,
/// 20 to 26 s after its first, has come by then.
const RELAY_RETRY_UNTIL: Duration = Duration::from_secs(30);

/// Asks iroh to look for a home relay again, at 5, 15 and 35 s, until
/// `ep` has one or closes (#561).
///
/// iroh picks the home relay from a network report, which gives each
/// relay 3 s to answer. When none does, as on a busy machine or a slow
/// link, iroh waits 20 to 26 s for its next report, and until then nobody
/// can reach the endpoint through a relay. That is longer than
/// `ssh-setup` waits for a fresh daemon's relay, and longer than the first
/// dial to a paired server. iroh has no call to ask for a report, but a
/// change to the relay map starts one, and adding a relay that is already
/// there changes nothing else. `relays` must be the endpoint's relay map.
pub async fn retry_relay_until_online(ep: Endpoint, relays: RelayMap) {
    let mut waited = Duration::ZERO;
    let mut wait = RELAY_RETRY_FIRST;
    while waited < RELAY_RETRY_UNTIL {
        tokio::select! {
            () = ep.online() => return,
            _ = ep.closed() => return,
            () = tokio::time::sleep(wait) => {}
        }
        tracing::debug!(
            "no home relay after {:?}: asking iroh to look again",
            waited + wait
        );
        for url in relays.urls::<Vec<_>>() {
            if let Some(config) = relays.get(&url) {
                ep.insert_relay(url, config).await;
            }
        }
        waited += wait;
        wait *= 2;
    }
}

/// What to say when mDNS cannot start because of `why`. The endpoint does
/// without it when it has another lookup (#1322: TrueNAS keeps mDNS's port to
/// itself); with none, nobody would find the daemon, or the client nobody,
/// so that is an error.
fn without_mdns(opts: &EndpointOpts, why: &dyn std::fmt::Display) -> Result<String, NetError> {
    // Only the daemon publishes.
    let (table, effect) = if opts.publish {
        ("daemon", "clients cannot find this daemon through mDNS")
    } else {
        ("defaults", "irsync cannot find servers through mDNS")
    };
    if !opts.dns && !opts.dht {
        return Err(NetError::OnlyMdns {
            why: why.to_string(),
            table,
        });
    }
    Ok(format!(
        "going on without mDNS, so {effect}: {why}. {MDNS_PORT_HINT} \
         To turn mDNS off and hide this warning: `irsync config set {table}.mdns false`"
    ))
}

/// Whether `SSLKEYLOGFILE` (the value passed in) asks for a TLS key log:
/// any non-empty value does.
fn keylog_wanted(var: Option<&OsStr>) -> bool {
    var.is_some_and(|v| !v.is_empty())
}

/// [`build_endpoint`] on a runtime with a thread of its own, `irsync-net`,
/// for the daemon. iroh reads the UDP socket in a task it spawns when the
/// endpoint binds, on the runtime that binds it. On the daemon's own
/// runtime that task waits behind the session's tasks and blocking file
/// work, and on a machine with one CPU the socket's buffer overflowed while
/// it waited (#1111). Here the socket is read as soon as the thread runs.
/// The connections' own tasks stay where they are accepted.
pub async fn build_endpoint_on_own_thread(opts: EndpointOpts) -> Result<Endpoint, NetError> {
    static NET: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    let rt = NET.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("irsync-net")
            .enable_all()
            .build()
            .expect("a runtime with one thread")
    });
    match rt.spawn(build_endpoint(opts)).await {
        Ok(r) => r,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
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
    let relay_mode = match &opts.relay {
        Relay::Connect | Relay::Transfer => iroh::endpoint::default_relay_mode(),
        Relay::Url(url) => RelayMode::Custom(RelayMap::from(RelayUrl::from(url.clone()))),
        Relay::Disabled => RelayMode::Disabled,
    };
    let relays = relay_mode.relay_map();
    let builder = match &opts.relay {
        Relay::Disabled => Endpoint::builder(presets::Minimal),
        _ => Endpoint::builder(presets::N0),
    }
    .relay_mode(relay_mode);

    // Start from no lookups and add exactly what was asked for, so the N0
    // preset's own pkarr/DNS services are neither duplicated nor forced on.
    let mut builder = builder
        .keylog(keylog)
        .clear_address_lookup()
        .secret_key(opts.secret.clone())
        .crypto_provider(crypto_provider(opts.ciphers))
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
        // Built here, not by iroh, for which a failure ends the endpoint.
        match MdnsAddressLookup::builder()
            .advertise(opts.publish)
            .build(opts.secret.public())
        {
            Ok(mdns) => builder = builder.address_lookup(mdns),
            Err(e) => tracing::warn!("{}", without_mdns(&opts, &format!("{e:#}"))?),
        }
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
    for (ip, prefix_len) in &opts.subnet_binds {
        let bind = BindOpts::default()
            .set_prefix_len(*prefix_len)
            .set_is_required(false)
            .set_is_default_route(false);
        builder = builder.bind_addr_with_opts(SocketAddr::new(*ip, 0), bind)?;
    }
    if !opts.portmap {
        builder = builder.portmapper_config(PortmapperConfig::Disabled);
    }
    #[cfg(feature = "test-hooks")]
    if test_relay_insecure() {
        builder = builder.ca_tls_config(iroh::tls::CaTlsConfig::insecure_skip_verify());
    }

    let ep = builder.bind().await?;
    if !relays.is_empty() {
        tokio::spawn(retry_relay_until_online(ep.clone(), relays));
    }
    Ok(ep)
}

/// Test hook: whether `IRSYNC_TEST_RELAY_INSECURE=1` is set. Then the
/// endpoint takes any relay's certificate, so a test can run the binaries
/// through iroh's test relay, whose certificate is self-signed (#1286).
/// Only a build with `test-hooks` reads it; a release build never has
/// that feature (`packaging/dist/build.py`).
#[cfg(feature = "test-hooks")]
fn test_relay_insecure() -> bool {
    let on = std::env::var("IRSYNC_TEST_RELAY_INSECURE").is_ok_and(|v| v == "1");
    if on {
        tracing::warn!("IRSYNC_TEST_RELAY_INSECURE: taking any relay's certificate");
    }
    on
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
        let show = |a| format!("{:?}", ack_frequency_for(a, 1));
        for (acks, threshold) in [(Acks::Batched, 9), (Acks::Immediate, 0), (Acks::Gentle, 1)] {
            let shown = show(Some(acks));
            assert!(
                shown.contains(&format!("ack_eliciting_threshold: {threshold},")),
                "{shown}"
            );
            assert!(shown.contains("max_ack_delay: Some(1ms)"), "{shown}");
        }
        assert_eq!(show(None), show(Some(Acks::Immediate)));
        assert_eq!(
            format!("{:?}", ack_frequency_for(None, DEFAULT_ACK_EVERY)),
            show(Some(Acks::Batched))
        );
        assert_eq!(show(Some(Acks::PeerDefault)), "None");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::CipherSuite::{
        self, TLS13_AES_128_GCM_SHA256 as AES_128, TLS13_AES_256_GCM_SHA384 as AES_256,
        TLS13_CHACHA20_POLY1305_SHA256 as CHACHA20,
    };

    /// Options with only the lookups named here.
    fn lookups(dns: bool, dht: bool, publish: bool) -> EndpointOpts {
        EndpointOpts {
            dns,
            dht,
            mdns: true,
            publish,
            ..EndpointOpts::isolated(SecretKey::from_bytes(&[1; 32]))
        }
    }

    #[test]
    fn another_lookup_makes_up_for_mdns() {
        for (dns, dht) in [(true, true), (true, false), (false, true)] {
            let daemon = without_mdns(&lookups(dns, dht, true), &"Cannot bind").unwrap();
            assert!(daemon.contains("Cannot bind"), "{daemon}");
            assert!(daemon.contains("5353"), "{daemon}");
            assert!(daemon.contains("config set daemon.mdns false"), "{daemon}");
            let client = without_mdns(&lookups(dns, dht, false), &"Cannot bind").unwrap();
            assert!(
                client.contains("config set defaults.mdns false"),
                "{client}"
            );
        }
    }

    #[test]
    fn mdns_as_the_only_lookup_must_start() {
        let e = without_mdns(&lookups(false, false, true), &"Cannot bind").unwrap_err();
        let e = e.to_string();
        assert!(e.contains("Cannot bind"), "{e}");
        assert!(e.contains("config set daemon.dns true"), "{e}");
    }

    /// The TLS 1.3 ciphers on offer, in order.
    fn offered(has_aes: bool, ciphers: Ciphers) -> Vec<CipherSuite> {
        crypto_provider_for(has_aes, ciphers)
            .cipher_suites
            .iter()
            .filter(|s| s.tls13().is_some())
            .map(|s| s.suite())
            .collect()
    }

    #[test]
    fn the_cpu_decides_only_the_order_of_the_ciphers() {
        assert_eq!(offered(true, Ciphers::All), [AES_256, CHACHA20, AES_128]);
        assert_eq!(offered(false, Ciphers::All), [CHACHA20, AES_256, AES_128]);
    }

    #[test]
    fn chacha20_only_leaves_out_aes_256_on_any_cpu() {
        for has_aes in [true, false] {
            assert_eq!(offered(has_aes, Ciphers::Chacha20), [CHACHA20, AES_128]);
        }
    }

    /// A server key that needs no certificate: the handshake here ends
    /// before the client looks at one.
    #[derive(Debug)]
    struct Key(Arc<rustls::sign::CertifiedKey>);

    impl rustls::server::ResolvesServerCert for Key {
        fn resolve(
            &self,
            _: rustls::server::ClientHello<'_>,
        ) -> Option<Arc<rustls::sign::CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    /// A daemon with `daemon`'s provider, after it answered the first message
    /// of a client with `client`'s.
    fn answered(
        client: rustls::crypto::CryptoProvider,
        daemon: rustls::crypto::CryptoProvider,
    ) -> rustls::ServerConnection {
        use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
        // An Ed25519 key in PKCS #8 (RFC 8410): a fixed head, then its 32 bytes.
        let mut der = vec![
            0x30, 0x2e, 2, 1, 0, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 4, 0x22, 4, 0x20,
        ];
        der.extend([7; 32]);
        let key = daemon
            .key_provider
            .load_private_key(PrivatePkcs8KeyDer::from(der).into())
            .unwrap();
        let key = rustls::sign::CertifiedKey::new(vec![CertificateDer::from(vec![0])], key);
        let server = rustls::ServerConfig::builder_with_provider(Arc::new(daemon))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Key(Arc::new(key))));
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(client))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        let name = "daemon".try_into().unwrap();
        let mut client = rustls::ClientConnection::new(Arc::new(client), name).unwrap();
        let mut server = rustls::ServerConnection::new(Arc::new(server)).unwrap();
        let mut hello = Vec::new();
        client.write_tls(&mut hello).unwrap();
        server.read_tls(&mut hello.as_slice()).unwrap();
        server.process_new_packets().unwrap();
        server
    }

    /// The cipher that daemon picks.
    fn picked(
        client: rustls::crypto::CryptoProvider,
        daemon: rustls::crypto::CryptoProvider,
    ) -> CipherSuite {
        let server = answered(client, daemon);
        server.negotiated_cipher_suite().unwrap().suite()
    }

    #[test]
    fn the_slow_side_gets_chacha20() {
        let all = |has_aes| crypto_provider_for(has_aes, Ciphers::All);
        let only = |has_aes| crypto_provider_for(has_aes, Ciphers::Chacha20);
        // Two fast machines stay on AES-256.
        assert_eq!(picked(all(true), all(true)), AES_256);
        // A slow client decides by its order.
        assert_eq!(picked(all(false), all(true)), CHACHA20);
        // A slow daemon needs the setting to decide for a fast client.
        assert_eq!(picked(all(true), all(false)), AES_256);
        assert_eq!(picked(all(true), only(false)), CHACHA20);
    }

    /// A peer without the hybrid that lists X25519 first, as an irsync built
    /// on ring does. Our first message already holds the P-384 key share such
    /// a daemon picks, so dialling it costs no extra round trip. Its own first
    /// message holds only an X25519 share, and rustls prefers P-384, so we ask
    /// it again.
    #[test]
    fn only_a_dial_from_a_peer_without_the_hybrid_takes_an_extra_round_trip() {
        use rustls::crypto::aws_lc_rs::kx_group;
        use rustls::HandshakeKind::{Full, FullWithHelloRetryRequest};
        let ours = || crypto_provider_for(true, Ciphers::All);
        let old = || rustls::crypto::CryptoProvider {
            kx_groups: vec![kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1],
            ..ours()
        };
        assert_eq!(answered(ours(), ours()).handshake_kind(), Some(Full));
        let dialled = answered(ours(), old());
        assert_eq!(dialled.handshake_kind(), Some(Full));
        assert_eq!(
            dialled.negotiated_key_exchange_group().map(|g| g.name()),
            Some(rustls::NamedGroup::secp384r1)
        );
        assert_eq!(
            answered(old(), ours()).handshake_kind(),
            Some(FullWithHelloRetryRequest)
        );
    }

    /// A client with rustls's own order, as irsync had it before, still
    /// connects to a daemon that wants ChaCha20, on AES-128.
    #[test]
    fn a_client_with_the_old_order_still_connects() {
        let old = rustls::crypto::aws_lc_rs::default_provider();
        let only = crypto_provider_for(false, Ciphers::Chacha20);
        assert_eq!(picked(old, only), AES_128);
    }
}
