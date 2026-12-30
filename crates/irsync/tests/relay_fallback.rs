//! A sync whose direct path drops mid-transfer, so iroh falls back to n0's
//! relay (#458). Each endpoint has two ways to the other: a netsim
//! switchboard, which counts as a direct path and which the test can cut,
//! and iroh's test relay, which both guards take for n0's. It runs on the
//! real clock: the relay is a real server, and a guarded session gives up
//! a silent direct path only after 10 s.
#![cfg(feature = "netsim")]

mod common;

use std::net::SocketAddrV4;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::relay::StallableRelay;
use common::{archive_opts, assert_trees_equal, DaemonHandle, Flow, Harness};
use iroh::endpoint::presets;
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode, TransportAddr};
use irsync_daemon::authz::{Access, MemoryAuthorizer, Permissions};
use irsync_engine::config::exports::Export;
use irsync_engine::config::settings::{DaemonSettings, Relay};
use irsync_engine::net::netsim::{self, custom_addr, ProfileName, Spec, Switchboard, WireChoice};
use irsync_engine::net::relay_guard::{PublicRelays, RelayGuard};
use irsync_engine::net::retry_relay_until_online;
use irsync_engine::session::reconnect::{
    close_on_public, run_with_reconnect, ConnState, ReconnectOpts,
};
use irsync_engine::session::{HoldHook, Outcome, SideHooks, Step};
use irsync_engine::side::Side;
use tokio::sync::Notify;

/// How long each side waits for a direct path before it gives up on a
/// connection.
const DIRECT_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the first connection has to come up on the direct path.
const DIRECT_LIMIT: Duration = Duration::from_secs(20);

/// The test relay, a daemon and a client that reach each other over both
/// it and a switchboard, and the push's directories.
struct Rig {
    relay: StallableRelay,
    board: Arc<Switchboard>,
    /// The switchboard ports of the daemon and the client.
    ports: [SocketAddrV4; 2],
    daemon: DaemonHandle,
    daemon_ep: Endpoint,
    client: Endpoint,
    export: tempfile::TempDir,
    local: tempfile::TempDir,
    client_state: irsync_engine::platform::testdir::TestDir,
}

/// An endpoint on the test relay and on `board`, and its port there. A
/// connection that comes up on the switchboard gets the relay path next to
/// it, as a backup; one that comes up on the relay never gets the
/// switchboard's, as iroh looks for direct paths among IP addresses only.
async fn on_both(
    map: &RelayMap,
    board: &Arc<Switchboard>,
    alpns: Vec<Vec<u8>>,
) -> (Endpoint, SocketAddrV4) {
    // The daemon's side of test-blackout: a link with no faults (the
    // blackout is the client side's).
    let spec = Spec {
        profile: ProfileName::TestBlackout,
        side: Side::Daemon,
        seed: 1,
        stream: 1,
        acks: None,
    };
    let ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Custom(map.clone()))
        .ca_tls_config(CaTlsConfig::insecure_skip_verify())
        .alpns(alpns)
        .clear_ip_transports()
        .add_custom_transport(netsim::transport(&spec, WireChoice::Memory(board.clone())))
        .bind()
        .await
        .expect("bind endpoint");
    let port = board.last_port().expect("a port on the switchboard");
    tokio::spawn(retry_relay_until_online(ep.clone(), map.clone()));
    common::within(ep.online()).await;
    (ep, port)
}

