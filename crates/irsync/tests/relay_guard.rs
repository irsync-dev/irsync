//! A sync held off n0's relays. iroh's test relay stands in for n0's: a
//! client that can reach the daemon only through it waits for a direct
//! path, and when none comes closes without sending a `Hello`.
mod common;

use std::future::Future;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{archive_opts, assert_trees_equal, within, DaemonHandle, Flow, Harness};
use iroh::endpoint::presets;
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, RelayMap, RelayMode, RelayUrl};
use irsync_daemon::authz::{Access, MemoryAuthorizer, Permissions};
use irsync_engine::config::exports::Export;
use irsync_engine::config::settings::{DaemonSettings, Relay};
use irsync_engine::net::relay_guard::{PublicRelays, RelayGuard};
use irsync_engine::net::retry_relay_until_online;
use irsync_engine::session::reconnect::{
    ask_with_retries, no_direct_path_message, run_with_reconnect, ConnState, ReconnectOpts,
};
use irsync_proto::v1::{hello, ListExports};

/// An endpoint whose only path is the test relay.
async fn relay_only(map: &RelayMap, alpns: Vec<Vec<u8>>) -> Endpoint {
    let ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Custom(map.clone()))
        .ca_tls_config(CaTlsConfig::insecure_skip_verify())
        .alpns(alpns)
        .clear_ip_transports()
        .bind()
        .await
        .expect("bind relay-only endpoint");
    tokio::spawn(retry_relay_until_online(ep.clone(), map.clone()));
    within(ep.online()).await;
    ep
}

/// How long a sync or listing over the test relay may take. The sync
/// itself takes about 2 s, but the dial through the relay can take far
/// longer on a busy CI runner: the relay, the daemon and the client share
/// one thread, and each handshake packet lost doubles QUIC's wait before
/// it sends again. A 10 s limit failed there (#617); this still catches a
/// hang.
const RELAY_LIMIT: Duration = Duration::from_secs(30);

/// Awaits `fut`, panicking after [`RELAY_LIMIT`].
async fn within_relay<F: Future>(fut: F) -> F::Output {
    tokio::time::timeout(RELAY_LIMIT, fut)
        .await
        .unwrap_or_else(|_| panic!("gave up after {RELAY_LIMIT:?}"))
}

/// The test relay, a daemon behind it serving export `m` with `relay` set
/// to that relay, and a client that reaches the daemon only through it.
struct RelayRig {
    /// The running test relay; dropping it stops it.
    _relay: Box<dyn std::any::Any + Send>,
    url: RelayUrl,
    daemon: DaemonHandle,
    client: Endpoint,
    export: tempfile::TempDir,
    local: tempfile::TempDir,
    client_state: tempfile::TempDir,
}

impl RelayRig {
    async fn new() -> RelayRig {
        RelayRig::with(
            |url| DaemonSettings {
                relay: Relay::Url(url.as_str().parse().unwrap()),
                ..DaemonSettings::default()
            },
            false,
        )
        .await
    }

    /// As [`RelayRig::new`], with the daemon's settings `daemon(relay url)`;
    /// with `relay_is_n0`, the daemon takes the test relay for one of n0's.
    async fn with(daemon: impl FnOnce(&RelayUrl) -> DaemonSettings, relay_is_n0: bool) -> RelayRig {
        let (map, url, server) = iroh::test_utils::run_relay_server()
            .await
            .expect("test relay");
        let daemon_ep = relay_only(&map, vec![irsync_proto::ALPN.to_vec()]).await;
        let client = relay_only(&map, Vec::new()).await;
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
        let addr = daemon_ep.addr();
        let public = PublicRelays::with([url.clone()]);
        let daemon = common::spawn_daemon_on_with(
            daemon_ep,
            addr,
            Arc::new(authz),
            tempfile::tempdir().unwrap(),
            None,
            daemon(&url),
            |d| {
                if relay_is_n0 {
                    d.set_public_relays(public);
                }
            },
        );
        RelayRig {
            _relay: Box::new(server),
            url,
            daemon,
            client,
            export,
            local: tempfile::tempdir().unwrap(),
            client_state: tempfile::tempdir().unwrap(),
        }
    }

