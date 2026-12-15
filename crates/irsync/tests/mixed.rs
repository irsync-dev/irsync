//! Sessions between a Unix side and a Windows side, in one process: the
//! test hook `SideHooks::local_family` makes the daemon or the client act
//! as the other kind of system, so these run on every platform. What only
//! a real Windows disk shows (NTFS's time range, a link's kind) is checked
//! where the local side really is Windows, and said so where it is not.

mod common;

use irsync_cli::cli::FromArgs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::Duration;

use common::{Flow, Harness};
use irsync_cli::cli::Args;
use irsync_engine::options::SyncOptions;
use irsync_engine::platform::Platform;
use irsync_engine::session::{Event, EventLog, LocalSide};
use irsync_proto::v1::{file_entry::Kind, listing_frame::Frame, sender_frame::Msg as S, FileEntry};

async fn within60<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), f)
        .await
        .expect("test timed out after 60 s")
}

/// `irsync` with `flags` (`-a`, `-rtog`, ...).
fn opts(flags: &str) -> SyncOptions {
    SyncOptions::from_args(&Args::try_parse_from(["irsync", flags, "src/", "host:m/"]).unwrap())
}

/// Makes the daemon act as `daemon` and returns the client's side, acting
/// as `client`, with its receiver events logged in `log`.
fn sides(h: &Harness, daemon: Platform, client: Platform, log: &EventLog) -> LocalSide {
    h.daemon.hooks.lock().unwrap().local_family = Some(daemon);
    let mut local = h.local_side();
    local.hooks.local_family = Some(client);
    local.hooks.events = Some(log.clone());
    local
}

/// The daemon's outgoing listing entry for `path` goes out changed by `f`.
fn tamper_entry(h: &Harness, path: &'static [u8], f: fn(&mut FileEntry)) {
    h.daemon.hooks.lock().unwrap().tamper_listing = Some(Arc::new(move |frame| {
        let mut frame = frame;
        if let Frame::Entry(e) = &mut frame {
            if e.path == path {
                f(e);
            }
        }
        vec![frame]
    }));
}

/// Every chunk list the daemon sends goes out with its stat changed by `f`.
fn tamper_stats(h: &Harness, f: fn(&mut irsync_proto::v1::SourceStat)) {
    h.daemon.hooks.lock().unwrap().tamper_sender_frames = Some(Arc::new(move |msg| {
        let mut msg = msg;
        if let S::ChunkListStart(s) = &mut msg {
            if let Some(st) = s.stat.as_mut() {
                f(st);
            }
        }
        vec![msg]
    }));
}

fn planned(log: &EventLog, path: &str) -> bool {
    let want = format!("plan:{path}");
    log.lock().unwrap().contains(&want)
}

/// The `-i` codes the session reported on `bus`, by path.
fn itemized(bus: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<(String, String)> {
    let mut v = Vec::new();
    while let Ok(e) = bus.try_recv() {
        if let Event::Itemized(p, code) = e {
            v.push((String::from_utf8_lossy(p.as_bytes()).into_owned(), code));
        }
    }
    v
}

/// A side acting as Windows receives entries with mode 0600 and owner
/// 1234 under `-a` (which asks for both): no mode, owner or group is
/// asked of the files it places, and nothing fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_windows_receiver_ignores_modes_and_owners() {
    let h = Harness::new().await;
    std::fs::write(h.export.path().join("f"), b"content").unwrap();
    let log = EventLog::default();
    let mut local = sides(&h, Platform::Unix, Platform::Windows, &log);
    let asks = Arc::new(AtomicU64::new(0));
    local.hooks.mode_or_owner_asks = Some(asks.clone());
    tamper_entry(&h, b"f", |e| {
        (e.mode, e.uid, e.gid) = (0o100600, 1234, 1234);
    });
    tamper_stats(&h, |s| {
        (s.mode, s.uid, s.gid) = (0o100600, 1234, 1234);
    });
    let out = within60(h.run_side(&opts("-a"), Flow::Pull, local))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(std::fs::read(h.local.path().join("f")).unwrap(), b"content");
    assert_eq!(asks.load(SeqCst), 0, "a mode or an owner was asked for");
}

