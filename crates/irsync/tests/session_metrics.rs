//! The metrics of a whole session that breaks and resumes (#1248): over
//! all its connections, each side counts the session's listed entries,
//! skipped files and created entries once, as an undisturbed run would.
//!
//! The recorder is global, so this file is a test binary of its own, with
//! one test that runs its cases one after another and reads what each adds.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use common::{archive_opts, assert_trees_equal, Flow, Harness};
use irsync_engine::session::reconnect::ReconnectOpts;
use metrics_util::debugging::{DebugValue, DebuggingRecorder, Snapshotter};

const MIB: usize = 1024 * 1024;
const FILES: usize = 20;
/// Files already at the destination, the same as at the source.
const SEEDED: usize = 3;

/// Each counter's value, by name and labels.
type Values = BTreeMap<(String, Vec<(String, String)>), u64>;

fn snapshotter() -> &'static Snapshotter {
    static S: OnceLock<Snapshotter> = OnceLock::new();
    S.get_or_init(|| {
        let recorder = DebuggingRecorder::new();
        let s = recorder.snapshotter();
        metrics::set_global_recorder(recorder).expect("no other recorder");
        irsync_engine::telemetry::set_enabled(true);
        s
    })
}

fn values() -> Values {
    snapshotter()
        .snapshot()
        .into_vec()
        .into_iter()
        .filter_map(|(k, _, _, v)| {
            let DebugValue::Counter(n) = v else {
                return None;
            };
            let mut labels: Vec<_> = k
                .key()
                .labels()
                .map(|l| (l.key().to_owned(), l.value().to_owned()))
                .collect();
            labels.sort();
            Some(((k.key().name().to_owned(), labels), n))
        })
        .collect()
}

/// What one side (`client` or `daemon`) counted between `before` and
/// `after`: `(name, result or kind label, value)` for every counter that
/// grew, of the names this test is about.
fn added(before: &Values, after: &Values, side: &str) -> Vec<(String, String, u64)> {
    let mut rows: Vec<_> = after
        .iter()
        .filter(|((name, _), _)| {
            matches!(
                name.as_str(),
                "irsync_files_total"
                    | "irsync_entries_listed_total"
                    | "irsync_created_entries_total"
            )
        })
        .filter(|((_, labels), _)| labels.iter().any(|(k, v)| k == "side" && v == side))
        .filter_map(|(key, n)| {
            let grew = n - before.get(key).copied().unwrap_or(0);
            let label = key
                .1
                .iter()
                .find(|(k, _)| k == "result" || k == "kind")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            (grew > 0).then(|| (key.0.clone(), label, grew))
        })
        .collect();
    rows.sort();
    rows
}

/// What an undisturbed run of [`tree`] counts on each side: every entry
/// of the source listed, the seeded files skipped, the rest created, and
/// each file not seeded transferred once.
fn expected() -> Vec<(String, String, u64)> {
    let row = |n: &str, l: &str, v: usize| (n.to_owned(), l.to_owned(), v as u64);
    let mut rows = vec![
        // The files and the subdirectory.
        row("irsync_created_entries_total", "", FILES - SEEDED + 1),
        // The root and the subdirectory.
        row("irsync_entries_listed_total", "directory", 2),
        row("irsync_entries_listed_total", "regular", FILES),
        row("irsync_files_total", "skipped", SEEDED),
        row("irsync_files_total", "transferred", FILES - SEEDED),
    ];
    rows.sort();
    rows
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

/// `FILES` files of 2 MiB at `src`, two of them in a subdirectory; the
/// last `SEEDED` are already at `dst` as they are at `src`.
fn tree(src: &Path, dst: &Path) {
    fs::create_dir(src.join("sub")).unwrap();
    for i in 0..FILES {
        let name = if i < 2 {
            format!("sub/f{i:02}.bin")
        } else {
            format!("f{i:02}.bin")
        };
        fs::write(src.join(&name), data(2 * MIB, i as u32 + 1)).unwrap();
        if i >= FILES - SEEDED {
            fs::copy(src.join(&name), dst.join(&name)).unwrap();
            let t = fs::metadata(src.join(&name)).unwrap().modified().unwrap();
            common::set_modified(&dst.join(&name), t).unwrap();
        }
    }
}

fn fast() -> ReconnectOpts {
    ReconnectOpts {
        backoff_min: Duration::from_millis(100),
        ..ReconnectOpts::default()
    }
}

fn no_reconnect() -> ReconnectOpts {
    ReconnectOpts {
        max: Duration::ZERO,
        ..fast()
    }
}

/// A push and a pull whose connection drops partway resume the stored
/// plan; a pull whose stored plan is incomplete plans again. Either way,
/// each side counts what an undisturbed run counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumed_session_counts_its_entries_once() {
    let opts = archive_opts();
    // The receiver counts each file it places. The sender counts a file
    // once the receiver's word that it is placed arrives: a word lost with
    // the connection leaves a file it never counts, as the next connection
    // finds it placed. So the sender's transferred files may fall short.
    let check = |case: &str, flow: Flow, before: &Values| {
        let after = values();
        let receiver = match flow {
            Flow::Push => "daemon",
            Flow::Pull => "client",
        };
        for side in ["client", "daemon"] {
            let mut got = added(before, &after, side);
            let mut want = expected();
            if side != receiver {
                let at = |rows: &[(String, String, u64)]| {
                    rows.iter()
                        .position(|r| r.0 == "irsync_files_total" && r.1 == "transferred")
                };
                let sent = at(&got).map_or(0, |i| got.remove(i).2);
                let all = want.remove(at(&want).unwrap()).2;
                assert!(sent <= all, "{case}: {side} transferred {sent} of {all}");
            }
            assert_eq!(got, want, "{case}: {side}");
        }
    };
    tokio::time::timeout(Duration::from_secs(120), async {
        for flow in [Flow::Push, Flow::Pull] {
            let before = values();
            let h = Harness::new().await;
            tree(h.src(flow), h.dst(flow));
            h.daemon.sender_parallel(4);
            match flow {
                Flow::Push => h.daemon.fault.drop_after_bytes(10 * MIB as u64),
                Flow::Pull => h.daemon.fault.drop_after_files(5),
            }
            let (out, reconnects) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
            let out = out.unwrap_or_else(|e| panic!("{flow:?}: {e:#}"));
            assert!(h.daemon.fault.fired(), "{flow:?}: the fault never fired");
            assert_eq!(reconnects, 1, "{flow:?}");
            assert!(out.resumed, "{flow:?}");
            assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
            check(&format!("{flow:?}, the stored plan resumed"), flow, &before);
        }

        // Pull: the client is the receiver, so its stored plan decides.
        let flow = Flow::Pull;
        let before = values();
        let h = Harness::new().await;
        tree(h.src(flow), h.dst(flow));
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
        assert!(!rec.progress.done_file_ids.is_empty(), "nothing placed");
        rec.plan.plan_complete = false;
        ix.save_session(&rec.to_row()).unwrap();
        drop(ix);
        let (out, _) = h.run_reconnect(&opts, flow, fast(), h.local_side()).await;
        let out = out.unwrap_or_else(|e| panic!("{e:#}"));
        assert!(out.resumed);
        assert_trees_equal(h.src(flow), h.dst(flow), &opts.preserve);
        check("Pull, planned again", flow, &before);
    })
    .await
    .expect("test timed out after 120 s");
}
