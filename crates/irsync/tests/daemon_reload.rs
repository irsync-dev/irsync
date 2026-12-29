//! `SIGHUP` reloads the daemon's `[daemon]` settings: a new endpoint takes
//! over, the old one finishes what it was serving and then refuses, and a
//! reload that cannot be applied changes nothing.

mod common;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[cfg(unix)]
use common::{irsync_bin, spawn_daemon_binary};
use common::{loopback_endpoint, offline_opts, within};
use iroh::{Endpoint, EndpointAddr, EndpointId, TransportAddr};
use irsync_daemon::authz::FileAuthorizer;
use irsync_daemon::daemon::{Daemon, Reloader};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::Paths;
use irsync_engine::identity::PassphraseSource;
use irsync_engine::net::build_endpoint;
use irsync_engine::net::frame::{read_msg, write_msg};
use irsync_engine::net::relay_guard::PublicRelays;
use irsync_proto::v1::{hello, hello_reply, Hello, HelloReply, ListExports};

fn config_text(identity: &Path, state: &Path, data: &Path, clients: &[EndpointId]) -> String {
    let ro: Vec<String> = clients.iter().map(|c| format!("\"{c}\"")).collect();
    format!(
        "state_dir = {state:?}\n\
         [daemon]\nidentity = {identity:?}\nlisten = [\"127.0.0.1:0\"]\n\
         relay = \"disabled\"\nportmap = false\nidle_timeout = \"5m\"\n\
         dht = false\ndns = false\nmdns = false\n\
         [exports.data]\npath = {data:?}\nro = [{ro}]\n",
        state = state.display().to_string(),
        identity = identity.display().to_string(),
        data = data.display().to_string(),
        ro = ro.join(", "),
    )
}

fn dial(id: EndpointId, addr: SocketAddr) -> EndpointAddr {
    EndpointAddr::from_parts(id, [TransportAddr::Ip(addr)])
}

