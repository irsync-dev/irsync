use irsync_engine::fs::paths::RelPath;
use irsync_engine::index::{Index, IndexError, Partial, SessionRow, Updated};
use irsync_proto::chunk::{digest_bytes, CHUNK_PARAMS};
use irsync_proto::index::v1::{Range, RangeSet};
use irsync_proto::v1::{FileEntry, Hash};
use std::time::Duration;

fn rp(s: &str) -> RelPath {
    RelPath::new(s.as_bytes()).unwrap()
}

fn entry(path: &str, hash: Option<[u8; 32]>) -> FileEntry {
    FileEntry {
        path: path.as_bytes().to_vec(),
        size: 42,
        mtime_sec: 1_700_000_000,
        mtime_nsec: 123,
        mode: 0o644,
        uid: 1000,
        gid: 100,
        link_target: b"tgt".to_vec(),
        rdev: 7,
        dev: 8,
        inode: 9,
        nlink: 2,
        sparse: true,
        whole_hash: hash.map(|h| Hash { bytes: h.to_vec() }),
        ..Default::default()
    }
}

#[test]
fn open_creates_file_and_reopens() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    {
        let mut ix = Index::open(d.path(), &root).unwrap();
        ix.put_entry(&rp("a"), &entry("a", None), (1, 2), None)
            .unwrap();
    }
    let files: Vec<_> = std::fs::read_dir(d.path().join("index")).unwrap().collect();
    // One file per schema version: `<root hash>.v2.sqlite`.
    assert!(files.iter().any(|f| {
        let p = f.as_ref().unwrap().path();
        p.to_str().unwrap().ends_with(".v2.sqlite") && Index::is_current_file(&p)
    }));
    let ix = Index::open(d.path(), &root).unwrap();
    let pragma = |n: &str| -> String {
        let f = std::fs::read_dir(d.path().join("index"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().unwrap() == "sqlite")
            .unwrap();
        let c = rusqlite::Connection::open(f).unwrap();
        c.query_row(&format!("PRAGMA {n}"), [], |r| {
            r.get::<_, rusqlite::types::Value>(0)
        })
        .map(|v| match v {
            rusqlite::types::Value::Integer(i) => i.to_string(),
            rusqlite::types::Value::Text(t) => t,
            _ => String::new(),
        })
        .unwrap()
    };
    assert_eq!(pragma("user_version"), "2");
    assert_eq!(pragma("journal_mode"), "wal");
    let got = ix.get_entry(&rp("a")).unwrap().unwrap();
    assert_eq!(got.ctime, (1, 2));
    assert!(got.digest.is_none());
    assert!(ix.get_entry(&rp("b")).unwrap().is_none());
}

#[test]
fn entry_roundtrip_with_digest() {
    let d = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..3_000_000u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let dg = digest_bytes(&data);
    assert!(dg.chunks.len() > 1);
    let mut e = entry("dir/f", Some(dg.hash));
    e.size = dg.size;
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    ix.put_entry(&rp("dir/f"), &e, (5, 6), Some(&dg)).unwrap();
    // replacing with the same path must not duplicate chunks
    ix.put_entry(&rp("dir/f"), &e, (5, 6), Some(&dg)).unwrap();
    let got = ix.get_entry(&rp("dir/f")).unwrap().unwrap();
    assert_eq!(got.entry, e);
    assert_eq!(got.ctime, (5, 6));
    assert_eq!(got.digest.unwrap(), dg);
    let c = &dg.chunks[1];
    assert_eq!(
        ix.find_chunk(&c.hash).unwrap(),
        Some((rp("dir/f"), c.offset))
    );
    assert_eq!(ix.find_chunk(&[9; 32]).unwrap(), None);
}

#[test]
fn hash_only_entry_has_no_digest() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let h = [5u8; 32];
    ix.put_entry(&rp("h"), &entry("h", Some(h)), (0, 0), None)
        .unwrap();
    assert!(ix.get_entry(&rp("h")).unwrap().unwrap().digest.is_none());
    assert_eq!(ix.find_paths_by_whole_hash(&h).unwrap(), vec![rp("h")]);
    // an explicit empty digest is distinguishable
    let dg = digest_bytes(b"");
    ix.put_entry(&rp("e"), &entry("e", Some(dg.hash)), (0, 0), Some(&dg))
        .unwrap();
    let got = ix.get_entry(&rp("e")).unwrap().unwrap().digest.unwrap();
    assert!(got.chunks.is_empty());
    // mismatched hash and bad length are rejected
    assert!(ix
        .put_entry(&rp("m"), &entry("m", Some([1; 32])), (0, 0), Some(&dg))
        .is_err());
    let mut bad = entry("b", None);
    bad.whole_hash = Some(Hash { bytes: vec![1; 5] });
    assert!(ix.put_entry(&rp("b"), &bad, (0, 0), None).is_err());
}