    /// A guard that holds sessions off the relays in `public`.
    fn guard(public: PublicRelays) -> RelayGuard {
        RelayGuard {
            public,
            direct_timeout: Duration::from_secs(2),
        }
    }

    /// Pushes the local dir to export `m` with `relay_guard`.
    async fn push(
        &self,
        relay_guard: Option<RelayGuard>,
    ) -> anyhow::Result<irsync_engine::session::Outcome> {
        self.push_counting(relay_guard).await.0
    }

    /// As [`RelayRig::push`], with the number of times the client redialled.
    async fn push_counting(
        &self,
        relay_guard: Option<RelayGuard>,
    ) -> (anyhow::Result<irsync_engine::session::Outcome>, u32) {
        self.push_to(b"m", relay_guard, &archive_opts()).await
    }

    /// As [`RelayRig::push_counting`], to `path` on the daemon. Panics
    /// after [`RELAY_LIMIT`], saying how long the dial took, if it ended.
    async fn push_to(
        &self,
        path: &[u8],
        relay_guard: Option<RelayGuard>,
        opts: &irsync_engine::options::SyncOptions,
    ) -> (anyhow::Result<irsync_engine::session::Outcome>, u32) {
        let mut redials = 0;
        let start = Instant::now();
        // When the first connection came up: the time the dial took.
        let mut dialled = None;
        let mut hello = Harness::hello(Flow::Push);
        hello.req.path = path.to_vec();
        let remote = format!("daemon:{}/", String::from_utf8_lossy(path));
        let ropts = ReconnectOpts {
            backoff_min: Duration::from_millis(50),
            backoff_max: Duration::from_millis(200),
            relay_guard,
            ..ReconnectOpts::default()
        };
        let run = run_with_reconnect(
            &self.client,
            self.daemon.addr.clone(),
            &remote,
            |id| {
                let mut h = hello.clone();
                h.req.session_id = id.map(|i| i.to_vec()).unwrap_or_default();
                h
            },
            Harness::side_for(self.local.path(), self.client_state.path()),
            opts,
            ropts,
            |s| match s {
                ConnState::Reconnecting { .. } => redials += 1,
                ConnState::Direct | ConnState::Relay => {
                    dialled.get_or_insert_with(|| start.elapsed());
                }
                ConnState::Connecting => {}
            },
        );
        let Ok(res) = tokio::time::timeout(RELAY_LIMIT, run).await else {
            match dialled {
                Some(d) => panic!("gave up after {RELAY_LIMIT:?}; the dial took {d:?}"),
                None => panic!("gave up after {RELAY_LIMIT:?}, still dialling"),
            }
        };
        (res, redials)
    }

    fn seed(&self) {
        std::fs::write(self.local.path().join("a.txt"), b"over the relay").unwrap();
        std::fs::create_dir(self.local.path().join("d")).unwrap();
        std::fs::write(self.local.path().join("d/b.bin"), vec![7u8; 100_000]).unwrap();
    }

    fn assert_pushed(&self) {
        let preserve = archive_opts().preserve;
        assert_trees_equal(self.local.path(), self.export.path(), &preserve);
    }
}

/// iroh's test relay on a runtime of its own, so a test can stall it.
struct StallableRelay {
    map: RelayMap,
    runtime: tokio::runtime::Handle,
    /// Dropping it stops the relay's thread.
    _stop: tokio::sync::oneshot::Sender<()>,
}

impl StallableRelay {
    fn start() -> StallableRelay {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let (map, _url, server) = iroh::test_utils::run_relay_server()
                    .await
                    .expect("test relay");
                tx.send((map, tokio::runtime::Handle::current())).unwrap();
                let _ = stopped.await;
                drop(server);
            });
        });
        let (map, runtime) = rx.recv().unwrap();
        StallableRelay {
            map,
            runtime,
            _stop: stop,
        }
    }

    /// Blocks the relay's thread for `d`: it answers nothing meanwhile.
    fn stall(&self, d: Duration) {
        self.runtime.spawn(async move { std::thread::sleep(d) });
    }
}