/// Asks the daemon for the export list over `conn` and returns the names.
async fn list_exports(conn: &iroh::endpoint::Connection) -> Vec<String> {
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    let hello = Hello {
        protocol_version: irsync_proto::PROTOCOL_VERSION,
        platform: irsync_proto::v1::PlatformFamily::Unix as i32,
        request: Some(hello::Request::ListExports(ListExports {})),
        ..Default::default()
    };
    write_msg(&mut send, &hello).await.unwrap();
    send.finish().unwrap();
    let reply: HelloReply = read_msg(&mut recv).await.unwrap().expect("a reply");
    let Some(hello_reply::Reply::Exports(list)) = reply.reply else {
        panic!("not an export list: {reply:?}");
    };
    list.exports.into_iter().map(|e| e.name).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reload_binds_anew_and_retires_the_old_endpoint_after_its_sessions() {
    let dir = irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir().unwrap());
    let cfg_dir = dir.path().join("cfg");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("f"), b"x").unwrap();
    let paths = Paths::resolve(Some(&cfg_dir.join("irsync.toml")));
    let identity = cfg_dir.join("daemon_ed25519");
    // Three clients: an iroh endpoint remembers the daemon's addresses by id,
    // so one that reached the old address would try it again. A client that
    // starts after the reload is the realistic case for the new address.
    let client = loopback_endpoint().await;
    let client2 = loopback_endpoint().await;
    let client3 = loopback_endpoint().await;
    let text = config_text(
        &identity,
        &dir.path().join("state"),
        &data,
        &[client.id(), client2.id(), client3.id()],
    );
    irsync_engine::fs::private::write(&paths.config, &text).unwrap();

    // The daemon starts on an endpoint bound by the test, under the identity
    // the file names, so a reload keeps the id.
    let secret = irsync_engine::identity::generate_openssh(&identity, "irsync-daemon").unwrap();
    let first = build_endpoint(irsync_engine::net::EndpointOpts {
        secret,
        ..offline_opts()
    })
    .await
    .unwrap();
    let id = first.id();
    let old_addr = first.bound_sockets()[0];
    let settings = Config::load(&paths).unwrap().settings;
    let notify = Arc::new(tokio::sync::Notify::new());
    let (bound_tx, mut bound_rx) =
        tokio::sync::mpsc::unbounded_channel::<(EndpointId, Vec<SocketAddr>)>();
    let daemon = Daemon::with_home(
        &settings,
        Arc::new(FileAuthorizer::new(paths.clone())),
        first,
        None,
    )
    .unwrap()
    .with_reload(Reloader {
        paths: paths.clone(),
        pass: PassphraseSource::default(),
        listen: vec![],
        notify: notify.clone(),
        announce: Arc::new(move |ep: &Endpoint| {
            let _ = bound_tx.send((ep.id(), ep.bound_sockets()));
        }),
    });
    let shutdown = tokio_util::sync::CancellationToken::new();
    let run = tokio::spawn(daemon.run(shutdown.clone()));

    // A connection accepted before the reload, not yet past its hello.
    let early = within(client.connect(dial(id, old_addr), irsync_proto::ALPN))
        .await
        .unwrap();

    notify.notify_one();
    let (new_id, new_addrs) = within(bound_rx.recv()).await.expect("a new endpoint");
    assert_eq!(new_id, id, "the identity is kept across a reload");
    let new_addr = new_addrs[0];
    assert_ne!(new_addr, old_addr);

    // The new endpoint serves.
    let fresh = within(client2.connect(dial(id, new_addr), irsync_proto::ALPN))
        .await
        .unwrap();
    assert_eq!(within(list_exports(&fresh)).await, ["data"]);
    // The old one refuses newcomers while it still has `early` to finish.
    let refused = tokio::time::timeout(
        Duration::from_secs(5),
        client.connect(dial(id, old_addr), irsync_proto::ALPN),
    )
    .await;
    assert!(
        !matches!(refused, Ok(Ok(_))),
        "a retired endpoint accepted a connection"
    );
    // ... and `early` completes its exchange on it.
    assert_eq!(within(list_exports(&early)).await, ["data"]);

    // A reload with a broken file is refused and changes nothing.
    irsync_engine::fs::private::write(&paths.config, "[daemon\nnot toml").unwrap();
    notify.notify_one();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        bound_rx.try_recv().is_err(),
        "a failed reload announced an endpoint"
    );
    irsync_engine::fs::private::write(&paths.config, &text).unwrap();
    let again = within(client3.connect(dial(id, new_addr), irsync_proto::ALPN))
        .await
        .unwrap();
    assert_eq!(within(list_exports(&again)).await, ["data"]);

    shutdown.cancel();
    within(run).await.unwrap().unwrap();
    for ep in [client, client2, client3] {
        ep.close().await;
    }
}

/// A daemon on a fixed port, and what a test needs to reload it.
struct Fixed {
    paths: Paths,
    /// The config, `listen` on the fixed port included.
    text: String,
    id: EndpointId,
    addr: SocketAddr,
    notify: Arc<tokio::sync::Notify>,
    bound: tokio::sync::mpsc::UnboundedReceiver<Vec<SocketAddr>>,
    max_dormant: Arc<std::sync::atomic::AtomicU32>,
    shutdown: tokio_util::sync::CancellationToken,
    run: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Fixed {
    async fn start(clients: &[EndpointId]) -> Fixed {
        let dir = irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir().unwrap());
        let cfg_dir = dir.path().join("cfg");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let paths = Paths::resolve(Some(&cfg_dir.join("irsync.toml")));
        let identity = cfg_dir.join("daemon_ed25519");
        let secret = irsync_engine::identity::generate_openssh(&identity, "irsync-daemon").unwrap();
        // Port 0 picks a free port; the config then names it.
        let mut opts = irsync_engine::net::EndpointOpts {
            secret,
            publish: true,
            ..offline_opts()
        };
        let first = build_endpoint(opts.clone()).await.unwrap();
        let (id, addr) = (first.id(), first.bound_sockets()[0]);
        opts.bind_addrs = vec![addr];
        let text = config_text(&identity, &dir.path().join("state"), &data, clients)
            .replace("127.0.0.1:0", &addr.to_string());
        irsync_engine::fs::private::write(&paths.config, &text).unwrap();
        let settings = Config::load(&paths).unwrap().settings;
        let notify = Arc::new(tokio::sync::Notify::new());
        let (tx, bound) = tokio::sync::mpsc::unbounded_channel();
        let authz = Arc::new(FileAuthorizer::new(paths.clone()));
        let daemon = Daemon::with_home(&settings, authz, first, None)
            .unwrap()
            .bound_with(opts)
            .with_reload(Reloader {
                paths: paths.clone(),
                pass: PassphraseSource::default(),
                listen: vec![],
                notify: notify.clone(),
                announce: Arc::new(move |ep: &Endpoint| {
                    let _ = tx.send(ep.bound_sockets());
                }),
            });
        let max_dormant = daemon.max_dormant_sessions();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let run = tokio::spawn(daemon.run(shutdown.clone()));
        Fixed {
            paths,
            text,
            id,
            addr,
            notify,
            bound,
            max_dormant,
            shutdown,
            run,
        }
    }