#[test]
fn find_by_whole_hash_returns_all_paths() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let h = [3u8; 32];
    for p in ["x", "y/z"] {
        ix.put_entry(&rp(p), &entry(p, Some(h)), (0, 0), None)
            .unwrap();
    }
    ix.put_entry(&rp("w"), &entry("w", Some([4; 32])), (0, 0), None)
        .unwrap();
    let mut got = ix.find_paths_by_whole_hash(&h).unwrap();
    got.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    assert_eq!(got, vec![rp("x"), rp("y/z")]);
}

#[test]
fn partial_roundtrip() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let d = tempfile::tempdir().unwrap();
    let p = Partial {
        expected_hash: [1; 32],
        size: 100,
        ranges: RangeSet {
            ranges: vec![
                Range {
                    offset: 0,
                    length: 10,
                },
                Range {
                    offset: 20,
                    length: 5,
                },
            ],
        },
        held: Vec::new(),
        updated_at: now - 10 * 86400,
    };
    {
        let mut ix = Index::open(d.path(), d.path()).unwrap();
        ix.put_partial(&rp("p"), &p).unwrap();
        let fresh = Partial {
            updated_at: now,
            ..p.clone()
        };
        ix.put_partial(&rp("q"), &fresh).unwrap();
    }
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let got = ix.partial(&rp("p")).unwrap().unwrap();
    assert_eq!(got.expected_hash, [1; 32]);
    assert_eq!(got.size, 100);
    assert_eq!(got.ranges, p.ranges);
    assert_eq!(got.updated_at, now - 10 * 86400);
    assert_eq!(
        ix.partials_older_than(Duration::from_secs(7 * 86400))
            .unwrap(),
        vec![rp("p")]
    );
    ix.remove_partial(&rp("p")).unwrap();
    assert!(ix.partial(&rp("p")).unwrap().is_none());
}

#[test]
fn session_lookup_by_key_and_id() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let mut s = SessionRow {
        id: [7; 16],
        key: b"k".to_vec(),
        plan: vec![1],
        progress: vec![2],
        created_at: 10,
        updated_at: 20,
        owner: vec![],
        entries: vec![],
    };
    assert_eq!(ix.save_session(&s).unwrap(), None);
    s.progress = vec![3];
    assert_eq!(ix.save_session(&s).unwrap(), None);
    let other = SessionRow {
        id: [8; 16],
        updated_at: 30,
        ..s.clone()
    };
    assert_eq!(ix.save_session(&other).unwrap(), Some([7; 16]));
    assert!(ix.load_session_by_id(&[7; 16]).unwrap().is_none());
    assert_eq!(ix.save_session(&s).unwrap(), Some([8; 16]));
    let recent = SessionRow {
        id: [9; 16],
        key: b"r".to_vec(),
        updated_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
        ..s.clone()
    };
    ix.save_session(&recent).unwrap();
    assert_eq!(ix.load_session_by_id(&[7; 16]).unwrap().unwrap(), s);
    assert_eq!(
        ix.load_session_by_key(b"k").unwrap().unwrap().progress,
        vec![3]
    );
    assert!(ix.load_session_by_key(b"nope").unwrap().is_none());
    assert!(ix.load_session_by_id(&[0; 16]).unwrap().is_none());
    // updated_at=20 is ancient, so it is older than any duration
    assert_eq!(
        ix.delete_sessions_older_than(Duration::from_secs(60))
            .unwrap(),
        vec![[7; 16]]
    );
    assert!(ix.load_session_by_id(&[7; 16]).unwrap().is_none());
    assert!(ix.load_session_by_id(&[9; 16]).unwrap().is_some());
}

#[test]
fn chunk_params_mismatch_refuses_open() {
    let d = tempfile::tempdir().unwrap();
    drop(Index::open(d.path(), d.path()).unwrap());
    let f = std::fs::read_dir(d.path().join("index"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().unwrap() == "sqlite")
        .unwrap();
    let c = rusqlite::Connection::open(&f).unwrap();
    c.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'chunk_avg'",
        [CHUNK_PARAMS.avg as i64 + 1],
    )
    .unwrap();
    drop(c);
    assert!(matches!(
        Index::open(d.path(), d.path()),
        Err(IndexError::ChunkParamsChanged)
    ));
}

#[test]
fn schema_version_mismatch_refuses_open() {
    let d = tempfile::tempdir().unwrap();
    drop(Index::open(d.path(), d.path()).unwrap());
    let f = std::fs::read_dir(d.path().join("index"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().unwrap() == "sqlite")
        .unwrap();
    let c = rusqlite::Connection::open(&f).unwrap();
    c.execute(
        "UPDATE meta SET value = value + 1 WHERE key = 'schema_version'",
        [],
    )
    .unwrap();
    drop(c);
    assert!(matches!(
        Index::open(d.path(), d.path()),
        Err(IndexError::SchemaVersionChanged)
    ));
}

/// `save_session` reads, then writes. Another process committing a write
/// in between must make it wait for the lock, not fail with a stale
/// snapshot (`SQLITE_BUSY`): its transaction takes the write lock up front.
#[test]
fn save_session_waits_out_another_writer() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let f = std::fs::read_dir(d.path().join("index"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().unwrap() == "sqlite")
        .unwrap();
    let (locked_tx, locked) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        let c = rusqlite::Connection::open(&f).unwrap();
        c.execute_batch(
            "BEGIN IMMEDIATE; INSERT OR REPLACE INTO meta (key, value) VALUES ('x', 1);",
        )
        .unwrap();
        locked_tx.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        c.execute_batch("COMMIT").unwrap();
    });
    locked.recv().unwrap();
    let s = SessionRow {
        id: [7; 16],
        key: b"k".to_vec(),
        plan: vec![1],
        progress: vec![2],
        created_at: 10,
        updated_at: 20,
        owner: vec![],
        entries: vec![],
    };
    assert_eq!(ix.save_session(&s).unwrap(), None);
    other.join().unwrap();
    assert!(ix.load_session_by_id(&[7; 16]).unwrap().is_some());
}

