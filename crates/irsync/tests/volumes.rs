//! irsync on the Windows file systems besides NTFS: ReFS (Dev Drive),
//! exFAT and FAT32 (USB sticks, SD cards). Each test runs on every volume
//! that `IRSYNC_TEST_REFS`, `IRSYNC_TEST_EXFAT` and `IRSYNC_TEST_FAT32`
//! name a directory on, and skips the others with a `skipping:` line;
//! CI has none. The source of a push and of a pull is on the temp
//! directory's volume (NTFS), so the times it sends are finer than FAT's.
#![cfg(windows)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{Flow, Harness};
use irsync_cli::cli::{Args, FromArgs};
use irsync_engine::options::SyncOptions;
use irsync_engine::session::family::fat_time;
use irsync_engine::session::Outcome;

async fn within60<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), f)
        .await
        .expect("test timed out after 60 s")
}

/// `irsync -a` with `extra` options.
fn opts(extra: &[&str]) -> SyncOptions {
    let mut v = vec!["irsync", "-a"];
    v.extend_from_slice(extra);
    v.extend_from_slice(&["src/", "host:m/"]);
    SyncOptions::from_args(&Args::try_parse_from(v).unwrap())
}

/// The volumes named by `IRSYNC_TEST_REFS`, `IRSYNC_TEST_EXFAT` and
/// `IRSYNC_TEST_FAT32`, each a directory on a volume of that file
/// system, with the file system's name. One not set is left out, said so.
fn test_volumes() -> Vec<(&'static str, PathBuf)> {
    let mut v = Vec::new();
    for (var, fs) in [
        ("IRSYNC_TEST_REFS", "ReFS"),
        ("IRSYNC_TEST_EXFAT", "exFAT"),
        ("IRSYNC_TEST_FAT32", "FAT32"),
    ] {
        match std::env::var_os(var) {
            Some(p) if !p.is_empty() => {
                let p = PathBuf::from(p);
                let on = irsync_engine::platform::testutil::file_system_name(&p).unwrap();
                assert_eq!(on, fs, "{var} names {p:?}, which is on {on}");
                v.push((fs, p));
            }
            _ => eprintln!("skipping: {fs}, as {var} names no directory on such a volume"),
        }
    }
    v
}

fn at(sec: u64, nsec: u32) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::new(sec, nsec)
}

/// `(sec, nsec)` since the epoch of a time from 1970 on.
fn unix(t: SystemTime) -> (i64, u32) {
    let d = t.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    (d.as_secs() as i64, d.subsec_nanos())
}

/// A source tree with times FAT cannot keep as they are: odd seconds,
/// fractions, before 1980 and after 2107.
fn fill(src: &Path) {
    fs::create_dir_all(src.join("a").join("b")).unwrap();
    let files: [(&str, &[u8], SystemTime); 6] = [
        ("top", b"top", at(1_500_000_001, 123_456_700)),
        ("a/one", b"one", at(1_600_000_000, 0)),
        ("a/b/deep", b"deep", at(1_700_000_000, 999_999_900)),
        ("empty", b"", at(1_500_000_000, 100)),
        ("old", b"before 1980", at(1, 0)),
        ("late", b"after 2107", at(5_000_000_000, 0)),
    ];
    for (name, bytes, t) in files {
        let p = src.join(name);
        fs::write(&p, bytes).unwrap();
        common::set_modified(&p, t).unwrap();
    }
    let big: Vec<u8> = (0..(1u32 << 20))
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    fs::write(src.join("big"), &big).unwrap();
}

/// The files below `root`, with their bytes and times, by path.
fn files(root: &Path) -> Vec<(String, Vec<u8>, (i64, u32))> {
    let mut v = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            if m.is_dir() {
                todo.push(e.path());
                continue;
            }
            let rel = e
                .path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            v.push((
                rel,
                fs::read(e.path()).unwrap(),
                unix(m.modified().unwrap()),
            ));
        }
    }
    v.sort();
    v
}

/// `dst` holds `src`'s files, with their times as the volume `fs` keeps
/// them.
fn assert_copy(src: &Path, dst: &Path, fs: &str) {
    let want: Vec<_> = files(src)
        .into_iter()
        .map(|(p, b, t)| (p, b, if fs == "ReFS" { t } else { fat_time(t) }))
        .collect();
    assert_eq!(files(dst), want, "{fs}");
}

/// The entries a run changed in any way, metadata only included.
async fn changed(
    h: &Harness,
    o: &SyncOptions,
    flow: Flow,
    side: irsync_engine::session::LocalSide,
) -> (Outcome, Vec<String>) {
    let mut bus = side.bus.subscribe();
    let out = within60(h.run_side(o, flow, side)).await.expect("session");
    let mut itemized = Vec::new();
    while let Ok(e) = bus.try_recv() {
        if let irsync_engine::session::Event::Itemized(p, code) = e {
            itemized.push(format!("{code} {}", String::from_utf8_lossy(p.as_bytes())));
        }
    }
    (out, itemized)
}