impl Rig {
    async fn new() -> Rig {
        let relay = StallableRelay::start();
        let (map, url) = (relay.map.clone(), relay.url.clone());
        let board = Switchboard::new();
        let (daemon_ep, daemon_port) =
            on_both(&map, &board, vec![irsync_proto::ALPN.to_vec()]).await;
        let (client, client_port) = on_both(&map, &board, Vec::new()).await;
        let export = tempfile::tempdir().unwrap();
        let grants = Permissions {
            all_exports: Some(Access::ReadWrite),
            ..Permissions::default()
        };
        let m = Export {
            path: export.path().to_path_buf(),
            read_only: false,
            index_at_start: false,
            fsync: false,
            auto: false,
            rw: Vec::new(),
            ro: Vec::new(),
        };
        let authz = MemoryAuthorizer::single(client.id(), grants)
            .with_exports([("m".to_string(), m)].into_iter().collect());
        let addr = EndpointAddr::new(daemon_ep.id()).with_addrs([
            TransportAddr::Custom(custom_addr(daemon_port)),
            TransportAddr::Relay(url.clone()),
        ]);
        let public = PublicRelays::with([url.clone()]);
        let daemon = common::spawn_daemon_on_with(
            daemon_ep.clone(),
            addr,
            Arc::new(authz),
            tempfile::tempdir().unwrap(),
            None,
            DaemonSettings {
                relay: Relay::Url(url.as_str().parse().unwrap()),
                direct_timeout: DIRECT_TIMEOUT,
                ..DaemonSettings::default()
            },
            |d| d.set_public_relays(public),
        );
        Rig {
            relay,
            board,
            ports: [daemon_port, client_port],
            daemon,
            daemon_ep,
            client,
            export,
            local: tempfile::tempdir().unwrap(),
            client_state: irsync_engine::platform::testdir::until_test_ends(
                tempfile::tempdir().unwrap(),
            ),
        }
    }

    /// Takes the direct path away: the switchboard drops everything
    /// either side sends.
    fn cut(&self) {
        for port in self.ports {
            self.board.cut(port, Duration::from_secs(3600));
        }
    }

    /// Gives the direct path back.
    fn heal(&self) {
        for port in self.ports {
            self.board.cut(port, Duration::ZERO);
        }
    }

    /// Bytes of data the daemon has received over the relay so far.
    fn daemon_relay_bytes(&self) -> u64 {
        self.daemon_ep.metrics().socket.recv_data_relay.get()
    }

    /// Pushes the local dir to export `m`, guarded against the test relay,
    /// redialling for at most `max`; `hooks` are the client's.
    /// `redials` counts the times it redials.
    async fn push(
        &self,
        hooks: SideHooks,
        max: Duration,
        redials: Arc<AtomicU32>,
    ) -> anyhow::Result<Outcome> {
        // The first dial goes to both addresses, and the first answer
        // decides the path: hold the relay back until the switchboard's is
        // up. A first connection on the relay would fail for good, as no
        // session was acknowledged yet.
        let mut held = Some(self.relay.hold(DIRECT_LIMIT));
        let hello = Harness::hello(Flow::Push);
        let mut local = Harness::side_for(self.local.path(), self.client_state.path());
        local.hooks = hooks;
        let ropts = ReconnectOpts {
            max,
            backoff_min: Duration::from_millis(100),
            backoff_max: Duration::from_millis(500),
            relay_guard: Some(RelayGuard {
                public: PublicRelays::with([self.relay.url.clone()]),
                direct_timeout: DIRECT_TIMEOUT,
            }),
            ..ReconnectOpts::default()
        };
        run_with_reconnect(
            &self.client,
            self.daemon.addr.clone(),
            "daemon:m/",
            |id| {
                let mut h = hello.clone();
                h.req.session_id = id.map(|i| i.to_vec()).unwrap_or_default();
                h
            },
            local,
            &archive_opts(),
            ropts,
            move |s| match s {
                ConnState::Direct => drop(held.take()),
                ConnState::Reconnecting { .. } => {
                    redials.fetch_add(1, SeqCst);
                }
                _ => {}
            },
        )
        .await
    }

    /// A small file and a large one of bytes that do not compress.
    fn seed(&self) {
        std::fs::write(self.local.path().join("a.txt"), b"before the cut").unwrap();
        let mut x = 0x9e37_79b9u32;
        let big: Vec<u8> = (0..BIG)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        std::fs::write(self.local.path().join("b.bin"), big).unwrap();
    }
}

/// The size of `b.bin`.
const BIG: usize = 4 << 20;

/// What may cross the relay between the cut and the redial: iroh's own
/// traffic on its backup relay path (about 18 KiB). Far less than
/// `b.bin`; `no_stream_data_crosses_the_relay` checks for data itself.
const RELAY_ALLOWANCE: u64 = 64 << 10;

/// A client hook that holds the sending of `b.bin`'s data, the daemon
/// having asked for it, the first time only,
/// until `release` is notified; `reached` is notified when it gets there.
fn hold_big(reached: Arc<Notify>, release: Arc<Notify>) -> HoldHook {
    let armed = Arc::new(AtomicBool::new(true));
    Arc::new(move |step, path| {
        let first = step == Step::Send && path.as_bytes() == b"b.bin" && armed.swap(false, SeqCst);
        let (reached, release) = (reached.clone(), release.clone());
        Box::pin(async move {
            if first {
                reached.notify_one();
                release.notified().await;
            }
        })
    })
}