/// The index files under `state`.
fn index_files(state: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(state.join("index"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "sqlite"))
        .collect();
    v.sort();
    v
}

/// A root is keyed by its canonical path: through a symlink, and before it
/// exists (a dry run's destination, a removed root under `irsync gc`), it
/// opens the index it has once created.
#[test]
fn a_root_opens_one_index_however_it_is_named() {
    let (state, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let real = d.path().join("real");
    let root = real.join("a/b");
    drop(Index::open(state.path(), &root).unwrap());
    std::fs::create_dir_all(&root).unwrap();
    irsync_engine::platform::testutil::symlink(&real, &d.path().join("link")).unwrap();
    drop(Index::open(state.path(), &root).unwrap());
    drop(Index::open(state.path(), &d.path().join("link/a/b")).unwrap());
    drop(Index::open(state.path(), &d.path().join("link/a/./b")).unwrap());
    assert_eq!(index_files(state.path()).len(), 1);
    let file = &index_files(state.path())[0];
    assert_eq!(
        Index::root_of_file(file).unwrap().unwrap(),
        std::fs::canonicalize(&root).unwrap()
    );
}

/// A root that cannot be resolved (here: below a regular file, or a
/// missing one with `..` in it) is an error, not an index keyed by
/// whatever the path happened to say.
#[test]
fn an_unresolvable_root_refuses_to_open() {
    let (state, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let file = d.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(matches!(
        Index::open(state.path(), &file.join("sub")),
        Err(IndexError::Io(_))
    ));
    assert!(matches!(
        Index::open(state.path(), &d.path().join("missing/../x")),
        Err(IndexError::Io(_))
    ));
}

#[test]
fn metered_handle_times_only_contended_locks() {
    use irsync_engine::side::Side;
    use irsync_engine::telemetry::meter::{Activity, Meter};
    use irsync_engine::telemetry::Role;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let plain = Index::open(d.path(), &root).unwrap().into_handle();
    let meter = Meter::new(Side::Daemon, Role::Receiver, None, true);
    let ix = plain.metered(meter.clone());
    drop(ix.lock().unwrap());
    assert_eq!(meter.usage().busy(Activity::IndexWait), Duration::ZERO);
    assert_eq!(meter.usage().active(Activity::IndexWait), Duration::ZERO);
    let held = plain.lock().unwrap();
    std::thread::scope(|s| {
        let waiter = s.spawn(|| drop(ix.lock().unwrap()));
        // Let go only once the waiter has started its wait, however late
        // its thread was scheduled: the wait clock runs from then.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while meter.usage().active(Activity::IndexWait).is_zero() {
            assert!(
                std::time::Instant::now() < deadline,
                "the waiter never waited"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_millis(30));
        drop(held);
        waiter.join().unwrap();
    });
    // The wait clock started before the 30 ms and stopped after the lock
    // was free. The waiter's own stopwatch starts a moment after that
    // clock, so it only has to show that the wait was counted.
    let u = meter.usage();
    let active = u.active(Activity::IndexWait);
    assert!(active >= Duration::from_millis(30), "{active:?}");
    let waited = u.busy(Activity::IndexWait);
    assert!(
        !waited.is_zero() && waited <= active,
        "{waited:?} of {active:?}"
    );
}

#[test]
fn remove_entry_forgets_the_entry_and_its_chunks() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let mut ix = Index::open(d.path(), &root).unwrap();
    let digest = digest_bytes(&[7u8; 4096]);
    let mut e = entry("a", Some(digest.hash));
    e.size = digest.size;
    ix.put_entry(&rp("a"), &e, (1, 2), Some(&digest)).unwrap();
    ix.put_entry(&rp("b"), &e, (1, 2), Some(&digest)).unwrap();
    let h = digest.chunks[0].hash;
    assert_eq!(ix.find_chunk(&h).unwrap().unwrap().0, rp("a"));
    ix.remove_entry(&rp("a")).unwrap();
    assert!(ix.get_entry(&rp("a")).unwrap().is_none());
    assert_eq!(ix.find_chunk(&h).unwrap().unwrap().0, rp("b"));
    ix.remove_entry(&rp("b")).unwrap();
    assert!(ix.find_chunk(&h).unwrap().is_none());
    // Nothing there: still fine.
    ix.remove_entry(&rp("b")).unwrap();
}

fn handle_with(
    paths: &[&str],
) -> (
    tempfile::TempDir,
    irsync_engine::index::IndexHandle,
    [u8; 32],
) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let h = Index::open(d.path(), &root).unwrap().into_handle();
    let digest = digest_bytes(&[3u8; 4096]);
    let mut e = entry("x", Some(digest.hash));
    e.size = digest.size;
    for p in paths {
        h.lock()
            .unwrap()
            .put_entry(&rp(p), &e, (1, 2), Some(&digest))
            .unwrap();
    }
    (d, h, digest.chunks[0].hash)
}