/// A push onto each volume (the daemon receives there): the tree arrives,
/// a stale file goes and a read-only one is replaced; a second run has
/// nothing to do and changes no time; a changed file is sent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_onto_refs_exfat_and_fat32() {
    for (fs, base) in test_volumes() {
        let h = Harness::new_in(&base).await;
        let src = tempfile::tempdir().unwrap();
        fill(src.path());
        let dst = h.export.path();
        fs::write(dst.join("stale"), b"stale").unwrap();
        fs::write(dst.join("top"), b"read-only").unwrap();
        let mut perm = fs::metadata(dst.join("top")).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(dst.join("top"), perm).unwrap();
        let side = || Harness::side_for(src.path(), h.client_state.path());
        let o = opts(&["--delete", "-i"]);
        let (first, _) = changed(&h, &o, Flow::Push, side()).await;
        assert!(first.errors.is_empty(), "{fs}: {:?}", first.errors);
        assert_copy(src.path(), dst, fs);
        let (second, itemized) = changed(&h, &o, Flow::Push, side()).await;
        assert!(second.errors.is_empty(), "{fs}: {:?}", second.errors);
        assert_eq!(second.files_transferred, 0, "{fs}");
        assert!(itemized.is_empty(), "{fs} touched: {itemized:?}");
        assert_copy(src.path(), dst, fs);
        // The same size and a new time: sent as a delta over the old file.
        let mut big = fs::read(src.path().join("big")).unwrap();
        big[1000..1010].copy_from_slice(b"0123456789");
        fs::write(src.path().join("big"), &big).unwrap();
        common::set_modified(&src.path().join("big"), at(1_800_000_001, 0)).unwrap();
        let (third, itemized) = changed(&h, &o, Flow::Push, side()).await;
        assert!(third.errors.is_empty(), "{fs}: {:?}", third.errors);
        assert_eq!(third.files_transferred, 1, "{fs}: {itemized:?}");
        assert_copy(src.path(), dst, fs);
    }
}

/// A pull onto each volume (the client receives there): the tree arrives,
/// and a second run has nothing to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pull_onto_refs_exfat_and_fat32() {
    for (fs, base) in test_volumes() {
        let h = Harness::new().await;
        fill(h.export.path());
        let dst = tempfile::tempdir_in(&base).unwrap();
        let side = || Harness::side_for(dst.path(), h.client_state.path());
        let o = opts(&["--delete", "-i"]);
        let (first, _) = changed(&h, &o, Flow::Pull, side()).await;
        assert!(first.errors.is_empty(), "{fs}: {:?}", first.errors);
        assert_copy(h.export.path(), dst.path(), fs);
        let (second, itemized) = changed(&h, &o, Flow::Pull, side()).await;
        assert!(second.errors.is_empty(), "{fs}: {:?}", second.errors);
        assert_eq!(second.files_transferred, 0, "{fs}");
        assert!(itemized.is_empty(), "{fs} touched: {itemized:?}");
    }
}

/// Links onto exFAT and FAT32, which hold none: a symlink fails by itself,
/// saying so, and a hard-link pair (`-H`) arrives as two files; the second
/// run sends nothing again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn links_onto_exfat_and_fat32() {
    for (fs, base) in test_volumes() {
        if fs == "ReFS" {
            continue;
        }
        let h = Harness::new_in(&base).await;
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("file"), b"file").unwrap();
        fs::hard_link(src.path().join("file"), src.path().join("twin")).unwrap();
        let symlinks = common::symlinks_available();
        if symlinks {
            common::file_symlink(Path::new("file"), &src.path().join("link")).unwrap();
        } else {
            eprintln!("skipping: the symlink part, as this process may not make symlinks");
        }
        let side = || Harness::side_for(src.path(), h.client_state.path());
        let o = opts(&["-H"]);
        let refused = |out: &Outcome| {
            let want: Vec<(String, String)> = if symlinks {
                vec![(
                    "link".into(),
                    "receiver: this volume cannot hold symlinks (exFAT and FAT32 have none)".into(),
                )]
            } else {
                vec![]
            };
            let got: Vec<(String, String)> = out
                .errors
                .iter()
                .map(|(p, m)| {
                    (
                        String::from_utf8_lossy(p.as_bytes()).into_owned(),
                        m.clone(),
                    )
                })
                .collect();
            assert_eq!(got, want, "{fs}");
        };
        let first = within60(h.run_side(&o, Flow::Push, side()))
            .await
            .expect("session");
        refused(&first);
        let dst = h.export.path();
        assert_eq!(fs::read(dst.join("file")).unwrap(), b"file", "{fs}");
        assert_eq!(fs::read(dst.join("twin")).unwrap(), b"file", "{fs}");
        assert!(!dst.join("link").exists(), "{fs}");
        let second = within60(h.run_side(&o, Flow::Push, side()))
            .await
            .expect("session");
        refused(&second);
        assert_eq!(second.files_transferred, 0, "{fs}");
    }
}
