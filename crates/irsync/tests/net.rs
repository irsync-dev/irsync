mod common;

use std::io;

use common::{connect_pair, loopback_pair, within};
use iroh::SecretKey;
use irsync_engine::net::frame::{encode_prefix, read_msg, write_msg, MAX_FRAME};
use irsync_engine::net::EndpointOpts;
use irsync_proto::v1::{Hello, HelloAck};
use irsync_proto::{ALPN, PROTOCOL_VERSION};

#[tokio::test(flavor = "multi_thread")]
async fn two_local_endpoints_exchange_hello() {
    let (a, b) = loopback_pair().await;
    let (client, server) = connect_pair(&b, &a).await;

    assert_eq!(server.alpn(), ALPN);
    assert_eq!(client.alpn(), ALPN);
    assert_eq!(server.remote_id(), b.id());
    assert_eq!(client.remote_id(), a.id());

    let responder = tokio::spawn(async move {
        let (mut send, mut recv) = within(server.accept_bi()).await.expect("accept_bi");
        let hello: Hello = within(read_msg(&mut recv))
            .await
            .unwrap()
            .expect("hello frame");
        let ack = HelloAck {
            session_id: vec![7; 16],
            resumed: false,
            build: None,
            single_name: vec![],
            platform: irsync_proto::v1::PlatformFamily::Unix as i32,
            socket_buffers: None,
        };
        write_msg(&mut send, &ack).await.unwrap();
        send.finish().unwrap();
        // Client finishes its side after reading the ack: clean EOF.
        assert!(within(read_msg::<Hello, _>(&mut recv))
            .await
            .unwrap()
            .is_none());
        hello
    });

    let hello = Hello {
        protocol_version: PROTOCOL_VERSION,
        platform: irsync_proto::v1::PlatformFamily::Unix as i32,
        request: Some(irsync_proto::v1::hello::Request::Probe(
            irsync_proto::v1::Probe {
                path: b"photos/2026/oct".to_vec(),
            },
        )),
        ..Default::default()
    };
    let (mut send, mut recv) = client.open_bi().await.expect("open_bi");
    write_msg(&mut send, &hello).await.unwrap();
    let ack: HelloAck = within(read_msg(&mut recv))
        .await
        .unwrap()
        .expect("ack frame");
    send.finish().unwrap();
    assert!(within(read_msg::<HelloAck, _>(&mut recv))
        .await
        .unwrap()
        .is_none());

    assert_eq!(ack.session_id, vec![7; 16]);
    assert_eq!(within(responder).await.unwrap(), hello);

    client.close(0u32.into(), b"done");
    a.close().await;
    b.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn oversize_frame_rejected() {
    let (a, b) = loopback_pair().await;
    let (client, server) = connect_pair(&b, &a).await;

    let (mut send, _recv) = client.open_bi().await.unwrap();
    let mut prefix = Vec::new();
    encode_prefix(MAX_FRAME + 1, &mut prefix);
    send.write_all(&prefix).await.unwrap();
    send.write_all(&[0u8; 64]).await.unwrap();

    let (_send, mut recv) = within(server.accept_bi()).await.unwrap();
    let err = within(read_msg::<Hello, _>(&mut recv)).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    client.close(0u32.into(), b"done");
    a.close().await;
    b.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn eof_returns_none() {
    let (a, b) = loopback_pair().await;
    let (client, server) = connect_pair(&b, &a).await;

    // Stream 1: one complete frame, then a clean finish -> Some, then None.
    let (mut send, _r1) = client.open_bi().await.unwrap();
    let hello = Hello {
        protocol_version: PROTOCOL_VERSION,
        platform: irsync_proto::v1::PlatformFamily::Unix as i32,
        ..Default::default()
    };
    write_msg(&mut send, &hello).await.unwrap();
    send.finish().unwrap();
    let (_s1, mut recv) = within(server.accept_bi()).await.unwrap();
    assert_eq!(
        within(read_msg::<Hello, _>(&mut recv)).await.unwrap(),
        Some(hello)
    );
    assert_eq!(within(read_msg::<Hello, _>(&mut recv)).await.unwrap(), None);

    // Stream 2: EOF mid-prefix is an error, not a clean end.
    let (mut send, _r2) = client.open_bi().await.unwrap();
    send.write_all(&[0x80]).await.unwrap();
    send.finish().unwrap();
    let (_s2, mut recv) = within(server.accept_bi()).await.unwrap();
    let err = within(read_msg::<Hello, _>(&mut recv)).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

    // Stream 3: EOF mid-body is an error too.
    let (mut send, _r3) = client.open_bi().await.unwrap();
    let mut prefix = Vec::new();
    encode_prefix(10, &mut prefix);
    send.write_all(&prefix).await.unwrap();
    send.write_all(&[1, 2, 3]).await.unwrap();
    send.finish().unwrap();
    let (_s3, mut recv) = within(server.accept_bi()).await.unwrap();
    let err = within(read_msg::<Hello, _>(&mut recv)).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);

    client.close(0u32.into(), b"done");
    a.close().await;
    b.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn binds_each_requested_socket_and_reports_real_ports() {
    let mut opts = EndpointOpts::isolated(SecretKey::generate());
    opts.bind_addrs = vec!["127.0.0.1:0".parse().unwrap(), "[::1]:0".parse().unwrap()];
    let ep = irsync_engine::net::build_endpoint(opts).await.unwrap();
    let bound = ep.bound_sockets();
    assert_eq!(bound.len(), 2, "{bound:?}");
    assert!(
        bound.iter().all(|a| a.ip().is_loopback() && a.port() != 0),
        "{bound:?}"
    );
    assert!(bound.iter().any(|a| a.is_ipv4()) && bound.iter().any(|a| a.is_ipv6()));
    ep.close().await;
}

/// A peer in the network of a `subnet_binds` address is dialled from the
/// socket bound to that address, not from the one bound to all of them,
/// which costs macOS several times the CPU (#1106). An address this machine
/// does not have is left out.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_in_a_bound_network_is_dialled_from_its_socket() {
    let server = irsync_engine::net::build_endpoint(common::offline_opts())
        .await
        .unwrap();
    let mut opts = EndpointOpts::isolated(SecretKey::generate());
    opts.subnet_binds = vec![
        ("127.0.0.1".parse().unwrap(), 8),
        ("192.0.2.1".parse().unwrap(), 24),
    ];
    let client = irsync_engine::net::build_endpoint(opts).await.unwrap();
    let bound = client.bound_sockets();
    assert!(
        bound.iter().any(|a| a.is_ipv4() && a.ip().is_unspecified()),
        "{bound:?}"
    );
    assert!(
        !bound.iter().any(|a| a.ip().to_string() == "192.0.2.1"),
        "{bound:?}"
    );
    let own = bound
        .iter()
        .find(|a| a.ip().is_loopback())
        .copied()
        .unwrap_or_else(|| panic!("no socket on 127.0.0.1: {bound:?}"));

    let (_c, s) = connect_pair(&client, &server).await;
    let from: Vec<_> = s.paths().iter().map(|p| p.remote_addr().clone()).collect();
    assert!(
        from.contains(&iroh::TransportAddr::Ip(own)),
        "dialled from {from:?}, not {own}"
    );
    client.close().await;
    server.close().await;
}

/// A peer outside every `subnet_binds` network is dialled from the socket
/// bound to all addresses. The rest of the handshake must leave from there
/// too, although the client learns from the first answer that its own
/// address is one it has a socket for: the peer takes no other port before
/// the handshake is done, and the connection hung (#1303). Linux only:
/// there all of 127.0.0.0/8 is this machine, reached from 127.0.0.1.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_outside_the_bound_networks_completes_the_handshake() {
    let mut opts = EndpointOpts::isolated(SecretKey::generate());
    opts.bind_addrs = vec!["127.0.0.2:0".parse().unwrap()];
    let server = irsync_engine::net::build_endpoint(opts).await.unwrap();
    let mut opts = EndpointOpts::isolated(SecretKey::generate());
    opts.subnet_binds = vec![("127.0.0.1".parse().unwrap(), 32)];
    let client = irsync_engine::net::build_endpoint(opts).await.unwrap();
    let bound = client.bound_sockets();
    assert!(bound.iter().any(|a| a.ip().is_loopback()), "{bound:?}");

    connect_pair(&client, &server).await;
    client.close().await;
    server.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn isolated_opts_have_no_relay_and_no_lookup() {
    let opts = EndpointOpts::isolated(SecretKey::generate());
    assert!(!opts.dht && !opts.dns && !opts.mdns && !opts.publish && !opts.portmap);
    assert_eq!(opts.relay, irsync_engine::config::settings::Relay::Disabled);
    let ep = irsync_engine::net::build_endpoint(opts).await.unwrap();
    assert_eq!(ep.addr().relay_urls().count(), 0, "{:?}", ep.addr());
    assert!(ep.address_lookup().unwrap().is_empty());
    ep.close().await;
}

#[test]
fn daemon_opts_follow_the_isolated_config() {
    use irsync_engine::config::settings::Relay;
    use irsync_engine::config::settings::Settings;
    use irsync_engine::net::daemon_endpoint_opts;
    let parse = |t: &str| Settings::parse(t, std::path::Path::new("irsync.toml")).unwrap();
    let cfg = parse(
        "[daemon]\nlisten = [\"127.0.0.1:0\"]\nrelay = \"disabled\"\nportmap = false\n\
         dht = false\ndns = false\nmdns = false\n",
    );
    let bind = vec!["127.0.0.1:0".parse().unwrap()];
    let o = daemon_endpoint_opts(&cfg.daemon, SecretKey::generate(), bind.clone());
    assert_eq!(o.relay, Relay::Disabled);
    assert!(!o.dht && !o.dns && !o.mdns && !o.portmap && o.publish);
    assert_eq!(o.bind_addrs, bind);
    let o = daemon_endpoint_opts(&parse("").daemon, SecretKey::generate(), vec![]);
    assert_eq!(o.relay, Relay::Connect);
    assert!(o.dht && o.dns && o.mdns && o.portmap && o.publish && o.bind_addrs.is_empty());
    let o = daemon_endpoint_opts(
        &parse("[daemon]\nrelay = \"https://r.example\"\n").daemon,
        SecretKey::generate(),
        vec![],
    );
    assert_eq!(o.relay, Relay::Url("https://r.example".parse().unwrap()));
}

/// The daemon's congestion controller is its own.
#[test]
fn daemon_opts_carry_the_congestion_controller() {
    use irsync_engine::config::settings::{Congestion, DaemonSettings};
    use irsync_engine::net::daemon_endpoint_opts;
    let ds = DaemonSettings {
        congestion: Congestion::Cubic,
        ..DaemonSettings::default()
    };
    let o = daemon_endpoint_opts(&ds, SecretKey::generate(), vec![]);
    assert_eq!(o.congestion, Congestion::Cubic);
    assert_eq!(
        daemon_endpoint_opts(&DaemonSettings::default(), SecretKey::generate(), vec![]).congestion,
        Congestion::Bbr
    );
}

/// A daemon with `ciphers = "chacha20"` and a client with the defaults
/// connect: QUIC's first packets still find the cipher they need.
#[tokio::test(flavor = "multi_thread")]
async fn a_chacha20_daemon_takes_a_default_client() {
    use irsync_engine::config::settings::{Ciphers, DaemonSettings};
    use irsync_engine::net::daemon_endpoint_opts;
    let ds = DaemonSettings {
        ciphers: Ciphers::Chacha20,
        ..DaemonSettings::default()
    };
    let o = daemon_endpoint_opts(&ds, SecretKey::generate(), vec![]);
    assert_eq!(o.ciphers, Ciphers::Chacha20);
    let mut daemon = common::offline_opts();
    daemon.ciphers = o.ciphers;
    let daemon = irsync_engine::net::build_endpoint(daemon).await.unwrap();
    let client = irsync_engine::net::build_endpoint(common::offline_opts())
        .await
        .unwrap();
    connect_pair(&client, &daemon).await;
}

/// The client asks for an ACK every `ack_every` packets, ten unless set: a
/// push then costs both sides less CPU. The daemon asks for every packet.
#[test]
fn only_the_client_asks_for_fewer_acks() {
    use irsync_engine::config::dial::Dial;
    use irsync_engine::config::settings::DaemonSettings;
    use irsync_engine::net::{client_endpoint_opts, daemon_endpoint_opts};
    let client = |d: &Dial| client_endpoint_opts(SecretKey::generate(), d).ack_every;
    assert_eq!(client(&Dial::default()), 10);
    for address in [vec![], vec!["127.0.0.1:1".parse().unwrap()]] {
        let dial = Dial {
            address,
            ack_every: 32,
            ..Dial::default()
        };
        assert_eq!(client(&dial), 32, "{:?}", dial.address);
    }
    let daemon = daemon_endpoint_opts(&DaemonSettings::default(), SecretKey::generate(), vec![]);
    assert_eq!(daemon.ack_every, 1);
}

/// Endpoints on Cubic carry data like the default ones.
#[tokio::test(flavor = "multi_thread")]
async fn endpoints_on_cubic_carry_data() {
    use irsync_engine::config::settings::Congestion;
    let mut opts = [common::offline_opts(), common::offline_opts()];
    for o in &mut opts {
        o.congestion = Congestion::Cubic;
    }
    let [a, b] = opts;
    let a = irsync_engine::net::build_endpoint(a).await.unwrap();
    let b = irsync_engine::net::build_endpoint(b).await.unwrap();
    let (client, server) = connect_pair(&b, &a).await;
    let data: Vec<u8> = (0..4u32 << 20).map(|i| (i % 251) as u8).collect();
    let sent = data.clone();
    let writer = tokio::spawn(async move {
        let mut send = client.open_uni().await.unwrap();
        send.write_all(&sent).await.unwrap();
        send.finish().unwrap();
        send.stopped().await.unwrap();
    });
    let mut recv = within(server.accept_uni()).await.unwrap();
    let got = within(recv.read_to_end(8 << 20)).await.unwrap();
    assert_eq!(got, data);
    writer.await.unwrap();
}

/// Two irsync endpoints agree on the hybrid key exchange, and both ends
/// can tell.
#[tokio::test(flavor = "multi_thread")]
async fn two_irsync_endpoints_use_the_hybrid_key_exchange() {
    let (a, b) = loopback_pair().await;
    let (client, server) = connect_pair(&b, &a).await;
    assert_eq!(
        irsync_engine::net::key_exchange(&client).as_deref(),
        Some("X25519MLKEM768")
    );
    assert_eq!(
        irsync_engine::net::key_exchange(&server).as_deref(),
        Some("X25519MLKEM768")
    );
    client.close(0u32.into(), b"done");
    a.close().await;
    b.close().await;
}

/// A peer without the hybrid still connects, in either direction, with
/// P-384, although it lists X25519 first.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_without_the_hybrid_falls_back_to_p384() {
    let ours = common::loopback_endpoint().await;
    let old = common::classical_endpoint().await;
    for (dialler, listener) in [(&old, &ours), (&ours, &old)] {
        let (client, server) = connect_pair(dialler, listener).await;
        assert_eq!(
            irsync_engine::net::key_exchange(&client).as_deref(),
            Some("secp384r1")
        );
        assert_eq!(
            irsync_engine::net::key_exchange(&server).as_deref(),
            Some("secp384r1")
        );
        client.close(0u32.into(), b"done");
        within(server.closed()).await;
    }
    ours.close().await;
    old.close().await;
}
