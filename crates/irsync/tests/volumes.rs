//! irsync on exFAT and FAT32 (USB sticks, SD cards), and on ReFS (Dev
//! Drive) on Windows. Each test runs on every volume that
//! `IRSYNC_TEST_REFS`, `IRSYNC_TEST_EXFAT` and `IRSYNC_TEST_FAT32` name a
//! directory on, and skips the others with a `skipping:` line. CI makes
//! the last two on Linux and macOS. The source of a push and of a pull is
//! on the temp directory's volume, so the times it sends are finer than
//! FAT's.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{Flow, Harness};
use irsync_cli::cli::{Args, FromArgs};
use irsync_engine::options::SyncOptions;
use irsync_engine::platform::Times;
use irsync_engine::session::family::kept_time;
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

/// The files below `root`, with their bytes and times, by path. Left out
/// are the `._NAME` files macOS makes next to a file or a folder on a
/// volume without extended attributes, to keep them in.
fn files(root: &Path) -> Vec<(String, Vec<u8>, (i64, u32))> {
    let mut v = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            if cfg!(target_os = "macos") && e.file_name().to_string_lossy().starts_with("._") {
                continue;
            }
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
    let times = match fs {
        "ReFS" => Times::Fine,
        _ if cfg!(windows) => Times::FatUp,
        "exFAT" => Times::FatHundredths,
        _ => Times::FatDown,
    };
    let want: Vec<_> = files(src)
        .into_iter()
        .map(|(p, b, t)| (p, b, kept_time(t, times)))
        .collect();
    assert_eq!(files(dst), want, "{fs}");
}

/// The entries a run changed in any way, metadata only included, and the
/// names it made as hard links (or as copies in their place).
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
        let (p, code) = match e {
            irsync_engine::session::Event::Itemized(p, code) => (p, code),
            irsync_engine::session::Event::Hardlinked(p, _) => (p, "linked".to_string()),
            _ => continue,
        };
        itemized.push(format!("{code} {}", String::from_utf8_lossy(p.as_bytes())));
    }
    (out, itemized)
}

/// Runs again after a first sync with `--delete`, and finds nothing to do:
/// the `._NAME` files macOS makes (see [`files`]) are left alone too.
async fn nothing_to_do(
    h: &Harness,
    o: &SyncOptions,
    flow: Flow,
    side: irsync_engine::session::LocalSide,
    fs: &str,
) {
    let (out, itemized) = changed(h, o, flow, side).await;
    assert!(out.errors.is_empty(), "{fs}: {:?}", out.errors);
    assert_eq!(out.files_transferred, 0, "{fs}");
    assert!(itemized.is_empty(), "{fs} touched: {itemized:?}");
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
        nothing_to_do(&h, &o, Flow::Push, side(), fs).await;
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
        nothing_to_do(&h, &o, Flow::Pull, side(), fs).await;
    }
}