/// Awaits `fut`, panicking after `limit`.
async fn within<F: std::future::Future>(limit: Duration, what: &str, fut: F) -> F::Output {
    tokio::time::timeout(limit, fut)
        .await
        .unwrap_or_else(|_| panic!("{what}: gave up after {limit:?}"))
}

/// Runs `push` while `watch` acts on it, and returns what both gave. A push
/// that ends before `watch` is done with it fails the test at once, with its
/// result: `watch` would only run into its own limit, and hide it.
async fn alongside<T>(
    push: impl std::future::Future<Output = anyhow::Result<Outcome>>,
    watch: impl std::future::Future<Output = T>,
) -> (anyhow::Result<Outcome>, T) {
    let mut push = std::pin::pin!(push);
    let seen = tokio::select! {
        biased;
        seen = watch => seen,
        out = &mut push => panic!("the push ended too early: {out:?}"),
    };
    (push.await, seen)
}

/// The rig's first connection comes up on the direct path even where that
/// takes long, as on a busy machine (#1182).
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_direct_path_still_comes_first() {
    let rig = Rig::new().await;
    rig.seed();
    for port in rig.ports {
        rig.board.cut(port, Duration::from_secs(2));
    }
    let redials = Arc::new(AtomicU32::new(0));
    let push = rig.push(SideHooks::default(), Duration::from_secs(60), redials);
    let out = within(Duration::from_secs(60), "the push", push)
        .await
        .expect("the push runs over the direct path");
    assert_eq!(out.reconnects, 0, "{out:?}");
}