#[test]
fn reads_neither_wait_for_nor_take_the_index_lock() {
    let (_d, h, chunk) = handle_with(&["a"]);
    let held = h.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = h.clone();
    let thread = std::thread::spawn(move || {
        let _ = tx.send(reader.read(|r| r.find_chunk(&chunk)).unwrap());
    });
    let found = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("a read waited for the index lock");
    assert_eq!(found.unwrap().0, rp("a"));
    drop(held);
    // The thread lets go of the index only after it has sent the answer, and
    // Windows does not remove the folder of an open index (#1343).
    thread.join().unwrap();
}

#[test]
fn reads_see_committed_writes() {
    let (_d, h, chunk) = handle_with(&[]);
    assert!(h.read(|r| r.find_chunk(&chunk)).unwrap().is_none());
    let digest = digest_bytes(&[3u8; 4096]);
    let mut e = entry("b", Some(digest.hash));
    e.size = digest.size;
    h.lock()
        .unwrap()
        .put_entry(&rp("b"), &e, (1, 2), Some(&digest))
        .unwrap();
    assert_eq!(
        h.read(|r| r.find_chunk(&chunk)).unwrap().unwrap().0,
        rp("b")
    );
    let paths = h
        .read(|r| r.find_paths_by_whole_hash(&digest.hash))
        .unwrap();
    assert_eq!(paths, vec![rp("b")]);
}

#[test]
fn queued_entries_from_many_threads_land_by_flush() {
    let (_d, h, _) = handle_with(&[]);
    let digest = digest_bytes(&[5u8; 4096]);
    std::thread::scope(|s| {
        for i in 0..16 {
            let (h, digest) = (h.clone(), digest.clone());
            s.spawn(move || {
                let path = format!("f{i:02}");
                let mut e = entry(&path, Some(digest.hash));
                e.size = digest.size;
                h.queue_entry(irsync_engine::index::NewEntry {
                    path: rp(&path),
                    entry: e,
                    ctime: (1, 2),
                    digest: Some(digest),
                });
                h.flush();
                // Written by the time the flush returns.
                assert!(h.read(|r| r.get_entry(&rp(&path))).unwrap().is_some());
            });
        }
    });
    let paths = h
        .read(|r| r.find_paths_by_whole_hash(&digest.hash))
        .unwrap();
    assert_eq!(paths.len(), 16);
}