/// A Unix receiver (as root it would apply owners) with `-o -g`, from a
/// sender acting as Windows: owner and group are off for the planner, so
/// a listing whose owner differs from the destination's is no change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_unix_root_receiver_does_not_apply_a_windows_senders_owner() {
    let h = Harness::new().await;
    std::fs::write(h.export.path().join("f"), b"content").unwrap();
    let log = EventLog::default();
    let o = opts("-rtog");
    let first = within60(h.run_side(
        &o,
        Flow::Pull,
        sides(&h, Platform::Windows, Platform::Unix, &log),
    ))
    .await
    .expect("first session");
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    // The owner a sender could not have sent, and the destination lacks.
    tamper_entry(&h, b"f", |e| (e.uid, e.gid) = (1234, 1234));
    let local = sides(&h, Platform::Windows, Platform::Unix, &log);
    let mut bus = local.bus.subscribe();
    let second = within60(h.run_side(&o, Flow::Pull, local))
        .await
        .expect("second session");
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    let codes = itemized(&mut bus);
    assert!(
        !codes.iter().any(|(p, _)| p == "f"),
        "owner or group compared: {codes:?}"
    );
}

/// Source mtime (1_700_000_000, 123_456_789), destination the same at
/// 100 ns: with a Windows side the session's grain is 100 ns, so the file
/// is up to date and nothing is requested. The receiver acts as Unix, so
/// only the comparison's grain is at work (a Windows receiver also cuts
/// the source's time as it takes it in).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mtime_is_compared_at_the_session_grain() {
    let h = Harness::new().await;
    std::fs::write(h.export.path().join("f"), b"same").unwrap();
    let dst = h.local.path().join("f");
    std::fs::write(&dst, b"same").unwrap();
    let at = std::time::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    common::set_modified(&dst, at).unwrap();
    tamper_entry(&h, b"f", |e| {
        (e.mtime_sec, e.mtime_nsec) = (1_700_000_000, 123_456_789);
    });
    let log = EventLog::default();
    let local = sides(&h, Platform::Windows, Platform::Unix, &log);
    let out = within60(h.run_side(&opts("-rt"), Flow::Pull, local))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert!(!planned(&log, "f"), "requested: {:?}", log.lock().unwrap());
    assert_eq!(out.files_transferred, 0);
}

/// A source mtime before 1601, which NTFS cannot hold: a Windows receiver
/// places the file at the earliest time NTFS holds, records what is on
/// disk, and the next run finds nothing to do. Only a real NTFS volume
/// shows it; elsewhere the file system's own range decides what it keeps.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_mtime_before_1601_is_clamped_and_not_sent_again() {
    use irsync_engine::session::family::NTFS_MIN;
    if Platform::CURRENT != Platform::Windows {
        eprintln!("skipping: only a real NTFS volume holds what is clamped here");
        return;
    }
    let h = Harness::new().await;
    std::fs::write(h.export.path().join("f"), b"old").unwrap();
    tamper_entry(&h, b"f", |e| {
        (e.mtime_sec, e.mtime_nsec) = (-20_000_000_000, 0)
    });
    tamper_stats(&h, |s| (s.mtime_sec, s.mtime_nsec) = (-20_000_000_000, 0));
    let o = opts("-rt");
    let log = EventLog::default();
    let first = within60(h.run_side(
        &o,
        Flow::Pull,
        sides(&h, Platform::Unix, Platform::Windows, &log),
    ))
    .await
    .expect("first session");
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(first.files_transferred, 1);
    let dst = h.local.path().join("f");
    assert_eq!(
        irsync_engine::platform::lstat(&dst).unwrap().mtime,
        NTFS_MIN
    );

    let log = EventLog::default();
    let local = sides(&h, Platform::Unix, Platform::Windows, &log);
    let mut bus = local.bus.subscribe();
    let second = within60(h.run_side(&o, Flow::Pull, local))
        .await
        .expect("second session");
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    assert_eq!(second.files_transferred, 0);
    assert!(!planned(&log, "f"), "requested again");
    let codes = itemized(&mut bus);
    assert!(!codes.iter().any(|(p, _)| p == "f"), "{codes:?}");
}