    /// Reloads with `from` replaced by `to` in the config; returns the
    /// sockets the daemon announces then.
    async fn reload(&mut self, from: &str, to: &str) -> Vec<SocketAddr> {
        self.signal(from, to);
        within(self.bound.recv()).await.expect("an announcement")
    }

    /// The first half of [`Fixed::reload`]: waits for nothing.
    fn signal(&self, from: &str, to: &str) {
        assert!(self.text.contains(from));
        let text = self.text.replace(from, to);
        // Renamed into place, as irsync saves it: the daemon may be reading
        // the config for a connection just made, and refuses the client when
        // it finds the file empty or half written.
        let new = self.paths.config.with_extension("new");
        irsync_engine::fs::private::write(&new, &text).unwrap();
        std::fs::rename(&new, &self.paths.config).unwrap();
        self.notify.notify_one();
    }

    async fn connect(&self, client: &Endpoint) -> iroh::endpoint::Connection {
        within(client.connect(dial(self.id, self.addr), irsync_proto::ALPN))
            .await
            .unwrap()
    }

    async fn stop(self) {
        self.shutdown.cancel();
        within(self.run).await.unwrap().unwrap();
    }
}

/// On a fixed port, a setting that needs no new endpoint applies without
/// one: connections go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fixed_port_reload_keeps_the_endpoint_when_it_can() {
    let client = loopback_endpoint().await;
    let mut d = Fixed::start(&[client.id()]).await;
    let early = d.connect(&client).await;
    let addrs = d
        .reload(
            "idle_timeout = \"5m\"",
            "idle_timeout = \"6m\"\nmax_dormant_sessions_per_key = 3",
        )
        .await;
    assert_eq!(addrs, [d.addr]);
    let max = d.max_dormant.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(max, 3, "the setting applies");
    assert_eq!(within(list_exports(&early)).await, ["data"]);
    assert!(early.close_reason().is_none());
    d.stop().await;
}

/// On a fixed port, a setting of the endpoint applies through a new one on
/// the same port. The connections of the old one are closed, in a way
/// that makes a sync reconnect.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fixed_port_reload_takes_the_port_over() {
    let client = loopback_endpoint().await;
    let mut d = Fixed::start(&[client.id()]).await;
    let early = d.connect(&client).await;
    let addrs = d
        .reload("portmap = false", "portmap = false\ncongestion = \"cubic\"")
        .await;
    assert_eq!(addrs, [d.addr]);
    let reason = within(early.closed()).await;
    if let iroh::endpoint::ConnectionError::ApplicationClosed(c) = &reason {
        assert_eq!(c.error_code, 0u32.into(), "no final close: {reason}");
    }
    let again = d.connect(&client).await;
    assert_eq!(within(list_exports(&again)).await, ["data"]);
    d.stop().await;
}

