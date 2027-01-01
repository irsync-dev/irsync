//! Reconnect and resume: a session outlives a dropped connection and a
//! restarted client, over loopback iroh endpoints with an in-process daemon.

mod common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::{archive_opts, assert_trees_equal, Flow, Harness};
use irsync_engine::session::engine::SessionRefused;
use irsync_engine::session::reconnect::ReconnectOpts;
use irsync_engine::session::PartsFault;
use irsync_proto::v1::error::Code;

const MIB: usize = 1024 * 1024;
const FILES: usize = 20;
const FILE_SIZE: usize = 2 * MIB;
const TOTAL: u64 = (FILES * FILE_SIZE) as u64;

/// The files under `root`, partial files included, one line each: path,
/// size and modification time (nanoseconds since the epoch).
fn tree_listing(root: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(md) = fs::symlink_metadata(&p) else {
                continue;
            };
            if md.is_dir() {
                walk(root, &p, out);
                continue;
            }
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            let rel = p.strip_prefix(root).unwrap_or(&p).display();
            out.push(format!("{rel} {} {mtime}", md.len()));
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

/// The bytes of `src`'s files a fresh session to `dst` need not send
/// again: a file already there with the same content whole, and of a
/// partial (`.irsync.NAME.part`) the chunks that already hold the
/// source's bytes at their place. That includes a chunk the receiver
/// wrote but had not checked yet when the connection dropped: the next
/// session checks it on disk and keeps it (#548).
fn reusable_bytes(src: &Path, dst: &Path) -> u64 {
    fn walk(src: &Path, dst: &Path, total: &mut u64) {
        for e in fs::read_dir(src).unwrap().flatten() {
            let (from, to) = (e.path(), dst.join(e.file_name()));
            if from.is_dir() {
                walk(&from, &to, total);
                continue;
            }
            let want = fs::read(&from).unwrap();
            if fs::read(&to).ok().as_deref() == Some(&want[..]) {
                *total += want.len() as u64;
                continue;
            }
            let part = dst.join(format!(".irsync.{}.part", e.file_name().to_string_lossy()));
            let Ok(have) = fs::read(part) else { continue };
            let good: Vec<u64> = irsync_proto::chunk::digest_bytes(&want)
                .chunks
                .iter()
                .filter(|c| {
                    let r = c.offset as usize..c.offset as usize + c.len as usize;
                    have.get(r.clone()) == Some(&want[r])
                })
                .map(|c| u64::from(c.len))
                .collect();
            *total += good.iter().sum::<u64>();
        }
    }
    let mut total = 0;
    walk(src, dst, &mut total);
    total
}

/// What the client's side of a session reported, per file: the literal
/// bytes it moved, and the files its planner found up to date (a pulling
/// client only). Collected while the session runs; [`SentLog::finish`]
/// ends it.
struct SentLog {
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<String>,
}

impl SentLog {
    fn start(local: &irsync_engine::session::LocalSide) -> SentLog {
        use irsync_engine::session::Event;
        use tokio::sync::broadcast::error::RecvError;
        let mut rx = local.bus.subscribe();
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let mut sent = std::collections::BTreeMap::<String, u64>::new();
            let mut skipped = Vec::new();
            let mut lagged = 0;
            let mut note = |e: Event| match e {
                Event::FileBytes(p, n) => {
                    *sent
                        .entry(String::from_utf8_lossy(p.as_bytes()).into_owned())
                        .or_default() += n;
                }
                Event::Skipped(p, _) => {
                    skipped.push(String::from_utf8_lossy(p.as_bytes()).into_owned())
                }
                _ => {}
            };
            loop {
                tokio::select! {
                    biased;
                    r = rx.recv() => match r {
                        Ok(e) => note(e),
                        Err(RecvError::Lagged(n)) => lagged += n,
                        Err(RecvError::Closed) => break,
                    },
                    _ = &mut stopped => {
                        while let Ok(e) = rx.try_recv() {
                            note(e);
                        }
                        break;
                    }
                }
            }
            skipped.sort();
            let sent: Vec<String> = sent.iter().map(|(p, n)| format!("{p} {n}")).collect();
            format!("sent: {sent:?}\nskipped: {skipped:?}\nevents missed: {lagged}")
        });
        SentLog { stop, task }
    }

    async fn finish(self) -> String {
        let _ = self.stop.send(());
        self.task.await.unwrap()
    }
}

async fn within60<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), f)
        .await
        .expect("test timed out after 60 s")
}