#[test]
fn queueing_never_waits_for_the_index_lock() {
    let (_d, h, _) = handle_with(&[]);
    let digest = digest_bytes(&[6u8; 4096]);
    let mut e = entry("q", Some(digest.hash));
    e.size = digest.size;
    let held = h.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let queuer = h.clone();
    let thread = std::thread::spawn(move || {
        queuer.queue_entry(irsync_engine::index::NewEntry {
            path: rp("q"),
            entry: e,
            ctime: (1, 2),
            digest: Some(digest),
        });
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("queueing waited for the index lock");
    drop(held);
    // As above: it still holds the index when it has sent its answer.
    thread.join().unwrap();
    h.flush();
    assert!(h.read(|r| r.get_entry(&rp("q"))).unwrap().is_some());
}

#[test]
fn a_bad_entry_does_not_cost_its_batch() {
    let (_d, h, _) = handle_with(&[]);
    let digest = digest_bytes(&[8u8; 4096]);
    let held = h.lock().unwrap();
    // Queued while the writer waits for the lock: one batch.
    for (p, whole) in [("a", digest.hash), ("bad", [0u8; 32]), ("c", digest.hash)] {
        let mut e = entry(p, Some(whole));
        e.size = digest.size;
        h.queue_entry(irsync_engine::index::NewEntry {
            path: rp(p),
            entry: e,
            ctime: (1, 2),
            digest: Some(digest.clone()),
        });
    }
    drop(held);
    h.flush();
    let has = |p| h.read(|r| r.get_entry(&rp(p))).unwrap().is_some();
    assert!(has("a") && has("c"));
    assert!(!has("bad"));
}

#[test]
fn find_chunks_lists_each_file_once_by_entry_id() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let mut ix = Index::open(d.path(), &root).unwrap();
    // The same chunk twice in each file.
    let digest = digest_bytes(&[4u8; 3 * 1024 * 1024]);
    assert!(digest.chunks.len() >= 2 && digest.chunks[0].hash == digest.chunks[1].hash);
    let mut e = entry("x", Some(digest.hash));
    e.size = digest.size;
    for p in ["c", "a", "b"] {
        ix.put_entry(&rp(p), &e, (1, 2), Some(&digest)).unwrap();
    }
    let h = digest.chunks[0].hash;
    let r = ix.reader();
    let page = |after: Option<i64>, limit| r.find_chunks(&h, after, limit).unwrap();
    // Each file once, at the chunk's first offset, in entry id order.
    let all = page(None, 9);
    let mut paths: Vec<_> = all.iter().map(|h| h.path.clone()).collect();
    paths.sort();
    assert_eq!(paths, vec![rp("a"), rp("b"), rp("c")]);
    assert!(all.windows(2).all(|w| w[0].entry_id < w[1].entry_id));
    assert!(all
        .iter()
        .all(|h| (h.offset, h.inode, h.size) == (0, e.inode, e.size)));
    // Pages pick up after the last holder's id.
    let first = page(None, 2);
    assert_eq!(first, all[..2]);
    assert_eq!(page(Some(first[1].entry_id), 2), all[2..]);
    assert_eq!(ix.find_chunk(&h).unwrap(), Some((all[0].path.clone(), 0)));
}

#[test]
fn lookups_are_never_re_prepared() {
    // A statement whose plan depends on a bound value is re-prepared by
    // SQLite on every new binding; that once cost a push more than the
    // lookups themselves. Every statement the per-file paths run, with
    // varied bindings, must stay prepared.
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let mut ix = Index::open(d.path(), &root).unwrap();
    let digest = digest_bytes(&[4u8; 3 * 1024 * 1024]);
    let mut e = entry("x", Some(digest.hash));
    e.size = digest.size;
    let paths: Vec<_> = (0..40).map(|i| rp(&format!("d/f{i:02}"))).collect();
    for p in &paths {
        ix.put_entry(p, &e, (1, 2), Some(&digest)).unwrap();
    }
    let h = digest.chunks[0].hash;
    let partial = Partial {
        expected_hash: digest.hash,
        size: digest.size,
        ranges: RangeSet {
            ranges: vec![Range {
                offset: 0,
                length: 1,
            }],
        },
        held: Vec::new(),
        updated_at: 0,
    };
    for (i, p) in paths.iter().enumerate() {
        let r = ix.reader();
        for limit in [1, 16] {
            r.find_chunks(&h, None, limit).unwrap();
            r.find_chunks(&h, Some(i as i64), limit).unwrap();
        }
        r.find_chunk(&digest.chunks[i % digest.chunks.len()].hash)
            .unwrap();
        r.get_entry(p).unwrap();
        r.partial(p).unwrap();
        ix.put_partial(p, &partial).unwrap();
        ix.put_entry(p, &e, (1, i as u32), Some(&digest)).unwrap();
        ix.remove_partial(p).unwrap();
        ix.remove_entry_if(p, e.inode + 1, e.size).unwrap();
    }
    assert_eq!(ix.reader().reprepared(), Vec::<(String, i32)>::new());
}

#[test]
fn remove_entry_if_keeps_an_entry_recorded_since() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let mut ix = Index::open(d.path(), &root).unwrap();
    let digest = digest_bytes(&[7u8; 4096]);
    let mut e = entry("a", Some(digest.hash));
    e.size = digest.size;
    ix.put_entry(&rp("a"), &e, (1, 2), Some(&digest)).unwrap();
    // Judged stale as inode 8: the entry says 9, so it stays.
    ix.remove_entry_if(&rp("a"), 8, digest.size).unwrap();
    ix.remove_entry_if(&rp("a"), 9, digest.size + 1).unwrap();
    assert!(ix.get_entry(&rp("a")).unwrap().is_some());
    assert!(ix.find_chunk(&digest.chunks[0].hash).unwrap().is_some());
    ix.remove_entry_if(&rp("a"), 9, digest.size).unwrap();
    assert!(ix.get_entry(&rp("a")).unwrap().is_none());
    assert!(ix.find_chunk(&digest.chunks[0].hash).unwrap().is_none());
}

#[test]
fn queued_removals_and_entries_land_in_order() {
    let (_d, h, chunk) = handle_with(&["a", "b"]);
    let digest = digest_bytes(&[3u8; 4096]);
    let mut e = entry("a", Some(digest.hash));
    e.size = digest.size;
    e.inode = 10;
    h.queue_removal(rp("a"), 9, digest.size);
    h.queue_removal(rp("b"), 9, digest.size);
    // A new file at `b`, recorded after it was judged stale: it stays.
    h.queue_entry(irsync_engine::index::NewEntry {
        path: rp("b"),
        entry: e,
        ctime: (1, 2),
        digest: Some(digest.clone()),
    });
    h.flush();
    let found = h.read(|r| r.find_chunks(&chunk, None, 9)).unwrap();
    let found: Vec<_> = found.into_iter().map(|h| (h.path, h.inode)).collect();
    assert_eq!(found, vec![(rp("b"), 10)]);
}