/// Links onto exFAT and FAT32, which hold none: a symlink fails by itself,
/// saying so (macOS makes it there in a way of its own), and a hard-link
/// pair (`-H`) arrives as two files. The second run sends nothing again and
/// leaves both files alone (#939); once the source's file changes, both
/// change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn links_onto_exfat_and_fat32() {
    for (fs, base) in test_volumes() {
        if fs == "ReFS" {
            continue;
        }
        let h = Harness::new_in(&base).await;
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("file"), b"file").unwrap();
        common::set_modified(&src.path().join("file"), at(1_500_000_001, 123_456_700)).unwrap();
        fs::hard_link(src.path().join("file"), src.path().join("twin")).unwrap();
        let symlinks = common::symlinks_available();
        if symlinks {
            irsync_engine::platform::testutil::symlink(Path::new("file"), &src.path().join("link"))
                .unwrap();
        } else {
            eprintln!("skipping: the symlink part, as this process may not make symlinks");
        }
        let side = || Harness::side_for(src.path(), h.client_state.path());
        let o = opts(&["-H", "-i"]);
        let refused = |out: &Outcome| {
            let want: Vec<(String, String)> = if symlinks && !cfg!(target_os = "macos") {
                vec![(
                    "link".into(),
                    "receiver: this volume cannot hold symlinks (exFAT and FAT32 have none)"
                        .to_string(),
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
        assert_eq!(
            dst.join("link").is_symlink(),
            cfg!(target_os = "macos"),
            "{fs}"
        );
        let (second, itemized) = changed(&h, &o, Flow::Push, side()).await;
        refused(&second);
        assert_eq!(second.files_transferred, 0, "{fs}");
        let touched = |name: &str| itemized.iter().any(|i| i.ends_with(&format!(" {name}")));
        assert!(!touched("file") && !touched("twin"), "{fs}: {itemized:?}");
        // The same size and a new time, under both names.
        fs::write(src.path().join("file"), b"FILE").unwrap();
        common::set_modified(&src.path().join("file"), at(1_600_000_001, 0)).unwrap();
        let (third, _) = changed(&h, &o, Flow::Push, side()).await;
        refused(&third);
        assert_eq!(third.files_transferred, 1, "{fs}");
        assert_eq!(fs::read(dst.join("file")).unwrap(), b"FILE", "{fs}");
        assert_eq!(fs::read(dst.join("twin")).unwrap(), b"FILE", "{fs}");
    }
}

/// Two names that differ only by case, from a source that holds both (here
/// a crafted listing), onto volumes that ignore case: the first arrives and
/// the second fails against it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_case_pair_onto_refs_exfat_and_fat32() {
    for (fs, base) in test_volumes() {
        let h = Harness::new_in(&base).await;
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("README"), b"first").unwrap();
        let mut side = Harness::side_for(src.path(), h.client_state.path());
        side.hooks.inject_listing = Some(std::sync::Arc::new(|e| {
            if e.path != b"README" {
                return Vec::new();
            }
            let mut other = e.clone();
            other.path = b"readme".to_vec();
            vec![other]
        }));
        let out = within60(h.run_side(&opts(&[]), Flow::Push, side))
            .await
            .expect("session");
        let got: Vec<_> = out
            .errors
            .iter()
            .map(|(p, m)| (p.as_bytes(), m.as_str()))
            .collect();
        assert_eq!(
            got,
            [(&b"readme"[..], "receiver: differs only by case from README")],
            "{fs}"
        );
        let held = files(h.export.path());
        assert_eq!(held.len(), 1, "{fs}: {held:?}");
        assert_eq!((&held[0].0[..], &held[0].1[..]), ("README", &b"first"[..]));
    }
}

/// An HFS+ volume in a disk image of its own, detached when dropped.
#[cfg(target_os = "macos")]
struct HfsVolume {
    dir: tempfile::TempDir,
}

#[cfg(target_os = "macos")]
impl HfsVolume {
    fn new() -> HfsVolume {
        let v = HfsVolume {
            dir: tempfile::tempdir().unwrap(),
        };
        let image = v.dir.path().join("hfs.dmg");
        let hdiutil = |args: &[&str], p: &Path| {
            let out = std::process::Command::new("/usr/bin/hdiutil")
                .args(args)
                .arg(p)
                .output()
                .unwrap();
            assert!(out.status.success(), "hdiutil {args:?}: {out:?}");
        };
        hdiutil(&["create", "-quiet", "-size", "20m", "-fs", "HFS+"], &image);
        let at = v.mount();
        fs::create_dir(&at).unwrap();
        let at = at.to_str().unwrap();
        hdiutil(
            &["attach", "-quiet", "-nobrowse", "-mountpoint", at],
            &image,
        );
        v
    }

    fn mount(&self) -> PathBuf {
        self.dir.path().join("mnt")
    }
}

#[cfg(target_os = "macos")]
impl Drop for HfsVolume {
    fn drop(&mut self) {
        let _ = std::process::Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(self.mount())
            .status();
    }
}