/// Two FIFOs and a device node in the listing (crafted: the sender's tree
/// has a file only), to a side acting as Windows: none is planned, one
/// warning gives the count, and the session ends well.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn special_files_are_skipped_with_one_warning() {
    let h = Harness::new().await;
    std::fs::write(h.export.path().join("z"), b"z").unwrap();
    h.daemon.hooks.lock().unwrap().inject_listing = Some(Arc::new(|e: &FileEntry| {
        if !e.path.is_empty() {
            return Vec::new();
        }
        let special = |path: &[u8], kind: Kind, bits: u32| FileEntry {
            path: path.to_vec(),
            kind: kind as i32,
            mode: bits | 0o644,
            rdev: 0x0103,
            ..FileEntry::default()
        };
        vec![
            special(b"dev", Kind::CharDev, 0o020000),
            special(b"f1", Kind::Fifo, 0o010000),
            special(b"f2", Kind::Fifo, 0o010000),
        ]
    }));
    let log = EventLog::default();
    let local = sides(&h, Platform::Unix, Platform::Windows, &log);
    let out = within60(h.run_side(&opts("-a"), Flow::Pull, local))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.exit_code(), 0);
    assert_eq!(
        out.warnings,
        ["skipped 3 special files: this system has none"]
    );
    let names: Vec<_> = std::fs::read_dir(h.local.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["z"]);
}

/// A link `a` to `d/e`, a directory that the listing has only after the
/// link, from a Unix side to a side acting as Windows: the target arrives
/// as Windows writes it (`d\e`), and the link, made before its target was
/// there, is looked at once more at the end. Where the local side really
/// is Windows, it is a directory link then; elsewhere a link has no kind
/// to look at, and only the second look itself is seen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn symlinks_are_translated_and_looked_at_again() {
    if !common::symlinks_available() {
        return;
    }
    let h = Harness::new().await;
    std::fs::create_dir_all(h.export.path().join("d").join("e")).unwrap();
    irsync_engine::platform::testutil::symlink(Path::new("d/e"), &h.export.path().join("a"))
        .unwrap();
    // As a Unix sender lists it (a link made on Windows holds `d\e`).
    tamper_entry(&h, b"a", |e| e.link_target = b"d/e".to_vec());
    let log = EventLog::default();
    let local = sides(&h, Platform::Unix, Platform::Windows, &log);
    let out = within60(h.run_side(&opts("-a"), Flow::Pull, local))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    // The target as stored and listed (on Windows the name the system
    // follows is backslashed in any case; this is the one irsync reads).
    let dir = irsync_engine::platform::Dir::open_root(h.local.path()).unwrap();
    assert_eq!(dir.read_link(b"a").unwrap(), b"d\\e");
    assert!(
        log.lock().unwrap().iter().any(|e| e == "second-look:a"),
        "{:?}",
        log.lock().unwrap()
    );
    #[cfg(windows)]
    {
        let link = h.local.path().join("a");
        assert_eq!(
            common::symlink_is_dir(&link),
            Some(true),
            "a file link to a directory"
        );
        // Windows lists a directory through a directory link only.
        std::fs::read_dir(&link).unwrap();
    }
    // The next run finds the link as it is meant to be.
    let log = EventLog::default();
    let local = sides(&h, Platform::Unix, Platform::Windows, &log);
    let mut bus = local.bus.subscribe();
    let again = within60(h.run_side(&opts("-a"), Flow::Pull, local))
        .await
        .expect("second session");
    assert!(again.errors.is_empty(), "{:?}", again.errors);
    let codes = itemized(&mut bus);
    assert!(!codes.iter().any(|(p, _)| p == "a"), "{codes:?}");
}