/// An endpoint whose relay misses the first network report still finds
/// it within seconds (#561). The report gives the relay 3 s to answer, and
/// iroh's next one comes only 20 to 26 s later; the stall here is 4 s.
#[tokio::test(flavor = "multi_thread")]
async fn endpoint_finds_a_relay_that_missed_the_first_report() {
    let relay = StallableRelay::start();
    let ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Custom(relay.map.clone()))
        .ca_tls_config(CaTlsConfig::insecure_skip_verify())
        .bind()
        .await
        .expect("bind");
    relay.stall(Duration::from_secs(4));
    let start = Instant::now();
    tokio::spawn(retry_relay_until_online(ep.clone(), relay.map.clone()));
    within(ep.online()).await;
    eprintln!("online after {:?}", start.elapsed());
    ep.close().await;
}

#[tokio::test]
async fn connect_client_fails_when_only_n0_relay() {
    let rig = RelayRig::new().await;
    rig.seed();
    let guard = RelayRig::guard(PublicRelays::with([rig.url.clone()]));
    let err = rig
        .push(Some(guard))
        .await
        .expect_err("no direct path: the push must fail");
    assert_eq!(
        format!("{err:#}"),
        no_direct_path_message("daemon", Duration::from_secs(2))
    );
    assert_eq!(
        rig.daemon.hellos.load(Ordering::SeqCst),
        0,
        "a Hello crossed the relay"
    );
}

#[tokio::test]
async fn connect_client_accepts_another_relay() {
    let rig = RelayRig::new().await;
    rig.seed();
    let guard = RelayRig::guard(PublicRelays::with([]));
    rig.push(Some(guard))
        .await
        .expect("push over another relay");
    rig.daemon.settle().await;
    rig.assert_pushed();
}

#[tokio::test]
async fn unguarded_client_syncs_over_the_relay() {
    let rig = RelayRig::new().await;
    rig.seed();
    rig.push(None).await.expect("push over the relay");
    rig.daemon.settle().await;
    rig.assert_pushed();
}

#[tokio::test]
async fn guarded_client_on_loopback_runs_as_today() {
    let (_map, url, _server) = iroh::test_utils::run_relay_server()
        .await
        .expect("test relay");
    let h = Harness::new().await;
    std::fs::write(h.local.path().join("a.txt"), b"direct").unwrap();
    let ropts = ReconnectOpts {
        relay_guard: Some(RelayRig::guard(PublicRelays::with([url]))),
        ..ReconnectOpts::default()
    };
    let opts = archive_opts();
    let (out, _) = within(h.run_reconnect(&opts, Flow::Push, ropts, h.local_side())).await;
    out.expect("push over loopback");
    assert_trees_equal(h.local.path(), h.export.path(), &opts.preserve);
}

/// A daemon whose relay is guarded, and that takes the test relay for
/// n0's, with `direct_timeout` 2 s.
async fn connect_daemon() -> RelayRig {
    RelayRig::with(
        |url| DaemonSettings {
            relay: Relay::Url(url.as_str().parse().unwrap()),
            direct_timeout: Duration::from_secs(2),
            ..DaemonSettings::default()
        },
        true,
    )
    .await
}

#[tokio::test]
async fn connect_daemon_refuses_a_relayed_push() {
    let rig = connect_daemon().await;
    rig.seed();
    let (res, redials) = rig.push_counting(None).await;
    let err = res.expect_err("no direct path: the daemon must refuse the push");
    assert!(
        format!("{err:#}").contains("allows syncs only over a direct path"),
        "{err:#}"
    );
    assert_eq!(redials, 0, "the refusal is final");
    assert!(rig.daemon.session_ids().is_empty(), "a session was hosted");
}