/// Names with an accent onto HFS+, exFAT and FAT32 on macOS, which list
/// them in another Unicode form (NFD) than they were made with (NFC). The
/// next run takes each listed name for the source's own (#1194): it sends
/// nothing and deletes nothing, in any mode; what only the destination has
/// goes, and a changed file is updated. A source with both forms: the
/// second fails, on both runs.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_accent_onto_hfs_exfat_and_fat32() {
    const NFC: &str = "\u{e9}t\u{e9}";
    const NFD: &str = "e\u{301}te\u{301}";
    // This one sorts before its NFD form, the other after.
    const GREEK: (&str, &str) = ("\u{3ac}", "\u{3b1}\u{301}");
    let hfs = HfsVolume::new();
    let mut volumes = test_volumes();
    volumes.push(("HFS+", hfs.mount()));
    for (fs, base) in volumes {
        for mode in [
            "--no-delete",
            "--delete-before",
            "--delete-during",
            "--delete-after",
        ] {
            let extra: &[&str] = if mode == "--no-delete" { &[] } else { &[mode] };
            let h = Harness::new_in(&base).await;
            let src = tempfile::tempdir().unwrap();
            fs::create_dir(src.path().join(NFC)).unwrap();
            fs::write(src.path().join(NFC).join(NFC), b"inside").unwrap();
            fs::write(src.path().join(NFC).join("plain"), b"plain").unwrap();
            fs::write(src.path().join(format!("{NFC}.txt")), b"text").unwrap();
            fs::write(src.path().join(GREEK.0), b"greek").unwrap();
            let want = |text: &str| {
                let mut v = vec![
                    (format!("{NFD}.txt"), text.as_bytes().to_vec()),
                    (format!("{NFD}/{NFD}"), b"inside".to_vec()),
                    (format!("{NFD}/plain"), b"plain".to_vec()),
                    (GREEK.1.to_string(), b"greek".to_vec()),
                ];
                v.sort();
                v
            };
            // Files sent and entries deleted, for each run.
            for (run, sent, deleted) in [(1, 4, 0), (2, 0, 0), (3, 0, 2), (4, 1, 0), (5, 0, 0)] {
                let what = format!("{fs} {mode} {run}");
                let deletes = !extra.is_empty();
                if run == 3 && deletes {
                    fs::write(h.export.path().join(NFD).join("old"), b"old").unwrap();
                    fs::write(h.export.path().join("o\u{301}"), b"old").unwrap();
                }
                if run == 4 {
                    fs::write(src.path().join(format!("{NFC}.txt")), b"new text").unwrap();
                }
                let side = Harness::side_for(src.path(), h.client_state.path());
                let out = within60(h.run_side(&opts(extra), Flow::Push, side))
                    .await
                    .expect("session");
                assert!(out.errors.is_empty(), "{what}: {:?}", out.errors);
                assert_eq!(out.files_transferred, sent, "{what}");
                let deleted = if deletes { deleted } else { 0 };
                assert_eq!(out.deleted.len(), deleted, "{what}: {:?}", out.deleted);
                if run > 1 {
                    assert_eq!(out.created, 0, "{what}");
                }
                let mut held: Vec<_> = files(h.export.path())
                    .into_iter()
                    .map(|(p, b, _)| (p, b))
                    .collect();
                held.sort();
                let text = if run >= 4 { "new text" } else { "text" };
                assert_eq!(held, want(text), "{what}");
            }
        }
        // The form that sorts first arrives, whichever the volume lists.
        for (first, second) in [(NFD, NFC), GREEK] {
            let h = Harness::new_in(&base).await;
            let src = tempfile::tempdir().unwrap();
            fs::write(src.path().join(first), b"first").unwrap();
            for run in 1..=2 {
                let mut side = Harness::side_for(src.path(), h.client_state.path());
                side.hooks.inject_listing = Some(std::sync::Arc::new(|e| {
                    if e.path != first.as_bytes() {
                        return Vec::new();
                    }
                    let mut other = e.clone();
                    other.path = second.as_bytes().to_vec();
                    vec![other]
                }));
                let out = within60(h.run_side(&opts(&["--delete"]), Flow::Push, side))
                    .await
                    .expect("session");
                let got: Vec<_> = out
                    .errors
                    .iter()
                    .map(|(p, m)| (p.as_bytes().to_vec(), m.clone()))
                    .collect();
                assert_eq!(
                    got,
                    [(
                        second.as_bytes().to_vec(),
                        format!("receiver: differs only by Unicode form from {first}")
                    )],
                    "{fs} {run}"
                );
                let held = files(h.export.path());
                assert_eq!(held.len(), 1, "{fs} {run}: {held:?}");
                assert_eq!(held[0].1, b"first", "{fs} {run}");
            }
        }
    }
}