/// Two FIFOs in what a client pushes (crafted: Windows has none to list)
/// to a daemon acting as Windows: the daemon skips them, and its one
/// warning reaches the client's outcome, which the CLI prints.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_to_a_windows_daemon_reports_the_special_files_it_skipped() {
    let h = Harness::new().await;
    std::fs::write(h.local.path().join("z"), b"z").unwrap();
    let log = EventLog::default();
    let mut local = sides(&h, Platform::Windows, Platform::Unix, &log);
    local.hooks.inject_listing = Some(Arc::new(|e: &FileEntry| {
        if !e.path.is_empty() {
            return Vec::new();
        }
        let fifo = |path: &[u8]| FileEntry {
            path: path.to_vec(),
            kind: Kind::Fifo as i32,
            mode: 0o010644,
            ..FileEntry::default()
        };
        vec![fifo(b"f1"), fifo(b"f2")]
    }));
    let out = within60(h.run_side(&opts("-a"), Flow::Push, local))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.exit_code(), 0);
    assert_eq!(
        out.warnings,
        ["skipped 2 special files: this system has none"]
    );
}

/// A daemon acting as Windows whose walk left a link of a kind irsync does
/// not copy out (its count driven through the listing's end here; a real
/// junction is in `tests/windows.rs`): the pulling client's outcome holds
/// the one warning, in the singular.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pull_from_a_windows_daemon_reports_the_links_it_left_out() {
    let h = Harness::new().await;
    std::fs::write(h.export.path().join("f"), b"f").unwrap();
    h.daemon.hooks.lock().unwrap().tamper_listing = Some(Arc::new(|frame| {
        let mut frame = frame;
        if let Frame::End(e) = &mut frame {
            e.foreign_links = 1;
        }
        vec![frame]
    }));
    let log = EventLog::default();
    let local = sides(&h, Platform::Windows, Platform::Unix, &log);
    // No `-p`: the client acts as Unix on whatever disk this is.
    let out = within60(h.run_side(&opts("-rt"), Flow::Pull, local))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.warnings,
        ["skipped 1 link of a kind irsync does not copy"]
    );
}

/// A link to a directory that is a file link at the destination (made
/// before its target was a directory, by a run that ended there) is up to
/// date in every other way: the next run looks at its kind and makes it a
/// directory link. Where the local side really is Windows the kind shows;
/// elsewhere links have none, and only the look itself is seen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_link_to_a_directory_is_made_a_directory_link_on_the_next_run() {
    if !common::symlinks_available() {
        return;
    }
    let h = Harness::new().await;
    std::fs::create_dir(h.export.path().join("d")).unwrap();
    irsync_engine::platform::testutil::symlink(Path::new("d"), &h.export.path().join("a")).unwrap();
    // No times: a link remade by hand differs in nothing else. On a Unix
    // host acting as Windows, `Dir::link_kind` always says File (Unix links
    // have no kind), so this directory link is made again on every run
    // there; harmless, as `link_kinds()` is true for real only on Windows.
    let o = opts("-rl");
    let log = EventLog::default();
    let first = within60(h.run_side(
        &o,
        Flow::Pull,
        sides(&h, Platform::Unix, Platform::Windows, &log),
    ))
    .await
    .expect("first session");
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    let link = h.local.path().join("a");
    #[cfg(windows)]
    {
        assert_eq!(common::symlink_is_dir(&link), Some(true));
        common::remove_link(&link).unwrap();
        common::file_symlink(Path::new("d"), &link).unwrap();
        assert_eq!(common::symlink_is_dir(&link), Some(false));
    }
    let log = EventLog::default();
    let second = within60(h.run_side(
        &o,
        Flow::Pull,
        sides(&h, Platform::Unix, Platform::Windows, &log),
    ))
    .await
    .expect("second session");
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    assert!(
        log.lock().unwrap().iter().any(|e| e == "kind-check:a"),
        "{:?}",
        log.lock().unwrap()
    );
    #[cfg(windows)]
    assert_eq!(
        common::symlink_is_dir(&link),
        Some(true),
        "still a file link"
    );
    assert!(std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
}