/// Deterministic pseudo-random bytes.
fn data(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(1);
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

/// 20 files of 2 MiB each, two of them in a subdirectory.
fn twenty_files(root: &Path) {
    fs::create_dir(root.join("sub")).unwrap();
    for i in 0..FILES {
        let name = if i < 2 {
            format!("sub/f{i:02}.bin")
        } else {
            format!("f{i:02}.bin")
        };
        fs::write(root.join(name), data(FILE_SIZE, i as u32 + 1)).unwrap();
    }
}

/// Drops the connection partway through. On a push the daemon receives and
/// counts bytes that arrived. On a pull it sends, and bytes it has written
/// may all still sit in QUIC's send buffer, since a data stream frees its
/// `--parallel` slot once its data is buffered (#1111): count placed files
/// there instead, so the resumed run has some to skip.
fn drop_midway(h: &Harness, flow: Flow) {
    match flow {
        Flow::Push => h.daemon.fault.drop_after_bytes(10 * MIB as u64),
        Flow::Pull => h.daemon.fault.drop_after_files(5),
    }
}

/// No reconnects: the first failure ends the run.
fn no_reconnect() -> ReconnectOpts {
    ReconnectOpts {
        max: Duration::ZERO,
        ..fast()
    }
}

/// Default reconnect options with a 100 ms first backoff.
fn fast() -> ReconnectOpts {
    ReconnectOpts {
        backoff_min: Duration::from_millis(100),
        ..ReconnectOpts::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connection_drop_mid_transfer_completes_byte_exact() {
    within60(async {
        let opts = archive_opts();
        for flow in [Flow::Push, Flow::Pull] {
            let h = Harness::new().await;
            twenty_files(h.src(flow));
            h.daemon.sender_parallel(4);
            drop_midway(&h, flow);

            let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
            let out = out.unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert!(h.daemon.fault.fired(), "{flow:?}: the fault never fired");
            assert_eq!(reconnects, 1, "{flow:?}");
            assert!(
                out.resumed,
                "{flow:?}: the second connection did not resume"
            );
            assert!(out.errors.is_empty(), "{flow:?}: {:?}", out.errors);
            assert!(
                out.bytes_transferred < TOTAL,
                "{flow:?}: resumed connection re-sent everything ({} bytes)",
                out.bytes_transferred
            );
            assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
        }
    })
    .await;
}

/// A push whose connection is lost just as the daemon finished, before
/// the client read `SessionDone`: the client redials and resumes the
/// finished session, rather than being told `BAD_SESSION` and running a
/// fresh one over a tree that is already up to date (#819).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_lost_at_session_done_resumes() {
    within60(async {
        let opts = archive_opts();
        let h = Harness::new().await;
        twenty_files(h.src(Flow::Push));
        let armed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        // Why the daemon kept a record, to show should it keep the wrong
        // one (#1219).
        let kept = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        {
            let mut hooks = h.daemon.hooks.lock().unwrap();
            hooks.drop_at_done = Some(armed.clone());
            hooks.kept = Some(kept.clone());
        }
        let (out, reconnects) = h
            .run_reconnect(&opts, Flow::Push, fast(), h.local_side())
            .await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(
            !armed.load(std::sync::atomic::Ordering::SeqCst),
            "the fault never fired"
        );
        assert_eq!(reconnects, 1);
        assert!(out.resumed, "the redial started a fresh session");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.local.path(), h.export.path(), &opts.preserve);
        // The resumed connection ended cleanly: the daemon forgot it.
        // The first connection keeps it, lost at its end; the second must not.
        let kept = kept.lock().unwrap();
        assert!(
            stored(&h).is_empty(),
            "the finished session was kept; the daemon kept a record {} times: {kept:#?}",
            kept.len()
        );
        assert_eq!(kept.len(), 1, "{kept:#?}");
    })
    .await;
}

/// A session whose client read its end, but whose close never reached the
/// daemon: a close is a single packet, sent once. The daemon forgets the
/// session all the same, as the client ended its control stream (#1219).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finished_session_whose_close_is_lost_is_forgotten() {
    within60(async {
        let opts = archive_opts();
        for flow in [Flow::Push, Flow::Pull] {
            let h = Harness::new().await;
            fs::write(h.src(flow).join("f"), data(1024, 3)).unwrap();
            let kept = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            h.daemon.hooks.lock().unwrap().kept = Some(kept.clone());
            let conn = h
                .client
                .connect(h.daemon.addr.clone(), irsync_proto::ALPN)
                .await
                .unwrap();
            irsync_engine::net::tap::ConnTap::of(&conn).set_local_id(h.client.id());
            let out = irsync_engine::session::engine::run_client(
                conn.clone(),
                Harness::hello(flow),
                h.local_side(),
                &opts,
            )
            .await
            .unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert!(out.errors.is_empty(), "{flow:?}: {:?}", out.errors);
            // Not the `done` a client closes with: the daemon sees the
            // connection end another way, as when that packet is lost.
            conn.close(99u32.into(), b"lost");
            h.daemon.settle().await;
            let kept = kept.lock().unwrap();
            assert!(stored(&h).is_empty(), "{flow:?}: kept: {kept:#?}");
            assert!(kept.is_empty(), "{flow:?}: {kept:#?}");
        }
    })
    .await;
}

/// A push whose listing stream fails while the connection stays up: the
/// daemon's session fails with a transport error, and the client redials
/// and resumes it, rather than being sent an `Error` it must take as final
/// (#820).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_listing_stream_resumes() {
    within60(async {
        let opts = archive_opts();
        let h = Harness::new().await;
        twenty_files(h.src(Flow::Push));
        let fault = PartsFault::after(5);
        let mut local = h.local_side();
        local.hooks.reset_listing_after = Some(fault.clone());
        let (out, reconnects) = h.run_reconnect(&opts, Flow::Push, fast(), local).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(fault.fired(), "the fault never fired");
        assert_eq!(reconnects, 1);
        assert!(out.resumed, "the redial did not resume");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.local.path(), h.export.path(), &opts.preserve);
    })
    .await;
}