/// Deletion onto exFAT and FAT32 on macOS, which keeps the extended
/// attributes of `NAME` in `._NAME` there (#938). In every mode, and both
/// ways, they stay while `NAME` does and go with it; a stray one goes; with
/// `--delete-system-files` all go.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attributes_on_exfat_and_fat32_outlive_a_deletion() {
    let xattr = |args: &[&str], p: &Path| {
        let out = std::process::Command::new("/usr/bin/xattr")
            .args(args)
            .arg(p)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
    };
    const ATTR: &str = "irsync.test";
    for (fs, base) in test_volumes() {
        for flow in [Flow::Push, Flow::Pull] {
            for mode in ["--delete-before", "--delete-during", "--delete-after"] {
                let what = format!("{fs} {flow:?} {mode}");
                let (h, other) = match flow {
                    Flow::Push => (Harness::new_in(&base).await, tempfile::tempdir().unwrap()),
                    Flow::Pull => (Harness::new().await, tempfile::tempdir_in(&base).unwrap()),
                };
                let (src, dst) = match flow {
                    Flow::Push => (other.path(), h.export.path()),
                    Flow::Pull => (h.export.path(), other.path()),
                };
                let side = || Harness::side_for(other.path(), h.client_state.path());
                fs::create_dir(src.join("dir")).unwrap();
                for f in ["keep", "gone", "dir/in"] {
                    fs::write(src.join(f), b"x").unwrap();
                }
                let o = opts(&[mode, "-i"]);
                let (first, _) = changed(&h, &o, flow, side()).await;
                assert!(first.errors.is_empty(), "{what}: {:?}", first.errors);
                for f in ["keep", "gone", "dir", "dir/in"] {
                    assert!(xattr(&["-w", ATTR, "v"], &dst.join(f)).0, "{what}: {f}");
                }
                let held = |f: &str| xattr(&["-p", ATTR], &dst.join(f)) == (true, "v".into());
                for f in ["._keep", "._gone", "._dir", "dir/._in"] {
                    assert!(dst.join(f).exists(), "{what}: macOS made no {f}");
                }
                fs::write(dst.join("._stray"), b"x").unwrap();
                fs::remove_file(src.join("gone")).unwrap();

                let (second, _) = changed(&h, &o, flow, side()).await;
                assert!(second.errors.is_empty(), "{what}: {:?}", second.errors);
                for f in ["keep", "dir", "dir/in"] {
                    assert!(held(f), "{what}: {f} lost its attribute");
                }
                for f in ["gone", "._gone", "._stray"] {
                    assert!(!dst.join(f).exists(), "{what}: {f} is still there");
                }
                nothing_to_do(&h, &o, flow, side(), fs).await;

                let all = opts(&[mode, "--delete-system-files", "-i"]);
                let (last, _) = changed(&h, &all, flow, side()).await;
                assert!(last.errors.is_empty(), "{what}: {:?}", last.errors);
                for f in ["keep", "dir/in"] {
                    assert!(dst.join(f).exists(), "{what}: {f}");
                    assert!(!held(f), "{what}: {f} kept its attribute");
                }
            }
        }
    }
}