/// An endpoint retired by an earlier reload may still hold a port that the
/// config goes back to.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_back_to_a_port_still_in_retirement_takes_it() {
    let (client, client2) = (loopback_endpoint().await, loopback_endpoint().await);
    let mut d = Fixed::start(&[client.id(), client2.id()]).await;
    // Keeps the first endpoint open once it is retired.
    let early = d.connect(&client).await;
    let fixed = d.addr.to_string();
    let addrs = d.reload(&fixed, "127.0.0.1:0").await;
    assert_ne!(addrs, [d.addr]);
    assert!(early.close_reason().is_none());
    let addrs = d.reload(&fixed, &fixed).await;
    assert_eq!(addrs, [d.addr]);
    let again = d.connect(&client2).await;
    assert_eq!(within(list_exports(&again)).await, ["data"]);
    d.stop().await;
}

/// A new address that cannot be bound fails the reload before the old
/// endpoint is touched: its connections go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fixed_port_reload_with_a_bad_new_address_costs_nothing() {
    let client = loopback_endpoint().await;
    let mut d = Fixed::start(&[client.id()]).await;
    let early = d.connect(&client).await;
    // An address this machine does not have (RFC 3849), beside its own.
    let fixed = format!("\"{}\"", d.addr);
    d.signal(
        &format!("[{fixed}]"),
        &format!("[{fixed}, \"[2001:db8::1]:47999\"]\nmax_dormant_sessions_per_key = 3"),
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(d.bound.try_recv().is_err(), "nothing to announce");
    let max = d.max_dormant.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(max, 25, "a failed reload changes no setting");
    assert_eq!(within(list_exports(&early)).await, ["data"]);
    d.stop().await;
}

/// Every IPv6 address joins the port the daemon has on IPv4: its own IPv4
/// socket is not taken for someone else's.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fixed_port_reload_adds_the_other_family() {
    if std::net::UdpSocket::bind("[::1]:0").is_err() {
        eprintln!("skipping: no IPv6 here");
        return;
    }
    let client = loopback_endpoint().await;
    let mut d = Fixed::start(&[client.id()]).await;
    let fixed = format!("\"{}\"", d.addr);
    let both = format!("[{fixed}, \"[::]:{}\"]", d.addr.port());
    let addrs = d.reload(&format!("[{fixed}]"), &both).await;
    assert_eq!(addrs.len(), 2, "{addrs:?}");
    assert!(addrs.iter().all(|a| a.port() == d.addr.port()), "{addrs:?}");
    d.stop().await;
}