/// A bug in the client's planner (a pull) ends the run at once, with the
/// panic's message: it is not a lost connection, and a redial would only
/// hit it again (#810).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_planner_panic_is_not_redialled() {
    within60(async {
        let h = Harness::new().await;
        fs::write(h.src(Flow::Pull).join("f"), data(1024, 3)).unwrap();
        let mut local = h.local_side();
        local.hooks.panic_planner = true;
        let (out, reconnects) = h
            .run_reconnect(&archive_opts(), Flow::Pull, fast(), local)
            .await;
        let err = format!("{:#}", out.expect_err("the planner panicked"));
        assert!(err.contains("planner panicked"), "{err}");
        assert!(err.contains("test hook"), "{err}");
        assert_eq!(reconnects, 0, "{err}");
    })
    .await;
}

/// On tokio's paused clock over a clean link (`test-wan`), so the time
/// it takes is irsync's own waits, not how busy the machine is (#705).
#[cfg(feature = "netsim")]
#[tokio::test(start_paused = true)]
async fn stalled_connection_is_dropped_after_timeout() {
    use irsync_engine::net::netsim::ProfileName;
    for flow in [Flow::Push, Flow::Pull] {
        common::with_netsim(ProfileName::TestWan, 1, async {
            let h = Harness::new().await;
            fs::write(h.src(flow).join("f"), data(100 * 1024, 3)).unwrap();
            // The daemon acknowledges Hello, then goes silent.
            h.daemon.fault.stall_after_ack_once();
            let mut opts = archive_opts();
            opts.idle_timeout = Some(Duration::from_secs(2));
            let start = tokio::time::Instant::now();
            let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
            let elapsed = start.elapsed();
            let out = out.unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert!(out.errors.is_empty(), "{flow:?}: {:?}", out.errors);
            // Redialled once and resumed (the daemon stored the session
            // before its `HelloAck`).
            assert_eq!(reconnects, 1, "{flow:?}");
            assert!(out.resumed, "{flow:?}: the redial did not resume");
            // Dropped after the idle timeout, not before it, and only once:
            // a second timeout would take the run past twice the timeout.
            let timeout = opts.idle_timeout.unwrap();
            assert!(
                (timeout..2 * timeout).contains(&elapsed),
                "{flow:?}: took {elapsed:?}"
            );
            assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
        })
        .await;
    }
}