/// The index file of `root` in `state` (this version's), and the name a
/// version 1 build gave it.
fn v2_and_v1_names(state: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let v2 = std::fs::read_dir(state.join("index"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_str().unwrap().ends_with(".v2.sqlite"))
        .expect("a version 2 index file");
    let v1 = std::path::PathBuf::from(v2.to_str().unwrap().replace(".v2.sqlite", ".sqlite"));
    (v2, v1)
}

fn sidecars(file: &std::path::Path) -> Vec<std::path::PathBuf> {
    ["", "-wal", "-shm"]
        .iter()
        .map(|s| std::path::PathBuf::from(format!("{}{s}", file.display())))
        .filter(|p| p.exists())
        .collect()
}

#[test]
fn a_new_index_takes_the_partials_and_sessions_of_the_version_1_file() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let digest = digest_bytes(&[5u8; 4096]);
    let partial = Partial {
        expected_hash: digest.hash,
        size: 4096,
        ranges: RangeSet {
            ranges: vec![Range {
                offset: 0,
                length: 1024,
            }],
        },
        held: Vec::new(),
        updated_at: 30,
    };
    let session = SessionRow {
        id: [7; 16],
        key: b"k".to_vec(),
        plan: vec![1],
        progress: vec![2],
        created_at: 10,
        updated_at: 20,
        owner: vec![],
        entries: vec![],
    };
    // An index with an entry, a partial and a session, then renamed to the
    // version 1 name: the copy reads only `partials` and `sessions`, whose
    // columns version 2 kept.
    {
        let mut ix = Index::open(d.path(), &root).unwrap();
        ix.put_entry(&rp("a"), &entry("a", None), (1, 2), None)
            .unwrap();
        ix.put_partial(&rp("p"), &partial).unwrap();
        ix.save_session(&session).unwrap();
    }
    let (v2, v1) = v2_and_v1_names(d.path());
    assert_eq!(sidecars(&v2), vec![v2.clone()], "closed: no WAL left");
    std::fs::rename(&v2, &v1).unwrap();

    let mut ix = Index::open(d.path(), &root).unwrap();
    assert!(v2.exists());
    assert_eq!(ix.partial(&rp("p")).unwrap(), Some(partial));
    assert_eq!(ix.load_session_by_id(&[7; 16]).unwrap(), Some(session));
    // Entries are not taken: their files are hashed again.
    assert!(ix.get_entry(&rp("a")).unwrap().is_none());
    // Only a new file takes them: one reopened does not again.
    ix.remove_partial(&rp("p")).unwrap();
    drop(ix);
    let ix = Index::open(d.path(), &root).unwrap();
    assert!(ix.partial(&rp("p")).unwrap().is_none());
    // The old file is left as it was.
    let old = rusqlite::Connection::open(&v1).unwrap();
    let n: i64 = old
        .query_row("SELECT count(*) FROM partials", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn remove_unused_keeps_a_file_another_connection_has_open() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    drop(Index::open(d.path(), &root).unwrap());
    let (v2, v1) = v2_and_v1_names(d.path());
    std::fs::rename(&v2, &v1).unwrap();
    // Another process's connection, idle after a read, as an old daemon's.
    let other = rusqlite::Connection::open(&v1).unwrap();
    let _: i64 = other
        .query_row("SELECT count(*) FROM meta", [], |r| r.get(0))
        .unwrap();
    assert!(!Index::remove_unused(&v1).unwrap());
    assert!(v1.exists());
    drop(other);
    assert!(Index::remove_unused(&v1).unwrap());
    assert_eq!(sidecars(&v1), Vec::<std::path::PathBuf>::new());
    assert!(!Index::is_current_file(&v1));
}

#[test]
fn a_path_written_again_keeps_its_id_and_replaces_its_chunks() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let mut ix = Index::open(d.path(), &root).unwrap();
    let (old, new) = (digest_bytes(&[1u8; 4096]), digest_bytes(&[2u8; 4096]));
    let at = |ix: &Index, h: &[u8; 32]| ix.reader().find_chunks(h, None, 9).unwrap();
    let mut e = entry("a", Some(old.hash));
    e.size = old.size;
    ix.put_entry(&rp("a"), &e, (1, 2), Some(&old)).unwrap();
    ix.put_entry(&rp("b"), &e, (1, 2), Some(&old)).unwrap();
    let id = at(&ix, &old.chunks[0].hash)[0].entry_id;

    e.whole_hash = Some(Hash {
        bytes: new.hash.to_vec(),
    });
    ix.put_entry(&rp("a"), &e, (3, 4), Some(&new)).unwrap();
    let got = ix.get_entry(&rp("a")).unwrap().unwrap();
    assert_eq!((got.ctime, got.digest), ((3, 4), Some(new.clone())));
    // Only `b` still holds the old chunk; `a` holds the new one, same id.
    let holders = at(&ix, &old.chunks[0].hash);
    assert_eq!(
        holders.iter().map(|h| &h.path).collect::<Vec<_>>(),
        [&rp("b")]
    );
    let holders = at(&ix, &new.chunks[0].hash);
    assert_eq!((holders.len(), holders[0].entry_id), (1, id));
    assert_eq!(ix.entry_identities().unwrap().len(), 2);
}