/// The direct path drops just as `b.bin`'s data starts out. Once it has
/// heard nothing for 10 s, the client closes the connection, before iroh
/// would move it onto the relay (15 s), and redials; when the direct path
/// is back, the push resumes its session and finishes.
#[tokio::test(flavor = "multi_thread")]
async fn push_resumes_after_its_direct_path_returns() {
    let rig = Rig::new().await;
    rig.seed();
    let (reached, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let hooks = SideHooks {
        hold: Some(hold_big(reached.clone(), release.clone())),
        ..SideHooks::default()
    };
    let redials = Arc::new(AtomicU32::new(0));
    let start = Instant::now();
    let push = rig.push(hooks, Duration::from_secs(300), redials.clone());
    let watch = async {
        within(Duration::from_secs(30), "the hold", reached.notified()).await;
        let relay_before = rig.daemon_relay_bytes();
        rig.cut();
        let cut_at = start.elapsed();
        // Sends b.bin into the dead path: what iroh then carries over the
        // relay until the close must not be its data.
        release.notify_one();
        within(Duration::from_secs(60), "the redial", async {
            while redials.load(SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        let relayed = rig.daemon_relay_bytes() - relay_before;
        let redial_at = start.elapsed();
        eprintln!("cut at {cut_at:?}, redialled at {redial_at:?}; {relayed} bytes over the relay");
        rig.heal();
        (relayed, redial_at - cut_at)
    };
    let (out, (relayed, closed_after)) = within(Duration::from_secs(120), "the push", async {
        alongside(push, watch).await
    })
    .await;
    let out = out.expect("the push resumes over the direct path");
    assert!(out.reconnects >= 1, "{out:?}");
    assert!(
        closed_after < Duration::from_secs(14),
        "closed {closed_after:?} after the cut: not before iroh's move to the relay"
    );
    assert!(
        relayed < RELAY_ALLOWANCE,
        "{relayed} bytes crossed the relay: b.bin's data did"
    );
    rig.daemon.settle().await;
    assert_eq!(
        rig.daemon.session_ids().len(),
        1,
        "the session was not resumed"
    );
    assert_trees_equal(
        rig.local.path(),
        rig.export.path(),
        &archive_opts().preserve,
    );
}

/// The direct path drops and never comes back: the client closes the
/// connection once the path has gone silent, then redials until the outage limit,
/// each connection over the relay failing its wait for a direct path.
#[tokio::test(flavor = "multi_thread")]
async fn push_fails_at_the_outage_limit_when_no_direct_path_returns() {
    let rig = Rig::new().await;
    rig.seed();
    let (reached, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let hooks = SideHooks {
        hold: Some(hold_big(reached.clone(), release.clone())),
        ..SideHooks::default()
    };
    let redials = Arc::new(AtomicU32::new(0));
    // Longer than iroh takes to move onto the relay.
    let max = Duration::from_secs(25);
    let push = rig.push(hooks, max, redials.clone());
    let cut = async {
        within(Duration::from_secs(30), "the hold", reached.notified()).await;
        rig.cut();
        release.notify_one();
        Instant::now()
    };
    let (out, cut_at) = within(Duration::from_secs(120), "the push", async {
        alongside(push, cut).await
    })
    .await;
    let err = format!("{:#}", out.expect_err("no direct path: the push must fail"));
    assert!(err.contains("no direct path to daemon"), "{err}");
    assert!(
        cut_at.elapsed() >= max,
        "gave up {:?} after the cut",
        cut_at.elapsed()
    );
    assert!(
        redials.load(SeqCst) >= 2,
        "{} redials",
        redials.load(SeqCst)
    );
    assert!(
        !rig.export.path().join("b.bin").exists(),
        "b.bin was pushed"
    );
}

/// A connection whose direct path dies while it sends carries none of its
/// stream data over the relay: `close_on_public` closes it before iroh
/// gives the path up, which is when noq would resend what was in flight on
/// the relay (#1169). Counted by noq on each end's relay path.
#[tokio::test(flavor = "multi_thread")]
async fn no_stream_data_crosses_the_relay() {
    const ALPN: &[u8] = b"irsync-test/relay-fallback";
    let relay = StallableRelay::start();
    let board = Switchboard::new();
    let (server, server_port) = on_both(&relay.map, &board, vec![ALPN.to_vec()]).await;
    let (client, client_port) = on_both(&relay.map, &board, Vec::new()).await;
    let addr = EndpointAddr::new(server.id()).with_addrs([
        TransportAddr::Custom(custom_addr(server_port)),
        TransportAddr::Relay(relay.url.clone()),
    ]);
    // The stream frames the server received over the relay.
    let served = tokio::spawn(async move {
        let conn = server.accept().await.unwrap().await.unwrap();
        let mut recv = conn.accept_uni().await.unwrap();
        let mut buf = vec![0u8; 1 << 16];
        while let Ok(Some(_)) = recv.read(&mut buf).await {}
        let relayed = relay_stream_frames(&conn, |s| s.frame_rx.stream);
        drop(server);
        relayed
    });
    let held = relay.hold(DIRECT_LIMIT);
    let conn = client.connect(addr, ALPN).await.unwrap();
    drop(held);
    let mut send = conn.open_uni().await.unwrap();
    send.write_all(b"before the cut").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    for port in [server_port, client_port] {
        board.cut(port, Duration::from_secs(3600));
    }
    let guard = RelayGuard {
        public: PublicRelays::with([relay.url.clone()]),
        direct_timeout: DIRECT_TIMEOUT,
    };
    let write = async {
        send.write_all(&vec![7u8; BIG]).await?;
        std::future::pending::<anyhow::Result<()>>().await
    };
    let start = Instant::now();
    let err = within(
        Duration::from_secs(30),
        "the close",
        close_on_public(&conn, &guard, write),
    )
    .await
    .expect_err("the direct path is gone: the connection must close");
    assert!(format!("{err:#}").contains("went silent"), "{err:#}");
    assert!(
        start.elapsed() < Duration::from_secs(14),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(
        relay_stream_frames(&conn, |s| s.frame_tx.stream),
        0,
        "sent over the relay"
    );
    // The close is lost on the dead path, so the server sees the connection
    // end only by its idle limit, 30 s after the last packet.
    let received = within(Duration::from_secs(60), "the server", served)
        .await
        .unwrap();
    assert_eq!(received, 0, "received over the relay");
}

/// The stream frames `count` gives for `conn`'s relay paths.
fn relay_stream_frames(
    conn: &iroh::endpoint::Connection,
    count: impl Fn(&iroh::endpoint::PathStats) -> u64,
) -> u64 {
    conn.paths()
        .iter()
        .filter(|p| p.is_relay())
        .map(|p| count(&p.stats()))
        .sum()
}