/// The connection is lost before the daemon has set up the session it
/// acknowledged (a slow daemon, as on a busy FreeBSD VM): the client
/// still resumes it on the next connection (#423).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_lost_before_the_daemon_set_up_resumes() {
    within60(async {
        let opts = archive_opts();
        let flow = Flow::Push;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        h.daemon.fault.pause_after_ack_once();
        let fault = PartsFault::after(1);
        let mut local = h.local_side();
        local.hooks.drop_after_listing = Some(fault.clone());
        let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), local).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(fault.fired(), "the fault never fired");
        assert!(reconnects >= 1, "no reconnect");
        assert!(out.resumed, "the second connection did not resume");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resumed_pull_keeps_inflight_cap() {
    within60(async {
        let opts = archive_opts();
        let flow = Flow::Pull;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        h.daemon.sender_parallel(4);
        drop_midway(&h, flow);
        let (first, _) = h
            .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
            .await;
        assert!(first.is_err());
        // The restarted client resumes the stored plan with a cap of 2.
        let peak = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut local = h.local_side();
        local.hooks.max_inflight = Some(2);
        local.hooks.inflight_peak = Some(peak.clone());
        let (second, _) = h.run_reconnect(&opts, flow, fast(), local).await;
        let second = second.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(second.resumed);
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        let peak = peak.load(std::sync::atomic::Ordering::SeqCst);
        assert!((1..=2).contains(&peak), "peak in flight {peak}");
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn client_restart_resumes_same_session() {
    within60(async {
        let opts = archive_opts();
        for flow in [Flow::Push, Flow::Pull] {
            let h = Harness::new().await;
            twenty_files(h.src(flow));
            h.daemon.sender_parallel(4);
            drop_midway(&h, flow);

            // First "process": the connection drops and it gives up.
            let (first, reconnects) = h
                .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
                .await;
            assert!(first.is_err(), "{flow:?}: first run should fail");
            assert_eq!(reconnects, 0, "{flow:?}");
            let ids = h.daemon.session_ids();
            assert_eq!(ids.len(), 1, "{flow:?}");

            // Second "process": a fresh LocalSide over the same dirs and state.
            let (second, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
            let second = second.unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert_eq!(reconnects, 0, "{flow:?}");
            assert!(second.resumed, "{flow:?}: HelloAck.resumed was false");
            assert_eq!(second.session_id, ids[0], "{flow:?}: not the same session");
            assert!(second.errors.is_empty(), "{flow:?}: {:?}", second.errors);
            assert!(
                second.bytes_transferred < TOTAL,
                "{flow:?}: run 2 sent {} of {TOTAL} bytes",
                second.bytes_transferred
            );
            assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);

            // A finished session is gone: the next run starts fresh.
            let (third, _) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
            let third = third.unwrap();
            assert!(!third.resumed, "{flow:?}: finished session resumed again");
            assert_eq!(third.bytes_transferred, 0, "{flow:?}");
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_resume_flag_starts_fresh() {
    within60(async {
        let mut opts = archive_opts();
        for flow in [Flow::Push, Flow::Pull] {
            let h = Harness::new().await;
            twenty_files(h.src(flow));
            h.daemon.sender_parallel(4);
            h.daemon.fault.drop_after_bytes(30 * MIB as u64);

            let (first, _) = h
                .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
                .await;
            assert!(first.is_err(), "{flow:?}: first run should fail");
            let after_first = tree_listing(h.dst(flow));
            // How much of the first run reached the disk, not how much the
            // daemon had sent when it dropped the connection: on a slow
            // runner most of that can still be in flight, and is lost.
            let reusable = reusable_bytes(h.src(flow), h.dst(flow));

            opts.no_resume = true;
            let local = h.local_side();
            let log = SentLog::start(&local);
            let (second, _) = h.run_reconnect(&opts, flow, fast(), local).await;
            let log = log.finish().await;
            opts.no_resume = false;
            let second = second.unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert!(!second.resumed, "{flow:?}: --no-resume resumed");
            assert_ne!(second.session_id, h.daemon.session_ids()[0], "{flow:?}");
            assert!(second.errors.is_empty(), "{flow:?}: {:?}", second.errors);
            // Placed files are up to date and partial files are adopted:
            // nothing that was already there is sent again.
            assert!(
                second.bytes_transferred <= TOTAL - reusable,
                "{flow:?}: fresh session sent {} of {TOTAL} bytes, \
                 though {reusable} were there already\n\
                 {log}\n\
                 destination after the first run:\n{}",
                second.bytes_transferred,
                after_first.join("\n")
            );
            assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn foreign_client_cannot_resume_session() {
    within60(async {
        let opts = archive_opts();
        let flow = Flow::Push;
        let (h, guest) = Harness::with_guest().await;
        twenty_files(h.src(flow));
        h.daemon.sender_parallel(4);
        drop_midway(&h, flow);
        let (first, _) = h
            .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
            .await;
        assert!(first.is_err());
        let id = h.daemon.session_ids()[0];

        // Another authorised key presents the dormant session's id.
        let guest_dir = tempfile::tempdir().unwrap();
        let guest_state =
            irsync_engine::platform::testdir::until_test_ends(tempfile::tempdir().unwrap());
        fs::write(guest_dir.path().join("evil.txt"), b"not yours").unwrap();
        let side = Harness::side_for(guest_dir.path(), guest_state.path());
        let conn = guest
            .connect(h.daemon.addr.clone(), irsync_proto::ALPN)
            .await
            .unwrap();
        let mut hello = Harness::hello(flow);
        hello.req.session_id = id.to_vec();
        let err = irsync_engine::session::engine::run_client(conn.clone(), hello, side, &opts)
            .await
            .expect_err("foreign client resumed a session");
        conn.close(0u32.into(), b"done");
        let refused = err
            .chain()
            .find_map(|e| e.downcast_ref::<SessionRefused>())
            .unwrap_or_else(|| panic!("not a refusal: {err:#}"));
        assert_eq!(refused.code, Code::BadSession);
        assert!(!h.export.path().join("evil.txt").exists());

        // The owner can still resume it.
        let (again, _) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        let again = again.unwrap();
        assert!(again.resumed);
        assert_eq!(again.session_id, id);
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incomplete_plan_resumes_with_fresh_listing() {
    within60(async {
        let opts = archive_opts();
        // Pull: the client is the receiver, so its stored plan decides.
        let flow = Flow::Pull;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        h.daemon.sender_parallel(4);
        // Cut after files are placed, not after bytes are sent: on a busy
        // machine the client can have the bytes but not yet have placed a
        // single file (#686).
        h.daemon.fault.drop_after_files(5);
        let (first, _) = h
            .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
            .await;
        assert!(first.is_err());
        let id = h.daemon.session_ids()[0];

        // As if the connection had dropped before planning finished.
        let mut ix =
            irsync_engine::index::Index::open(h.client_state.path(), h.local.path()).unwrap();
        let row = ix.load_session_by_id(&id).unwrap().expect("stored session");
        let mut rec = irsync_engine::session::SessionRecord::from_row(&row).unwrap();
        assert!(rec.plan.plan_complete);
        assert!(
            !rec.progress.done_file_ids.is_empty(),
            "nothing placed in run 1"
        );
        rec.plan.plan_complete = false;
        ix.save_session(&rec.to_row()).unwrap();
        drop(ix);

        let (out, _) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(out.resumed);
        assert_eq!(out.session_id, id);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(out.bytes_transferred < TOTAL, "{}", out.bytes_transferred);
        // Files placed before the drop count as up to date, not as transferred.
        assert!(out.files_skipped >= rec.progress.done_file_ids.len() as u64);
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
    })
    .await;
}

/// A folder the sender could not list is still named when the connection
/// drops after planning: the resumed session has no listing of its own to
/// learn it from (#1417).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_pull_names_the_folder_the_sender_could_not_list() {
    use irsync_engine::platform::testutil::set_mode;
    if irsync_engine::platform::is_root() {
        eprintln!("skipping: root can read a mode-000 directory");
        return;
    }
    within60(async {
        let opts = archive_opts();
        let flow = Flow::Pull;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        let locked = h.src(flow).join("locked");
        fs::create_dir(&locked).unwrap();
        set_mode(&locked, 0o000).unwrap();
        h.daemon.sender_parallel(4);
        h.daemon.fault.drop_after_files(5);
        let (first, _) = h
            .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
            .await;
        assert!(first.is_err());
        let id = h.daemon.session_ids()[0];
        {
            let ix =
                irsync_engine::index::Index::open(h.client_state.path(), h.local.path()).unwrap();
            let row = ix.load_session_by_id(&id).unwrap().expect("stored session");
            let rec = irsync_engine::session::SessionRecord::from_row(&row).unwrap();
            assert!(rec.plan.plan_complete);
        }

        let (out, _) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        set_mode(&locked, 0o755).unwrap();
        // The copy has the mode too, and with it the temporary folder could
        // not be removed.
        set_mode(&h.dst(flow).join("locked"), 0o755).unwrap();
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(out.resumed);
        let named = out
            .errors
            .iter()
            .filter(|(p, _)| p.as_bytes() == b"locked")
            .count();
        assert_eq!(named, 1, "{:?}", out.errors);
        assert_eq!(out.exit_code(), 23);
    })
    .await;
}

/// A session whose plan was not saved complete before the drop plans
/// again on the next connection. What the first connection created is at
/// the destination by then, but still counts as created: `--stats` shows
/// the same count as an undisturbed run (#704).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incomplete_plan_resume_reports_the_created_count() {
    within60(async {
        let opts = archive_opts();
        // Pull: the client is the receiver, so its stored plan decides.
        let flow = Flow::Pull;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        h.daemon.sender_parallel(4);
        h.daemon.fault.drop_after_files(5);
        let (first, _) = h
            .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
            .await;
        assert!(first.is_err());
        let id = h.daemon.session_ids()[0];

        // As if the connection had dropped before the complete plan was saved.
        let mut ix =
            irsync_engine::index::Index::open(h.client_state.path(), h.local.path()).unwrap();
        let row = ix.load_session_by_id(&id).unwrap().expect("stored session");
        let mut rec = irsync_engine::session::SessionRecord::from_row(&row).unwrap();
        assert!(
            !rec.progress.done_file_ids.is_empty(),
            "nothing placed in run 1"
        );
        rec.plan.plan_complete = false;
        ix.save_session(&rec.to_row()).unwrap();
        drop(ix);

        let (out, _) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(out.resumed);
        // The files and the directory.
        assert_eq!(out.created, FILES as u64 + 1);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unknown_session_falls_back_to_fresh() {
    within60(async {
        let opts = archive_opts();
        let flow = Flow::Pull;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        h.daemon.sender_parallel(4);
        drop_midway(&h, flow);
        let (first, _) = h
            .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
            .await;
        assert!(first.is_err());
        // The daemon forgot the session (e.g. dormant-session GC).
        let gone = h
            .daemon_index()
            .delete_sessions_older_than(Duration::ZERO)
            .unwrap();
        assert_eq!(gone.len(), 1);

        let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(reconnects, 0, "BAD_SESSION is not a reconnect");
        assert!(!out.resumed);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn daemon_that_drops_after_ack_respects_max() {
    within60(async {
        let opts = archive_opts();
        let flow = Flow::Push;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        h.daemon.fault.drop_after_ack();
        let ropts = ReconnectOpts {
            max: Duration::from_secs(3),
            ..fast()
        };
        let started = std::time::Instant::now();
        let (out, reconnects) = h.run_reconnect(&opts, flow, ropts, h.local_side()).await;
        let took = started.elapsed();
        let err = out.expect_err("a daemon that never lets data through cannot succeed");
        assert!(
            took < Duration::from_secs(10),
            "gave up after {took:?}: {err:#}"
        );
        assert!(
            took >= Duration::from_secs(3),
            "gave up early ({took:?}): {err:#}"
        );
        assert!(reconnects >= 2, "only {reconnects} reconnects");
        let hellos = h.daemon.hellos.load(std::sync::atomic::Ordering::SeqCst);
        assert!(hellos >= 3, "only {hellos} connections reached the daemon");
    })
    .await;
}

/// Pushes one multi-chunk file with the client's data streams cut short by `hook`.
async fn push_with_truncation(
    hook: std::sync::Arc<irsync_engine::data_stream::TruncateHook>,
) -> (anyhow::Result<irsync_engine::session::Outcome>, Harness) {
    let opts = archive_opts();
    let flow = Flow::Push;
    let h = Harness::new().await;
    fs::write(h.src(flow).join("big.bin"), data(4 * MIB, 77)).unwrap();
    fs::write(h.src(flow).join("small.txt"), b"fine").unwrap();
    let mut local = h.local_side();
    local.hooks.truncate_streams = Some(hook);
    let out = h.run_side(&opts, flow, local).await;
    (out, h)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn short_stream_is_re_requested_and_completes() {
    within60(async {
        let hook = irsync_engine::data_stream::TruncateHook::once(2);
        let (out, h) = push_with_truncation(hook.clone()).await;
        let out = out.unwrap();
        assert_eq!(hook.fired(), 1, "the stream was never cut");
        assert_eq!(
            h.daemon
                .rerequests
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.files_transferred, 2);
        assert_trees_equal(
            h.src(Flow::Push),
            h.dst(Flow::Push),
            &archive_opts().preserve,
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn four_short_streams_give_write_error() {
    within60(async {
        let hook = irsync_engine::data_stream::TruncateHook::always(2);
        let (out, h) = push_with_truncation(hook.clone()).await;
        let out = out.unwrap();
        // The first stream and three re-requests, all cut short.
        assert_eq!(hook.fired(), 4);
        assert_eq!(
            h.daemon
                .rerequests
                .load(std::sync::atomic::Ordering::SeqCst),
            3
        );
        assert_eq!(out.exit_code(), 23);
        assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
        let (path, msg) = &out.errors[0];
        assert_eq!(path.as_bytes(), b"big.bin");
        assert!(msg.contains("incomplete after retries"), "{msg}");
        assert_eq!(out.files_transferred, 1);
        assert!(!h.dst(Flow::Push).join("big.bin").exists());
        assert_eq!(
            fs::read(h.dst(Flow::Push).join("small.txt")).unwrap(),
            b"fine"
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_progress_resets_idle_watchdog() {
    within60(async {
        // A pull whose finalize (sync + re-hash on slow storage) takes 3 s
        // with nothing on the wire: local progress keeps the client's 2 s
        // inactivity watchdog quiet, so no reconnect.
        let flow = Flow::Pull;
        let h = Harness::new().await;
        fs::write(h.src(flow).join("f"), data(FILE_SIZE, 7)).unwrap();
        let mut opts = archive_opts();
        opts.idle_timeout = Some(Duration::from_secs(2));
        let mut local = h.local_side();
        local.hooks.slow_finalize = Some(Duration::from_secs(3));
        let start = std::time::Instant::now();
        let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), local).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(start.elapsed() >= Duration::from_secs(3));
        assert_eq!(reconnects, 0);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peer_local_progress_resets_idle_watchdog() {
    within60(async {
        // A push whose daemon-side finalize takes 3 s with nothing on the
        // wire: the daemon's heartbeats keep the client's 1 s inactivity
        // watchdog quiet, so no reconnect (R35; irsync-stress found the
        // same silence with `-c` and multi-gigabyte files).
        let flow = Flow::Push;
        let h = Harness::new().await;
        *h.daemon.slow_finalize.lock().unwrap() = Some(Duration::from_secs(3));
        fs::write(h.src(flow).join("f"), data(FILE_SIZE, 7)).unwrap();
        let mut opts = archive_opts();
        opts.idle_timeout = Some(Duration::from_secs(1));
        let start = std::time::Instant::now();
        let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(start.elapsed() >= Duration::from_secs(3));
        assert_eq!(reconnects, 0, "the client's watchdog fired");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
    })
    .await;
}

/// The daemon-as-sender fault counts bytes put on the wire, chunk by chunk,
/// not whole sends as they finish: with every file streaming at once, the
/// latter would fire only after all the data had left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sender_fault_counts_bytes_on_the_wire_not_finished_sends() {
    within60(async {
        let opts = archive_opts();
        let flow = Flow::Pull;
        let h = Harness::new().await;
        twenty_files(h.src(flow));
        h.daemon.fault.drop_after_bytes(TOTAL - MIB as u64);
        let (first, _) = h
            .run_reconnect(&opts, flow, no_reconnect(), h.local_side())
            .await;
        assert!(h.daemon.fault.fired());
        assert!(first.is_err(), "{:?}", first.map(|o| o.bytes_transferred));
    })
    .await;
}

/// A server that never answers is not redialled for the whole reconnect
/// window: after `dial_retries` retries with growing waits the client gives
/// up (the default, none at all, and a custom count).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unreachable_server_gives_up_after_dial_retries() {
    use irsync_engine::session::reconnect::{run_with_reconnect, ConnState};
    within60(async {
        let h = Harness::new().await;
        // Nobody holds this key and the client has no way to look it up.
        let nobody = iroh::SecretKey::from_bytes(&[42; 32]).public();
        for (dial_retries, gave_up) in [
            (
                ReconnectOpts::default().dial_retries,
                "gave up after 5 attempts",
            ),
            (0, "gave up after 1 attempt:"),
            (2, "gave up after 3 attempts"),
        ] {
            let ropts = ReconnectOpts {
                backoff_min: Duration::from_millis(10),
                dial_retries,
                ..ReconnectOpts::default()
            };
            let mut retries = 0;
            let res = run_with_reconnect(
                &h.client,
                nobody,
                "nobody:m/",
                |_| Harness::hello(Flow::Push),
                h.local_side(),
                &archive_opts(),
                ropts,
                |s| {
                    if matches!(s, ConnState::Reconnecting { .. }) {
                        retries += 1;
                    }
                },
            )
            .await;
            let err = format!("{:#}", res.expect_err("an unreachable server must fail"));
            assert_eq!(retries, dial_retries, "{err}");
            assert!(err.contains(gave_up), "{dial_retries}: {err}");
            assert!(err.contains("prints it on its daemon line"), "{err}");
        }
    })
    .await;
}

/// A server that never answers fails with `NeverReached`: after the dial
/// retries, when the reconnect window ran out first, and when the first
/// dial is bounded by `first_dial_timeout` (instead of iroh's 60 s).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn never_reached_is_marked_and_first_dial_is_bounded() {
    use irsync_engine::session::reconnect::{run_with_reconnect, NeverReached};
    within60(async {
        let h = Harness::new().await;
        let nobody = iroh::SecretKey::from_bytes(&[43; 32]).public();
        // Nothing listens there: a dial waits for the handshake timeout.
        let dead = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let silent = iroh::EndpointAddr::from_parts(nobody, [iroh::TransportAddr::Ip(dead)]);
        let base = ReconnectOpts {
            backoff_min: Duration::from_millis(10),
            ..ReconnectOpts::default()
        };
        for (target, ropts) in [
            (
                silent.clone(),
                ReconnectOpts {
                    dial_retries: 1,
                    first_dial_timeout: Some(Duration::from_millis(300)),
                    ..base.clone()
                },
            ),
            (
                // Another key: the endpoint now knows the dead address for `nobody`.
                iroh::EndpointAddr::from(iroh::SecretKey::from_bytes(&[44; 32]).public()),
                ReconnectOpts {
                    max: Duration::ZERO,
                    ..base
                },
            ),
        ] {
            let started = std::time::Instant::now();
            let bounded = ropts.first_dial_timeout.is_some();
            let res = run_with_reconnect(
                &h.client,
                target,
                "nobody:m/",
                |_| Harness::hello(Flow::Push),
                h.local_side(),
                &archive_opts(),
                ropts,
                |_| {},
            )
            .await;
            let err = res.expect_err("an unreachable server must fail");
            assert!(err.downcast_ref::<NeverReached>().is_some(), "{err:#}");
            assert!(started.elapsed() < Duration::from_secs(10), "{err:#}");
            if bounded {
                assert!(format!("{err:#}").contains("no answer within"), "{err:#}");
            }
        }
    })
    .await;
}

/// A connection the daemon closes before the request's stream is open, as
/// a reload that replaces the endpoint does, is a failed try like any lost
/// connection: it is dialled again, not taken for the daemon's answer (#1379).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_closed_before_the_request_is_dialled_again() {
    use irsync_engine::session::reconnect::{ask_with_retries, NeverReached};
    use irsync_proto::v1::{hello, ListExports};
    within60(async {
        let server = common::client_endpoint().await;
        let client = common::client_endpoint().await;
        let addr = iroh::EndpointAddr::from_parts(
            server.id(),
            server
                .bound_sockets()
                .into_iter()
                .map(iroh::TransportAddr::Ip),
        );
        let accepting = server.clone();
        let closer = tokio::spawn(async move {
            while let Some(inc) = accepting.accept().await {
                if let Ok(conn) = inc.await {
                    conn.close(0u32.into(), b"reloading");
                }
            }
        });
        let hello = irsync_engine::session::hello(hello::Request::ListExports(ListExports {}));
        let res = ask_with_retries(
            &client,
            addr,
            "server:",
            ReconnectOpts {
                dial_retries: 1,
                backoff_min: Duration::from_millis(10),
                ..ReconnectOpts::default()
            },
            |conn| {
                let hello = hello.clone();
                async move {
                    // The close is in before the stream is asked for.
                    conn.closed().await;
                    irsync_engine::session::engine::list_exports(&conn, hello).await
                }
            },
        )
        .await;
        let err = res.expect_err("no listing from a daemon that only closes");
        assert!(
            format!("{err:#}").contains("gave up after 2 attempts"),
            "{err:#}"
        );
        // It was reached: this is not a daemon that cannot be found.
        assert!(err.downcast_ref::<NeverReached>().is_none(), "{err:#}");
        closer.abort();
        server.close().await;
    })
    .await;
}

/// A session resumed from its stored plan lists nothing again, so what it
/// reports as listed (`--stats`, the "total size" trailer) has to come from
/// the first connection's listing: the same totals as an undisturbed run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resumed_session_reports_the_listed_totals() {
    within60(async {
        let opts = archive_opts();
        for flow in [Flow::Push, Flow::Pull] {
            let plain = Harness::new().await;
            twenty_files(plain.src(flow));
            let want = plain
                .run(&opts, flow)
                .await
                .unwrap_or_else(|e| panic!("{flow:?}: {e:#}"))
                .listed;
            assert_eq!(want.total_size, TOTAL, "{flow:?}");

            let h = Harness::new().await;
            twenty_files(h.src(flow));
            h.daemon.sender_parallel(4);
            drop_midway(&h, flow);
            let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
            let out = out.unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert_eq!(reconnects, 1, "{flow:?}");
            assert!(
                out.resumed,
                "{flow:?}: the second connection did not resume"
            );
            assert_eq!(out.listed, want, "{flow:?}");
        }
    })
    .await;
}

/// A session resumed from its stored plan plans nothing again, so the
/// number of created items (`--stats`) has to come from the first
/// connection's planning: the same count as an undisturbed run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resumed_session_reports_the_created_count() {
    within60(async {
        let opts = archive_opts();
        for flow in [Flow::Push, Flow::Pull] {
            let plain = Harness::new().await;
            twenty_files(plain.src(flow));
            let want = plain
                .run(&opts, flow)
                .await
                .unwrap_or_else(|e| panic!("{flow:?}: {e:#}"))
                .created;
            // The files and the directory.
            assert_eq!(want, FILES as u64 + 1, "{flow:?}");

            let h = Harness::new().await;
            twenty_files(h.src(flow));
            h.daemon.sender_parallel(4);
            drop_midway(&h, flow);
            let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
            let out = out.unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert_eq!(reconnects, 1, "{flow:?}");
            assert!(
                out.resumed,
                "{flow:?}: the second connection did not resume"
            );
            assert_eq!(out.created, want, "{flow:?}");
        }
    })
    .await;
}

/// One interrupted push of the local tree into `m/<sub>`: the daemon is
/// left with a dormant session for it. Returns that session's id.
async fn interrupted_push(h: &Harness, sub: &str) -> [u8; 16] {
    let before = h.daemon.session_ids().len();
    let mut hello = Harness::hello(Flow::Push);
    hello.req.path = format!("m/{sub}").into_bytes();
    h.daemon.fault.drop_again_after_bytes(2 * MIB as u64);
    let (out, _) = h
        .run_reconnect_hello(&archive_opts(), hello, no_reconnect(), h.local_side())
        .await;
    assert!(out.is_err(), "{sub}: the push was not interrupted");
    let ids = h.daemon.session_ids();
    assert_eq!(ids.len(), before + 1, "{sub}");
    ids[before]
}

/// The ids of the sessions the daemon has stored for export `m`, sorted.
fn stored(h: &Harness) -> Vec<[u8; 16]> {
    let rows = h.daemon_index().all_sessions().unwrap();
    sorted(rows.iter().map(|s| s.id))
}

fn sorted(ids: impl IntoIterator<Item = [u8; 16]>) -> Vec<[u8; 16]> {
    let mut v: Vec<_> = ids.into_iter().collect();
    v.sort();
    v
}

/// A key that leaves more dormant sessions than the daemon's limit loses
/// the oldest one, and only that one. The sync it belonged to still works:
/// it plans afresh.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_keeps_only_so_many_dormant_sessions() {
    use std::sync::atomic::Ordering::SeqCst;
    within60(async {
        let h = Harness::new().await;
        for i in 0..4 {
            fs::write(h.local.path().join(format!("f{i}")), data(2 * MIB, i + 1)).unwrap();
        }
        h.daemon.max_dormant.store(2, SeqCst);
        let a = interrupted_push(&h, "a").await;
        let b = interrupted_push(&h, "b").await;
        assert_eq!(stored(&h), sorted([a, b]));
        let c = interrupted_push(&h, "c").await;
        assert_eq!(
            stored(&h),
            sorted([b, c]),
            "the oldest was not the one dropped"
        );

        // Zero is no limit.
        h.daemon.max_dormant.store(0, SeqCst);
        let d = interrupted_push(&h, "d").await;
        let e = interrupted_push(&h, "e").await;
        assert_eq!(stored(&h), sorted([b, c, d, e]));
        // The limit is read when a session ends, so a lowered one applies
        // from the next session on.
        h.daemon.max_dormant.store(1, SeqCst);
        let f = interrupted_push(&h, "f").await;
        assert_eq!(stored(&h), sorted([f]));

        // The client still has its record of the dropped session. The
        // daemon no longer knows it, so the same push starts over, and
        // finishes. (Last: its files would make the later pushes too cheap
        // to interrupt.)
        let mut hello = Harness::hello(Flow::Push);
        hello.req.path = b"m/a".to_vec();
        let opts = archive_opts();
        let (out, _) = h
            .run_reconnect_hello(&opts, hello, fast(), h.local_side())
            .await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(!out.resumed);
        assert_ne!(out.session_id, a);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.local.path(), &h.export.path().join("a"), &opts.preserve);
        assert_eq!(stored(&h), sorted([f]));
    })
    .await;
}