/// A path written again whose chunks partly changed, grew or shrank holds
/// exactly its new chunks afterwards; a file written again without a digest
/// holds none.
#[test]
fn a_path_written_again_holds_exactly_its_new_chunks() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let mut ix = Index::open(d.path(), &root).unwrap();
    // Pseudo-random bytes, so content-defined chunking cuts several chunks.
    let bytes = |seed: u64, n: usize| {
        let mut x = seed | 1;
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.truncate(n);
        out
    };
    let base = bytes(3, 1 << 21);
    let mut changed = base.clone();
    changed[1 << 20] ^= 0xFF;
    let shorter = base[..1 << 20].to_vec();
    let mut longer = base.clone();
    longer.extend(bytes(5, 1 << 20));
    let held = |ix: &Index, path: &str| ix.get_entry(&rp(path)).unwrap().unwrap().digest;
    let holders = |ix: &Index, h: &[u8; 32]| ix.reader().find_chunks(h, None, 9).unwrap().len();
    let mut last: Option<irsync_proto::chunk::FileDigest> = None;
    for data in [&base, &changed, &shorter, &longer, &base] {
        let dg = digest_bytes(data);
        assert!(dg.chunks.len() > 2);
        let mut e = entry("a", Some(dg.hash));
        e.size = dg.size;
        ix.put_entry(&rp("a"), &e, (1, 2), Some(&dg)).unwrap();
        assert_eq!(held(&ix, "a"), Some(dg.clone()));
        if let Some(old) = &last {
            for c in &old.chunks {
                let want = usize::from(dg.chunks.iter().any(|n| n.hash == c.hash));
                assert_eq!(holders(&ix, &c.hash), want);
            }
        }
        last = Some(dg);
    }
    let mut e = entry("a", None);
    e.size = 0;
    ix.put_entry(&rp("a"), &e, (1, 2), None).unwrap();
    assert_eq!(held(&ix, "a"), None);
    for c in &last.unwrap().chunks {
        assert_eq!(holders(&ix, &c.hash), 0);
    }
}

/// A key's oldest sessions go when it has more than the limit. A session a
/// connection holds, another key's sessions, and rows that name no key
/// are left alone.
#[test]
fn trimming_keeps_the_newest_sessions_of_one_key() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let row = |id: u8, who: &[u8], at: i64| SessionRow {
        id: [id; 16],
        key: vec![id],
        plan: vec![],
        progress: vec![],
        created_at: at,
        updated_at: at,
        owner: who.to_vec(),
        entries: vec![],
    };
    for (id, at) in [(1, 10), (2, 20), (3, 30), (4, 40), (5, 50)] {
        ix.save_session(&row(id, b"alice", at)).unwrap();
    }
    ix.save_session(&row(6, b"bob", 1)).unwrap();
    ix.save_session(&row(7, b"", 2)).unwrap();
    assert_eq!(
        ix.load_session_by_id(&[5; 16]).unwrap().unwrap().owner,
        b"alice"
    );
    assert_eq!(ix.load_session_by_id(&[7; 16]).unwrap().unwrap().owner, b"");

    let have = |ix: &Index| -> Vec<u8> {
        let mut v: Vec<u8> = ix.all_sessions().unwrap().iter().map(|s| s.id[0]).collect();
        v.sort();
        v
    };
    // Session 1 is the oldest, but a connection holds it: 2 goes instead,
    // and 1 does not count towards the three that stay.
    let live = std::collections::HashSet::from([[1u8; 16]]);
    assert_eq!(
        ix.trim_sessions_of(b"alice", &live, 3).unwrap(),
        vec![[2; 16]]
    );
    assert_eq!(have(&ix), [1, 3, 4, 5, 6, 7]);
    // Nobody holds it any more: now it is the one over the limit.
    let none = std::collections::HashSet::new();
    assert_eq!(
        ix.trim_sessions_of(b"alice", &none, 3).unwrap(),
        vec![[1; 16]]
    );
    assert_eq!(
        ix.trim_sessions_of(b"alice", &none, 3).unwrap(),
        Vec::<[u8; 16]>::new()
    );
    assert_eq!(have(&ix), [3, 4, 5, 6, 7]);
    // Newest first: the two oldest of the three go.
    assert_eq!(
        ix.trim_sessions_of(b"alice", &none, 1).unwrap(),
        vec![[4; 16], [3; 16]]
    );
    assert_eq!(have(&ix), [5, 6, 7]);
}

/// An index made before sessions recorded their owner gets the column when
/// it is opened, and keeps its sessions.
#[test]
fn an_index_without_the_owner_column_is_upgraded() {
    let d = tempfile::tempdir().unwrap();
    let old = SessionRow {
        id: [1; 16],
        key: b"k".to_vec(),
        plan: vec![1],
        progress: vec![2],
        created_at: 10,
        updated_at: 20,
        owner: vec![],
        entries: vec![],
    };
    Index::open(d.path(), d.path())
        .unwrap()
        .save_session(&old)
        .unwrap();
    let file = index_files(d.path()).pop().expect("the index file");
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute_batch("ALTER TABLE sessions DROP COLUMN owner")
        .unwrap();
    drop(conn);

    let mut ix = Index::open(d.path(), d.path()).unwrap();
    assert_eq!(ix.load_session_by_id(&[1; 16]).unwrap().unwrap(), old);
    let new = SessionRow {
        id: [2; 16],
        key: b"n".to_vec(),
        owner: b"alice".to_vec(),
        ..old.clone()
    };
    ix.save_session(&new).unwrap();
    assert_eq!(ix.load_session_by_id(&[2; 16]).unwrap().unwrap(), new);
}