/// A client whose `--idle-timeout` (1 s) is shorter than the daemon's
/// wait for a direct path (2 s) still hears the daemon's reason: the wait
/// for the reply to its Hello outlasts its own `direct_timeout` (#459).
#[tokio::test]
async fn short_idle_timeout_still_hears_the_daemons_reason() {
    let rig = connect_daemon().await;
    rig.seed();
    let opts = irsync_engine::options::SyncOptions {
        idle_timeout: Some(Duration::from_secs(1)),
        direct_timeout: Some(Duration::from_secs(3)),
        ..archive_opts()
    };
    let (res, redials) = rig.push_to(b"m", None, &opts).await;
    let err = res.expect_err("no direct path: the daemon must refuse the push");
    assert!(
        format!("{err:#}").contains("allows syncs only over a direct path"),
        "{err:#}"
    );
    assert_eq!(redials, 0, "the refusal is final");
}

/// The client's own wait passes (it holds nothing back), but the daemon
/// never sees a path off n0's relays and refuses before any session is
/// acknowledged: the run fails once with the daemon's reason, and does not
/// redial for the length of `max`.
#[tokio::test]
async fn daemon_refusal_before_any_ack_is_final_for_a_guarded_client() {
    let rig = connect_daemon().await;
    rig.seed();
    let guard = RelayRig::guard(PublicRelays::with([]));
    let (res, redials) = rig.push_counting(Some(guard)).await;
    let err = res.expect_err("no direct path: the daemon must refuse the push");
    assert!(
        format!("{err:#}").contains("allows syncs only over a direct path"),
        "{err:#}"
    );
    assert_eq!(redials, 0, "redialled without an acknowledged session");
    assert!(rig.daemon.session_ids().is_empty(), "a session was hosted");
}

/// A push to a path the client has no grant for is refused at once, with
/// the no-access answer: the daemon checks access before it waits for a
/// direct path.
#[tokio::test]
async fn connect_daemon_refuses_an_unknown_path_before_waiting() {
    // Well over RELAY_LIMIT, so an answer in time cannot be the wait.
    let direct_timeout = Duration::from_secs(120);
    let rig = RelayRig::with(
        |url| DaemonSettings {
            relay: Relay::Url(url.as_str().parse().unwrap()),
            direct_timeout,
            ..DaemonSettings::default()
        },
        true,
    )
    .await;
    rig.seed();
    let start = Instant::now();
    let (res, redials) = rig.push_to(b"nope", None, &archive_opts()).await;
    let err = format!("{:#}", res.expect_err("no grant: the push must fail"));
    assert!(err.contains("no access to daemon:nope/"), "{err}");
    assert!(!err.contains("direct path"), "{err}");
    assert!(
        start.elapsed() < direct_timeout / 3,
        "{:?}",
        start.elapsed()
    );
    assert_eq!(redials, 0);
    rig.daemon.settle().await;
}

#[tokio::test]
async fn connect_daemon_answers_a_listing_over_the_relay() {
    let rig = connect_daemon().await;
    let hello = irsync_engine::session::hello(hello::Request::ListExports(ListExports {}));
    let list = within_relay(ask_with_retries(
        &rig.client,
        rig.daemon.addr.clone(),
        "daemon:",
        ReconnectOpts::default(),
        |conn| {
            let hello = hello.clone();
            async move { irsync_engine::session::engine::list_exports(&conn, hello).await }
        },
    ))
    .await
    .expect("a listing over the relay");
    let names: Vec<_> = list.into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["m"]);
}

#[tokio::test]
async fn transfer_daemon_lets_a_relayed_push_through() {
    let rig = RelayRig::with(
        |_| DaemonSettings {
            relay: Relay::Transfer,
            ..DaemonSettings::default()
        },
        true,
    )
    .await;
    rig.seed();
    rig.push(None).await.expect("push over the relay");
    rig.daemon.settle().await;
    rig.assert_pushed();
}