/// A reload that gave the port up and then cannot bind goes back to the
/// endpoint it had. Linux only: the second loopback address is there
/// without setting it up.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fixed_port_reload_that_fails_restores_the_old_endpoint() {
    let client = loopback_endpoint().await;
    let mut d = Fixed::start(&[client.id()]).await;
    let early = d.connect(&client).await;
    // Someone else has the port on another address, so every address fails.
    // That address (127.64.0.0 and up) is this process's own, as a process
    // id has at most 22 bits: another run of this test at the same time may
    // have the same port.
    let port = d.addr.port();
    let other = std::net::Ipv4Addr::from_bits(0x7f40_0000 | std::process::id());
    let _other = std::net::UdpSocket::bind((other, port)).unwrap();
    let addrs = d
        .reload(
            &format!("[\"{}\"]", d.addr),
            &format!("[\"0.0.0.0:{port}\"]\nmax_dormant_sessions_per_key = 3"),
        )
        .await;
    assert_eq!(addrs, [d.addr], "the old sockets");
    let max = d.max_dormant.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(max, 25, "a failed reload changes no setting");
    within(early.closed()).await;
    let again = d.connect(&client).await;
    assert_eq!(within(list_exports(&again)).await, ["data"]);
    d.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reload_applies_relay_guard() {
    let dir = irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir().unwrap());
    let cfg_dir = dir.path().join("cfg");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let paths = Paths::resolve(Some(&cfg_dir.join("irsync.toml")));
    let identity = cfg_dir.join("daemon_ed25519");
    let text = config_text(&identity, &dir.path().join("state"), &data, &[])
        .replace("relay = \"disabled\"", "relay = \"transfer\"");
    irsync_engine::fs::private::write(&paths.config, &text).unwrap();
    let secret = irsync_engine::identity::generate_openssh(&identity, "irsync-daemon").unwrap();
    let first = build_endpoint(irsync_engine::net::EndpointOpts {
        secret,
        ..offline_opts()
    })
    .await
    .unwrap();
    let settings = Config::load(&paths).unwrap().settings;
    let notify = Arc::new(tokio::sync::Notify::new());
    let (bound_tx, mut bound_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let daemon = Daemon::with_home(
        &settings,
        Arc::new(FileAuthorizer::new(paths.clone())),
        first,
        None,
    )
    .unwrap()
    .with_reload(Reloader {
        paths: paths.clone(),
        pass: PassphraseSource::default(),
        listen: vec![],
        notify: notify.clone(),
        announce: Arc::new(move |_: &Endpoint| {
            let _ = bound_tx.send(());
        }),
    });
    let guard = daemon.relay_guard();
    assert_eq!(
        *guard.lock().unwrap(),
        None,
        "transfer: syncs may use any relay"
    );
    let shutdown = tokio_util::sync::CancellationToken::new();
    let run = tokio::spawn(daemon.run(shutdown.clone()));

    // A relay of its own is guarded as `connect` is (and, unlike `connect`,
    // keeps the reloaded endpoint off n0's relays during the test).
    let guarded = text.replace(
        "relay = \"transfer\"",
        "relay = \"http://127.0.0.1:9/\"\ndirect_timeout = \"1s\"",
    );
    irsync_engine::fs::private::write(&paths.config, &guarded).unwrap();
    notify.notify_one();
    within(bound_rx.recv()).await.expect("reloaded");
    let now = guard
        .lock()
        .unwrap()
        .clone()
        .expect("guarded after the reload");
    assert_eq!(now.direct_timeout, Duration::from_secs(1));
    assert_eq!(now.public, PublicRelays::n0());

    shutdown.cancel();
    within(run).await.unwrap().unwrap();
}

#[test]
#[cfg(unix)]
fn sighup_makes_the_daemon_listen_anew_and_serve_there() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    let server = tmp.join("server/home");
    let client = tmp.join("client/home");
    let data = tmp.join("server/data");
    let dst = tmp.join("client/dst");
    for d in [&server, &client, &data, &dst] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(data.join("a.txt"), b"hello").unwrap();
    let daemon = spawn_daemon_binary(&server);
    let ok = |home: &Path, args: &[&str]| {
        let o = irsync_bin(home, args);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    };
    common::bin::add_client_key(&client);
    let client_id = ok(&client, &["id", "show"])
        .lines()
        .last()
        .unwrap()
        .to_string();
    ok(
        &server,
        &["export", "add", &format!("data:{}", data.display())],
    );
    ok(&server, &["grant", "add", "data", &client_id, "--ro"]);
    let from = format!("{}:data/", daemon.id);
    let to = format!("{}/", dst.display());
    let sync = |address: &str| {
        irsync_bin(
            &client,
            &["-a", "--reconnect", "0", "--address", address, &from, &to],
        )
    };
    let old = format!("127.0.0.1:{}", daemon.listen.port());
    let o = sync(&old);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    // A setting changes, and SIGHUP applies it: the daemon binds anew
    // (`--listen 127.0.0.1:0` picks a fresh port) and says so.
    ok(&server, &["config", "set", "daemon.idle_timeout", "1h"]);
    daemon.reload();
    let new = daemon.next_listen();
    let log = std::fs::read_to_string(&daemon.log).unwrap();
    assert!(log.contains("settings reloaded"), "{log}");
    std::fs::write(data.join("b.txt"), b"more").unwrap();
    let o = sync(&format!("127.0.0.1:{}", new.port()));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(std::fs::read(dst.join("b.txt")).unwrap(), b"more");
    // The old socket is closed once its sessions ended (a dial there now waits
    // out the handshake timeout, as for any stopped daemon; the in-process
    // test covers the refusal while it is retired).
    let log = std::fs::read_to_string(&daemon.log).unwrap();
    assert!(log.contains("closing the retired endpoint"), "{log}");
}