fn plan_row(id: u8, entries: &[(u64, &[u8])]) -> SessionRow {
    SessionRow {
        id: [id; 16],
        key: vec![id],
        plan: vec![1],
        progress: vec![2],
        created_at: 10,
        updated_at: 20,
        owner: vec![],
        entries: entries.iter().map(|(p, e)| (*p, e.to_vec())).collect(),
    }
}

/// The plan entry rows of every session in the index at `state`.
fn entry_rows(state: &std::path::Path) -> i64 {
    let file = index_files(state).pop().expect("the index file");
    rusqlite::Connection::open(&file)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM session_entries", [], |r| r.get(0))
        .unwrap()
}

/// A session reads back with its plan entries, in plan order.
#[test]
fn a_session_reads_back_with_its_plan_entries_in_order() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let s = plan_row(1, &[(0, b"a"), (1, b"b"), (2, b"c")]);
    ix.save_session(&s).unwrap();
    assert_eq!(ix.load_session_by_id(&[1; 16]).unwrap().unwrap(), s);
    assert_eq!(ix.load_session_by_key(&[1]).unwrap().unwrap(), s);
    assert_eq!(ix.all_sessions().unwrap(), vec![s]);
}

/// A full save replaces every entry the session had.
#[test]
fn saving_a_session_replaces_all_its_entries() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    ix.save_session(&plan_row(1, &[(0, b"a"), (1, b"b"), (2, b"c")]))
        .unwrap();
    let s = plan_row(1, &[(0, b"z")]);
    ix.save_session(&s).unwrap();
    assert_eq!(ix.load_session_by_id(&[1; 16]).unwrap().unwrap(), s);
}

/// An update writes the row and the entries it is given, and keeps the
/// session's other entries.
#[test]
fn updating_a_session_writes_only_the_entries_it_is_given() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    ix.save_session(&plan_row(1, &[(0, b"a"), (1, b"b"), (2, b"c")]))
        .unwrap();
    let mut u = plan_row(1, &[(1, b"B"), (3, b"d")]);
    u.progress = vec![9];
    u.updated_at = 30;
    assert_eq!(ix.update_session(&u).unwrap(), Updated::Saved(None));
    let mut want = plan_row(1, &[(0, b"a"), (1, b"B"), (2, b"c"), (3, b"d")]);
    want.progress = vec![9];
    want.updated_at = 30;
    assert_eq!(ix.load_session_by_id(&[1; 16]).unwrap().unwrap(), want);
}

/// A session with no row (removed or replaced since it was saved) is not
/// updated: its entries alone would be a plan with holes.
#[test]
fn updating_a_session_without_a_row_writes_nothing() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    assert_eq!(
        ix.update_session(&plan_row(1, &[(5, b"x")])).unwrap(),
        Updated::Missing
    );
    assert!(ix.load_session_by_id(&[1; 16]).unwrap().is_none());
    drop(ix);
    assert_eq!(entry_rows(d.path()), 0);
}

/// Every way a session goes also takes its plan entries.
#[test]
fn removing_a_session_removes_its_entries() {
    let d = tempfile::tempdir().unwrap();
    let mut ix = Index::open(d.path(), d.path()).unwrap();
    let full = |id| plan_row(id, &[(0, b"a"), (1, b"b")]);
    // Finished.
    ix.save_session(&full(1)).unwrap();
    assert!(ix.delete_session(&[1; 16]).unwrap());
    // Replaced by a newer session with the same key.
    ix.save_session(&full(2)).unwrap();
    ix.save_session(&SessionRow {
        id: [3; 16],
        entries: vec![],
        ..full(2)
    })
    .unwrap();
    // Too old.
    ix.save_session(&full(4)).unwrap();
    ix.delete_sessions_older_than(Duration::from_secs(1))
        .unwrap();
    // One too many for its owner.
    for id in [5, 6] {
        ix.save_session(&SessionRow {
            owner: b"alice".to_vec(),
            updated_at: id.into(),
            ..full(id)
        })
        .unwrap();
    }
    ix.trim_sessions_of(b"alice", &Default::default(), 1)
        .unwrap();
    assert!(ix.load_session_by_id(&[5; 16]).unwrap().is_none());
    assert_eq!(
        ix.load_session_by_id(&[6; 16]).unwrap().unwrap(),
        SessionRow {
            owner: b"alice".to_vec(),
            updated_at: 6,
            ..full(6)
        }
    );
    drop(ix);
    assert_eq!(entry_rows(d.path()), 2, "only session 6's entries are left");
}
