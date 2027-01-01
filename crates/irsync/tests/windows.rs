//! irsync on Windows, end to end: each test is a real sync between two
//! directories in one process (a daemon's export and a client's tree),
//! through the helpers in `tests/common`.
#![cfg(windows)]

mod common;
#[path = "common/signing.rs"]
mod signing;

use irsync_cli::cli::FromArgs;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{archive_opts, Flow, Harness, StateHome};
use irsync_cli::cli::Args;
use irsync_engine::options::SyncOptions;
use irsync_proto::v1::FileEntry;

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

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Whether the outcome holds the error `msg` for `path`, as a push reports
/// what its receiver (the daemon) said.
fn has_error(out: &irsync_engine::session::Outcome, path: &str, msg: &str) -> bool {
    out.errors
        .iter()
        .any(|(p, m)| p.as_bytes() == path.as_bytes() && m == &format!("receiver: {msg}"))
}

/// A new name that differs only by case from one already in the
/// destination fails by itself; the one there is unchanged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_case_only_clash_fails_the_second_entry() {
    let h = Harness::new().await;
    fs::write(h.local.path().join("README"), b"new").unwrap();
    fs::write(h.local.path().join("other"), b"other").unwrap();
    fs::write(h.export.path().join("Readme"), b"old").unwrap();
    let out = within60(h.run(&archive_opts(), Flow::Push))
        .await
        .expect("session");
    assert!(
        has_error(&out, "README", "differs only by case from Readme"),
        "{:?}",
        out.errors
    );
    assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
    assert_eq!(names(h.export.path()), ["Readme", "other"]);
    assert_eq!(fs::read(h.export.path().join("Readme")).unwrap(), b"old");
    assert_eq!(fs::read(h.export.path().join("other")).unwrap(), b"other");
}

/// Two names in one source directory that differ only by case (a
/// case-sensitive source, here a crafted listing): the first arrives, the
/// second fails against it, though it was made in this same session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_source_names_that_differ_only_by_case_place_the_first() {
    let h = Harness::new().await;
    fs::create_dir(h.local.path().join("d")).unwrap();
    fs::write(h.local.path().join("d").join("README"), b"first").unwrap();
    let mut local = h.local_side();
    local.hooks.inject_listing = Some(Arc::new(|e: &FileEntry| {
        if e.path == b"d/README" {
            // Sorts after `README`; read back through the same file.
            vec![FileEntry {
                path: b"d/Readme".to_vec(),
                ..e.clone()
            }]
        } else {
            Vec::new()
        }
    }));
    let out = within60(h.run_side(&archive_opts(), Flow::Push, local))
        .await
        .expect("session");
    assert!(
        has_error(&out, "d/Readme", "differs only by case from d/README"),
        "{:?}",
        out.errors
    );
    assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
    assert_eq!(names(&h.export.path().join("d")), ["README"]);
    assert_eq!(
        fs::read(h.export.path().join("d").join("README")).unwrap(),
        b"first"
    );
}

/// Writes `files` (path, contents) below `root`, making their directories.
fn put(root: &Path, files: &[(&str, &str)]) {
    for (p, c) in files {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }
}

/// Every file below `root` with its contents, as (path with `/`, text).
fn tree_of(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        for e in fs::read_dir(&dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if e.file_type().unwrap().is_dir() {
                out.push((format!("{rel}/"), String::new()));
                stack.push((e.path(), rel));
            } else {
                out.push((rel, fs::read_to_string(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

fn owned(v: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut v: Vec<_> = v
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    v.sort();
    v
}

/// A name from the peer that is the 8.3 short name of another entry in
/// the destination fails by itself: the entry it would have been written
/// through is unchanged, and nothing lands in the directory behind such a
/// name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_short_name_of_another_entry_fails_that_entry() {
    let h = Harness::new().await;
    put(
        h.export.path(),
        &[
            ("longfilename.txt", "old"),
            ("longdirectoryname/keep", "keep"),
        ],
    );
    if !h.export.path().join("LONGFI~1.TXT").exists() || !h.export.path().join("LONGDI~1").exists()
    {
        common::skip_without_short_names();
        return;
    }
    put(
        h.local.path(),
        &[
            ("LONGFI~1.TXT", "new"),
            ("LONGDI~1/x", "x"),
            ("other", "other"),
        ],
    );
    let out = within60(h.run(&archive_opts(), Flow::Push))
        .await
        .expect("session");
    assert!(
        has_error(&out, "LONGFI~1.TXT", "is another name of longfilename.txt"),
        "{:?}",
        out.errors
    );
    assert!(
        has_error(&out, "LONGDI~1", "is another name of longdirectoryname"),
        "{:?}",
        out.errors
    );
    assert_eq!(
        tree_of(h.export.path()),
        owned(&[
            ("longdirectoryname/", ""),
            ("longdirectoryname/keep", "keep"),
            ("longfilename.txt", "old"),
            ("other", "other"),
        ])
    );
}

/// One push of `src` onto `dst` with `mode`; the outcome and what the
/// destination holds after it.
async fn case_rename(
    mode: &str,
    src: &[(&str, &str)],
    dst: &[(&str, &str)],
) -> (irsync_engine::session::Outcome, Vec<(String, String)>) {
    let h = Harness::new().await;
    put(h.local.path(), src);
    put(h.export.path(), dst);
    let out = within60(h.run(&opts(&[mode]), Flow::Push))
        .await
        .expect("session");
    let left = tree_of(h.export.path());
    (out, left)
}

/// The source renamed `readme` to `README`, and a delete mode is on.
/// Where deletion comes after the new name is refused (`--delete`,
/// `--delete-after`, `--delete-excluded`, and `--delete-during` when the
/// new name sorts first), the refused name protects the old one: the
/// destination keeps `readme` as it was, the run reports the clash, and
/// the next run does the same until the user renames by hand.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rename_by_case_keeps_the_old_name() {
    for mode in [
        "--delete",
        "--delete-after",
        "--delete-excluded",
        "--delete-during",
    ] {
        let (out, left) = case_rename(mode, &[("README", "renamed")], &[("readme", "old")]).await;
        assert!(
            has_error(&out, "README", "differs only by case from readme"),
            "{mode}: {:?}",
            out.errors
        );
        assert_eq!(out.errors.len(), 1, "{mode}: {:?}", out.errors);
        assert_eq!(left, owned(&[("readme", "old")]), "{mode}");
    }
}

/// The same for a directory: `docs/` in the source against `Docs/` in the
/// destination. Nothing under `Docs` is deleted or changed; `docs` fails
/// with the clash, and says once that its two entries were not created.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_directory_renamed_by_case_keeps_the_old_tree() {
    let kept = [("Docs/", ""), ("Docs/a", "old a"), ("Docs/old", "old")];
    for mode in ["--delete", "--delete-after", "--delete-excluded"] {
        let (out, left) = case_rename(
            mode,
            &[("docs/a", "new a"), ("docs/b", "new b")],
            &[("Docs/a", "old a"), ("Docs/old", "old")],
        )
        .await;
        assert!(
            has_error(&out, "docs", "differs only by case from Docs"),
            "{mode}: {:?}",
            out.errors
        );
        assert!(
            has_error(&out, "docs", "2 entries below it not created"),
            "{mode}: {:?}",
            out.errors
        );
        assert_eq!(out.errors.len(), 2, "{mode}: {:?}", out.errors);
        assert_eq!(left, owned(&kept), "{mode}");
    }
    // --delete-during with the new name first (`Docs` < `docs`): the old
    // tree is protected before its deletions are due.
    let (out, left) = case_rename(
        "--delete-during",
        &[("Docs/a", "new a"), ("Docs/b", "new b")],
        &[("docs/a", "old a"), ("docs/old", "old")],
    )
    .await;
    assert!(
        has_error(&out, "Docs", "differs only by case from docs"),
        "{:?}",
        out.errors
    );
    assert_eq!(
        left,
        owned(&[("docs/", ""), ("docs/a", "old a"), ("docs/old", "old")])
    );
}

/// Where the old name is deleted before the new one is planned, there is
/// no clash and the rename is done in one run: always with
/// `--delete-before`, and with `--delete-during` when the old directory
/// sorts first and the walk leaves it before it reaches the new one. What
/// the source does not have is deleted, as `--delete` asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rename_by_case_done_when_the_old_name_goes_first() {
    let (out, left) = case_rename(
        "--delete-before",
        &[("README", "renamed")],
        &[("readme", "old")],
    )
    .await;
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(left, owned(&[("README", "renamed")]));
    let renamed = owned(&[("docs/", ""), ("docs/a", "new a"), ("docs/b", "new b")]);
    for mode in ["--delete-before", "--delete-during"] {
        let (out, left) = case_rename(
            mode,
            &[("docs/a", "new a"), ("docs/b", "new b")],
            &[("Docs/a", "old a"), ("Docs/old", "old")],
        )
        .await;
        assert!(out.errors.is_empty(), "{mode}: {:?}", out.errors);
        assert_eq!(left, renamed, "{mode}");
    }
}

/// Opens `p` for reading and writing as another program would, sharing
/// what `share` says (1 read, 2 write, 4 delete).
fn hold(p: &Path, share: u32) -> fs::File {
    common::open_sharing(p, share)
}

/// What a session reports for `path`, if anything.
fn error_of(out: &irsync_engine::session::Outcome, path: &str) -> Option<String> {
    out.errors
        .iter()
        .find(|(p, _)| p.as_bytes() == path.as_bytes())
        .map(|(_, m)| m.clone())
}

/// A destination another program holds open: sharing delete, it is
/// replaced; without, its entry fails as in use once the retries (about a
/// second) are spent, and the session goes on; let go within them, it is
/// replaced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destination_in_use() {
    let h = Harness::new().await;
    for name in ["shared", "locked", "brief", "other"] {
        fs::write(h.local.path().join(name), format!("new {name}")).unwrap();
    }
    for name in ["shared", "locked", "brief"] {
        fs::write(h.export.path().join(name), b"old").unwrap();
    }
    let shared = hold(&h.export.path().join("shared"), 7);
    let locked = hold(&h.export.path().join("locked"), 3);
    let brief = hold(&h.export.path().join("brief"), 3);
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        drop(brief);
    });
    let started = std::time::Instant::now();
    let out = within60(h.run(&archive_opts(), Flow::Push))
        .await
        .expect("session");
    letting_go.join().unwrap();
    assert!(
        has_error(&out, "locked", "in use by another program"),
        "{:?}",
        out.errors
    );
    assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "gave up before the retries were spent: {:?}",
        started.elapsed()
    );
    drop((shared, locked));
    let read = |n: &str| fs::read_to_string(h.export.path().join(n)).unwrap();
    assert_eq!(read("shared"), "new shared");
    assert_eq!(read("locked"), "old");
    assert_eq!(read("brief"), "new brief");
    assert_eq!(read("other"), "new other");
}

/// A source file another program has open for writing: sharing read, it is
/// sent; with no sharing, its entry fails as in use and the session goes
/// on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_file_held_by_a_writer() {
    let h = Harness::new().await;
    for name in ["shared", "locked", "other"] {
        fs::write(h.local.path().join(name), format!("new {name}")).unwrap();
    }
    let shared = hold(&h.local.path().join("shared"), 1);
    let locked = hold(&h.local.path().join("locked"), 0);
    let out = within60(h.run(&archive_opts(), Flow::Push))
        .await
        .expect("session");
    drop((shared, locked));
    let msg = error_of(&out, "locked").unwrap_or_default();
    assert!(msg == "in use by another program", "{:?}", out.errors);
    assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
    let read = |n: &str| fs::read_to_string(h.export.path().join(n)).unwrap();
    assert_eq!(read("shared"), "new shared");
    assert_eq!(read("other"), "new other");
    assert!(!h.export.path().join("locked").exists());
}

/// A destination file with the read-only attribute is replaced, and one
/// the source no longer has is deleted (`--delete`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn read_only_destinations() {
    let h = Harness::new().await;
    fs::write(h.local.path().join("ro"), b"newer").unwrap();
    for name in ["ro", "gone"] {
        let p = h.export.path().join(name);
        fs::write(&p, b"old").unwrap();
        let mut perm = fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&p, perm).unwrap();
    }
    let out = within60(h.run(&opts(&["--delete"]), Flow::Push))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(names(h.export.path()), ["ro"]);
    assert_eq!(fs::read(h.export.path().join("ro")).unwrap(), b"newer");
}

/// `p` (absolute) in the extended form, so the system takes every name in
/// it as written: no trailing dot or space dropped, `CON` a plain name,
/// no 260-character limit.
fn verbatim(p: &Path) -> std::path::PathBuf {
    let s = p.display().to_string();
    if s.starts_with(r"\\?\") {
        p.to_path_buf()
    } else {
        std::path::PathBuf::from(format!(r"\\?\{s}"))
    }
}

/// A tree of files, nested directories, a hard-link pair, an empty file
/// and a large file of zeros: equal after the first run; the second run
/// transfers nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tree_syncs_and_syncs_again_with_nothing_to_do() {
    use irsync_engine::platform::testutil::file_id;
    let h = Harness::new().await;
    let src = h.local.path();
    fs::create_dir_all(src.join("a").join("b").join("c")).unwrap();
    fs::write(src.join("top"), b"top").unwrap();
    fs::write(src.join("a").join("one"), b"one").unwrap();
    fs::write(src.join("a").join("b").join("c").join("deep"), b"deep").unwrap();
    fs::write(src.join("empty"), b"").unwrap();
    fs::write(src.join("a").join("linked"), b"twice").unwrap();
    fs::hard_link(src.join("a").join("linked"), src.join("also")).unwrap();
    let zeros = fs::File::create(src.join("zeros")).unwrap();
    zeros.set_len(64 << 20).unwrap();
    drop(zeros);
    let o = opts(&["-H"]);
    let first = within60(h.run(&o, Flow::Push))
        .await
        .expect("first session");
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    common::assert_trees_equal(src, h.export.path(), &o.preserve);
    let dst = h.export.path();
    assert_eq!(
        file_id(&dst.join("a").join("linked")).unwrap(),
        file_id(&dst.join("also")).unwrap(),
        "the hard-link pair is one file"
    );
    assert_eq!(fs::metadata(dst.join("zeros")).unwrap().len(), 64 << 20);
    // The second run, itemized (-i): the daemon tells the client every
    // entry it changes in any way, metadata only included.
    let touched = [
        "",
        "top",
        "a",
        "a/b",
        "a/b/c",
        "a/b/c/deep",
        "also",
        "empty",
        "zeros",
    ];
    let mtimes = |root: &Path| -> Vec<std::time::SystemTime> {
        touched
            .iter()
            .map(|p| fs::metadata(root.join(p)).unwrap().modified().unwrap())
            .collect()
    };
    let before = mtimes(dst);
    let o = opts(&["-H", "-i"]);
    let local = h.local_side();
    let mut bus = local.bus.subscribe();
    let second = within60(h.run_side(&o, Flow::Push, local))
        .await
        .expect("second session");
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    assert_eq!(second.files_transferred, 0);
    assert_eq!(second.bytes_transferred, 0);
    assert_eq!(second.created, 0);
    let mut itemized = Vec::new();
    while let Ok(e) = bus.try_recv() {
        if let irsync_engine::session::Event::Itemized(p, code) = e {
            itemized.push((p, code));
        }
    }
    assert!(itemized.is_empty(), "touched: {itemized:?}");
    assert_eq!(mtimes(dst), before, "a time changed");
    common::assert_trees_equal(src, h.export.path(), &o.preserve);
}

/// A path over 260 characters and names Windows takes only by handle or
/// in the extended form (`CON`, a trailing dot or space, a lone surrogate)
/// arrive as they are, both ways.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_paths_and_awkward_names_sync() {
    let h = Harness::new().await;
    let src = verbatim(h.local.path());
    let mut deep = src.clone();
    for i in 0..6 {
        deep.push(format!("{i}{}", "d".repeat(50)));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("far"), b"far").unwrap();
    assert!(deep.join("far").as_os_str().len() > 260 + 4);
    let surrogate = common::name_from_units(&[u16::from(b'x'), 0xD800]);
    for name in [
        std::ffi::OsString::from("CON"),
        "trail.".into(),
        "trail ".into(),
        surrogate.clone(),
    ] {
        fs::write(src.join(&name), name.to_string_lossy().as_bytes()).unwrap();
    }
    let o = archive_opts();
    let out = within60(h.run(&o, Flow::Push)).await.expect("push");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let dst = verbatim(h.export.path());
    common::assert_trees_equal(&src, &dst, &o.preserve);
    assert_eq!(fs::read(dst.join(&surrogate)).unwrap(), b"x\xEF\xBF\xBD");
    // And back: a pull into an empty directory.
    for e in fs::read_dir(&src).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            fs::remove_dir_all(&p).unwrap();
        } else {
            fs::remove_file(&p).unwrap();
        }
    }
    let out = within60(h.run(&o, Flow::Pull)).await.expect("pull");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    common::assert_trees_equal(&dst, &src, &o.preserve);
}

/// A listed name Windows cannot hold (`a:b`, sent by a crafted listing)
/// fails that entry with the rule's message; the other files arrive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_windows_cannot_hold_fails_that_entry_only() {
    let h = Harness::new().await;
    fs::write(h.local.path().join("a"), b"a").unwrap();
    fs::write(h.local.path().join("z"), b"z").unwrap();
    let mut local = h.local_side();
    local.hooks.inject_listing = Some(Arc::new(|e: &FileEntry| {
        if e.path == b"a" {
            vec![FileEntry {
                path: b"a:b".to_vec(),
                ..e.clone()
            }]
        } else {
            Vec::new()
        }
    }));
    let out = within60(h.run_side(&archive_opts(), Flow::Push, local))
        .await
        .expect("session");
    assert!(
        has_error(&out, "a:b", "holds a character Windows does not allow"),
        "{:?}",
        out.errors
    );
    assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
    assert_eq!(names(h.export.path()), ["a", "z"]);
}

/// `--delete` removes a junction and a directory symlink the source does
/// not have, not the directories they lead to or what is in them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_removes_links_not_what_they_point_at() {
    use irsync_engine::platform::testutil::{junction, symlink};
    let h = Harness::new().await;
    let outside = tempfile::tempdir().unwrap();
    for d in ["by_junction", "by_symlink"] {
        fs::create_dir(outside.path().join(d)).unwrap();
        fs::write(outside.path().join(d).join("keep"), b"keep").unwrap();
    }
    fs::write(h.local.path().join("f"), b"f").unwrap();
    junction(
        &outside.path().join("by_junction"),
        &h.export.path().join("j"),
    )
    .unwrap();
    let with_symlink = common::symlinks_available();
    if !with_symlink {
        eprintln!("skipping: the directory symlink half (this process may not make symlinks)");
    }
    if with_symlink {
        symlink(
            &outside.path().join("by_symlink"),
            &h.export.path().join("s"),
        )
        .unwrap();
    }
    let out = within60(h.run(&opts(&["--delete"]), Flow::Push))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(names(h.export.path()), ["f"]);
    for d in ["by_junction", "by_symlink"] {
        assert_eq!(
            fs::read(outside.path().join(d).join("keep")).unwrap(),
            b"keep",
            "{d}"
        );
    }
}

/// A root given relative, with `/` and with `..` works; at the top of a
/// drive (a `subst` of a temporary directory) `System Volume Information`
/// and `$RECYCLE.BIN` are neither walked, warned about nor deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn roots() {
    let h = Harness::new().await;
    let base = tempfile::tempdir().unwrap();
    fs::create_dir(base.path().join("tree")).unwrap();
    fs::write(base.path().join("tree").join("f"), b"f").unwrap();
    fs::write(h.export.path().join("g"), b"g").unwrap();
    // Each test runs in a process of its own (nextest), so the working
    // directory is this test's to set; put back however the test ends.
    struct Cwd(std::path::PathBuf);
    impl Drop for Cwd {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }
    let cwd = Cwd(std::env::current_dir().unwrap());
    std::env::set_current_dir(base.path()).unwrap();
    let slashed = format!("{}/tree", base.path().display()).replace('\\', "/");
    for root in [
        std::path::PathBuf::from("tree"),
        std::path::PathBuf::from(&slashed),
        std::path::PathBuf::from("tree").join("..").join("tree"),
    ] {
        let local = Harness::side_for(&root, h.client_state.path());
        let out = within60(h.run_side(&archive_opts(), Flow::Push, local))
            .await
            .unwrap_or_else(|e| panic!("{}: {e:#}", root.display()));
        assert!(
            out.errors.is_empty(),
            "{}: {:?}",
            root.display(),
            out.errors
        );
        assert_eq!(fs::read(h.export.path().join("f")).unwrap(), b"f");
        let local = Harness::side_for(&root, h.client_state.path());
        let out = within60(h.run_side(&archive_opts(), Flow::Pull, local))
            .await
            .unwrap_or_else(|e| panic!("{}: {e:#}", root.display()));
        assert!(
            out.errors.is_empty(),
            "{}: {:?}",
            root.display(),
            out.errors
        );
        assert_eq!(fs::read(base.path().join("tree").join("g")).unwrap(), b"g");
        fs::remove_file(base.path().join("tree").join("g")).unwrap();
        fs::remove_file(h.export.path().join("f")).unwrap();
    }
    drop(cwd);

    // The top of a drive.
    let backing = tempfile::tempdir().unwrap();
    for d in ["System Volume Information", "$RECYCLE.BIN"] {
        fs::create_dir(backing.path().join(d)).unwrap();
        fs::write(backing.path().join(d).join("inside"), b"system").unwrap();
    }
    fs::write(backing.path().join("top"), b"top").unwrap();
    let Some(drive) = common::subst_of(backing.path()) else {
        eprintln!("skipping: no free drive letter takes a subst");
        return;
    };
    let top = std::path::PathBuf::from(format!(r"{}:\", drive.0));
    fs::remove_file(h.export.path().join("g")).unwrap();
    // As a source: only `top` is sent.
    let local = Harness::side_for(&top, h.client_state.path());
    let out = within60(h.run_side(&archive_opts(), Flow::Push, local))
        .await
        .expect("push from a drive top");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(names(h.export.path()), ["top"]);
    // As a destination with --delete: they stay, untouched.
    fs::remove_file(backing.path().join("top")).unwrap();
    let local = Harness::side_for(&top, h.client_state.path());
    let out = within60(h.run_side(&opts(&["--delete"]), Flow::Pull, local))
        .await
        .expect("pull to a drive top");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert!(out.deleted.is_empty(), "{:?}", out.deleted);
    drop(drive);
    assert_eq!(
        names(backing.path()),
        ["$RECYCLE.BIN", "System Volume Information", "top"]
    );
    for d in ["System Volume Information", "$RECYCLE.BIN"] {
        assert_eq!(
            fs::read(backing.path().join(d).join("inside")).unwrap(),
            b"system"
        );
    }
}

/// A source that is not the top of a volume can hold the two names the
/// system keeps there (a copy of a Windows drive does). Pulled to the top
/// of a drive (a `subst` of a temporary directory), they are left out:
/// nothing is written into the ones there, on the first run or the next,
/// and the rest of the tree arrives without an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drive_top_takes_no_system_folder_from_the_peer() {
    let h = Harness::new().await;
    let kept = ["System Volume Information", "$RECYCLE.BIN", "$Recycle.Bin"];
    let backing = tempfile::tempdir().unwrap();
    for d in &kept[..2] {
        fs::create_dir(backing.path().join(d)).unwrap();
        fs::write(backing.path().join(d).join("inside"), b"system").unwrap();
    }
    // The export is a folder, so its walk lists them like any other name.
    for d in &kept[..2] {
        fs::create_dir_all(h.export.path().join(d).join("sub")).unwrap();
        fs::write(h.export.path().join(d).join("new"), b"peer").unwrap();
        fs::write(h.export.path().join(d).join("inside"), b"peer").unwrap();
        fs::write(h.export.path().join(d).join("sub").join("f"), b"peer").unwrap();
    }
    // Below the top the names are ordinary.
    fs::create_dir_all(h.export.path().join("d").join("$RECYCLE.BIN")).unwrap();
    fs::write(
        h.export.path().join("d").join("$RECYCLE.BIN").join("f"),
        b"f",
    )
    .unwrap();
    fs::write(h.export.path().join("top"), b"top").unwrap();
    let Some(drive) = common::subst_of(backing.path()) else {
        eprintln!("skipping: no free drive letter takes a subst");
        return;
    };
    let top = std::path::PathBuf::from(format!(r"{}:\", drive.0));
    for run in 1..=2 {
        let local = Harness::side_for(&top, h.client_state.path());
        let out = within60(h.run_side(&opts(&["--delete"]), Flow::Pull, local))
            .await
            .expect("pull to a drive top");
        assert!(out.errors.is_empty(), "run {run}: {:?}", out.errors);
        assert!(out.deleted.is_empty(), "run {run}: {:?}", out.deleted);
        assert_eq!(
            names(backing.path()),
            ["$RECYCLE.BIN", "System Volume Information", "d", "top"],
            "run {run}"
        );
        for d in &kept[..2] {
            assert_eq!(names(&backing.path().join(d)), ["inside"], "run {run}: {d}");
            assert_eq!(
                fs::read(backing.path().join(d).join("inside")).unwrap(),
                b"system",
                "run {run}: {d}"
            );
        }
        assert_eq!(
            fs::read(backing.path().join("d").join("$RECYCLE.BIN").join("f")).unwrap(),
            b"f"
        );
        // The same under another case, as NTFS takes it for the same name.
        fs::rename(h.export.path().join(kept[1]), h.export.path().join(kept[2])).unwrap();
    }
    drop(drive);
}

/// A junction in the source (a reparse point other than a symlink) is not
/// followed and not sent; one warning gives the count, and the session
/// ends well.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reparse_points_other_than_symlinks_are_skipped_in_a_source() {
    use irsync_engine::platform::testutil::junction;
    let h = Harness::new().await;
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("inside"), b"outside").unwrap();
    fs::write(h.local.path().join("f"), b"f").unwrap();
    junction(outside.path(), &h.local.path().join("j")).unwrap();
    let out = within60(h.run(&archive_opts(), Flow::Push))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.exit_code(), 0);
    assert_eq!(
        out.warnings,
        ["skipped 1 link of a kind irsync does not copy"]
    );
    assert_eq!(names(h.export.path()), ["f"]);
}

/// A directory with a reparse point that is no link (a cloud folder, a
/// ProjFS folder) is a directory to std, so the walk would go down into
/// it. It is skipped and counted like a junction: no gap in the listing,
/// no error, and `--delete` still runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_directory_with_a_reparse_point_that_is_no_link_is_skipped_in_a_source() {
    use irsync_engine::platform::testutil::foreign_reparse_dir;
    let h = Harness::new().await;
    fs::write(h.local.path().join("f"), b"f").unwrap();
    fs::write(h.export.path().join("stale"), b"s").unwrap();
    foreign_reparse_dir(&h.local.path().join("cloud")).unwrap();
    assert!(
        fs::symlink_metadata(h.local.path().join("cloud"))
            .unwrap()
            .is_dir(),
        "std must call it a directory, or the walk never tries to enter it"
    );
    let mut opts = archive_opts();
    opts.delete = irsync_engine::options::DeleteMode::During;
    let out = within60(h.run(&opts, Flow::Push)).await.expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.exit_code(), 0);
    assert_eq!(
        out.warnings,
        ["skipped 1 link of a kind irsync does not copy"]
    );
    assert_eq!(names(h.export.path()), ["f"]);
}

/// The same junction in a daemon's export, pulled: the daemon's walk
/// leaves it out, and its count reaches the client's outcome.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_junction_a_daemon_leaves_out_is_reported_to_the_client() {
    use irsync_engine::platform::testutil::junction;
    let h = Harness::new().await;
    let outside = tempfile::tempdir().unwrap();
    fs::write(h.export.path().join("f"), b"f").unwrap();
    junction(outside.path(), &h.export.path().join("j")).unwrap();
    let out = within60(h.run(&archive_opts(), Flow::Pull))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.warnings,
        ["skipped 1 link of a kind irsync does not copy"]
    );
    assert_eq!(names(h.local.path()), ["f"]);
}

/// Through the binary: a pull from a daemon whose export holds a junction
/// prints the daemon's warning once on the client's stderr, and `-q`
/// leaves it out. The exit status stays 0.
#[test]
fn the_client_prints_a_daemons_warning_once_and_q_leaves_it_out() {
    use irsync_engine::platform::testutil::junction;
    let dir = tempfile::tempdir().unwrap();
    let (server, client) = (dir.path().join("server"), dir.path().join("client"));
    let (export, outside, work) = (
        dir.path().join("export"),
        dir.path().join("outside"),
        dir.path().join("work"),
    );
    for d in [&server, &client, &export, &outside, &work] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(export.join("f"), b"f").unwrap();
    junction(&outside, &export.join("j")).unwrap();
    let daemon = common::spawn_daemon_binary(&server);
    let ok = |home: &Path, args: &[&str]| {
        let o = common::irsync_bin(home, args);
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
        &["export", "add", &format!("m:{}", export.display())],
    );
    ok(&server, &["grant", "add", "m", &client_id]);
    let address = format!("127.0.0.1:{}", daemon.listen.port());
    let remote = format!("{}:m/", daemon.id);
    let warning = "irsync: warning: skipped 1 link of a kind irsync does not copy";
    for (quiet, dest) in [(false, "a"), (true, "b")] {
        let dest = work.join(dest);
        let dest = format!("{}/", dest.display());
        let mut args = vec!["--address", &address, "-a"];
        if quiet {
            args.push("-q");
        }
        args.extend([remote.as_str(), dest.as_str()]);
        let o = common::irsync_bin(&client, &args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{err}");
        let times = err.lines().filter(|l| *l == warning).count();
        assert_eq!(times, usize::from(!quiet), "-q {quiet}: {err}");
    }
    drop(daemon);
}

/// Windows to Windows: a link to a file arrives as a file symlink, a link
/// to a directory as a directory symlink, each with its target.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_symlink_and_a_directory_symlink_arrive_as_such() {
    use irsync_engine::platform::testutil::symlink;
    if !common::symlinks_available() {
        return;
    }
    let h = Harness::new().await;
    let src = h.local.path();
    fs::create_dir(src.join("d")).unwrap();
    fs::write(src.join("d").join("in"), b"in").unwrap();
    fs::write(src.join("f.txt"), b"f").unwrap();
    symlink(Path::new("d"), &src.join("dl")).unwrap();
    symlink(Path::new("f.txt"), &src.join("fl")).unwrap();
    let out = within60(h.run(&archive_opts(), Flow::Push))
        .await
        .expect("session");
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let dst = h.export.path();
    let is_dir = |n: &str| common::symlink_is_dir(&dst.join(n));
    assert_eq!(is_dir("dl"), Some(true), "dl is not a directory symlink");
    assert_eq!(is_dir("fl"), Some(false), "fl is not a file symlink");
    assert_eq!(fs::read(dst.join("dl").join("in")).unwrap(), b"in");
    assert_eq!(fs::read(dst.join("fl")).unwrap(), b"f");
}

/// A directory link to a network path, the same at the destination as in
/// the source: the target is one irsync never looks at, so the link is up
/// to date and left alone, with no error, on every run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_up_to_date_link_to_a_network_path_is_left_alone() {
    use irsync_engine::platform::{Dir, LinkKind};
    if !common::symlinks_available() {
        return;
    }
    let h = Harness::new().await;
    let target = br"\\server\share\x";
    for root in [h.local.path(), h.export.path()] {
        Dir::open_root(root)
            .unwrap()
            .symlink(b"a", target, LinkKind::Dir)
            .unwrap();
    }
    // No times: the two links differ in nothing else.
    for run in 0..2 {
        let out = within60(h.run(&opts_without_a("-rl"), Flow::Push))
            .await
            .expect("session");
        assert!(out.errors.is_empty(), "run {run}: {:?}", out.errors);
    }
    let dst = Dir::open_root(h.export.path()).unwrap();
    assert_eq!(dst.read_link(b"a").unwrap(), target);
    assert_eq!(
        common::symlink_is_dir(&h.export.path().join("a")),
        Some(true)
    );
}

/// `irsync` with `flags` alone (no `-a`).
fn opts_without_a(flags: &str) -> SyncOptions {
    SyncOptions::from_args(&Args::try_parse_from(["irsync", flags, "src/", "host:m/"]).unwrap())
}

// ---------------------------------------------------------------------------
// The process: where its files go, what it refuses, how it stops.

/// `irsync ARGS` with `home`'s locations; stdout, failing the test with
/// stderr when the command fails.
fn bin_ok(home: &Path, args: &[&str]) -> String {
    let o = common::irsync_bin(home, args);
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap()
}

/// Every file below `dir` with its contents.
fn files_below(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(files_below(&p));
        } else {
            out.push((p.clone(), fs::read(&p).unwrap()));
        }
    }
    out.sort();
    out
}

/// `id add` makes the client key in `%USERPROFILE%\.irsync`, the default
/// `identity` says so, and an ssh key in `%USERPROFILE%\.ssh` is neither
/// used nor changed. Nothing is written beside the config.
#[test]
fn the_key_is_made_under_dot_irsync_and_dot_ssh_is_not_touched() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let ssh = home.join(".ssh");
    fs::create_dir_all(&ssh).unwrap();
    let ssh_key =
        irsync_engine::identity::generate_openssh(&ssh.join("id_ed25519"), "me@pc").unwrap();
    let before = files_below(&ssh);
    let key = std::path::absolute(home.join(".irsync").join("id_ed25519")).unwrap();
    // No key yet: none is made, and the ssh key does not stand in.
    let o = common::irsync_bin(&home, &["id", "show"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!key.exists());
    common::bin::add_client_key(&home);
    let o = common::irsync_bin(&home, &["id", "show"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(key.is_file() && key.with_extension("pub").is_file());
    let shown = String::from_utf8(o.stdout).unwrap();
    let id = irsync_engine::identity::parse_endpoint_id(shown.lines().last().unwrap()).unwrap();
    assert_ne!(id, ssh_key.public(), "the ssh key was used");
    assert_eq!(
        id,
        irsync_engine::identity::load_secret_key(&key, None)
            .unwrap()
            .public()
    );
    // The same key the next time; `.ssh` exactly as it was; no key beside
    // the config.
    assert_eq!(bin_ok(&home, &["id", "show"]), shown);
    assert_eq!(files_below(&ssh), before);
    assert!(!home
        .join(".config")
        .join("irsync")
        .join("id_ed25519")
        .exists());
    assert_eq!(
        bin_ok(&home, &["config", "get", "defaults.identity"]).trim(),
        r"~\.irsync\id_ed25519"
    );
    assert_eq!(common::bin::locations(&home).identity, Some(key));
}

/// `irsync pair`, `irsync update HOST` and `irsync ssh-setup` stop at once with a usage error
/// (exit 2) that says so, before they read or write anything.
#[test]
fn ssh_commands_are_refused() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let client = iroh::SecretKey::from_bytes(&[7; 32]).public().to_string();
    for (args, what) in [
        (vec!["pair", "box"], "ssh onboarding"),
        (vec!["pair", "me@box.example"], "ssh onboarding"),
        (vec!["update", "box"], "updating a server over ssh"),
        (
            vec!["ssh-setup", "--client", &client, "--client-name-hex", "6c"],
            "ssh setup",
        ),
    ] {
        let o = common::irsync_bin(&home, &args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&o.stderr),
            format!("irsync: {what} is not available on Windows yet\n"),
            "{args:?}"
        );
        assert!(o.stdout.is_empty(), "{args:?}");
        assert!(!home.exists(), "{args:?} wrote below the home");
    }
}

/// Waits up to 10 s for `child` to end.
fn wait_up_to_10s(child: &mut std::process::Child) -> std::process::ExitStatus {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the daemon did not stop within 10 s"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Ctrl-Break, sent to the daemon's console as pressing it does, stops the
/// daemon through its clean shutdown: exit 0 and the lock released, as
/// SIGTERM does on Unix (`daemon_lock.rs`), and `daemon.addr` removed
/// (`daemon_addr.rs`).
#[test]
fn ctrl_break_stops_a_daemon_cleanly() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("xdg").join("irsync");
    let mut d = common::spawn_daemon_binary_with(home.path(), |cmd| {
        common::bin::new_process_group(cmd);
    });
    assert!(irsync_daemon::daemon_lock::probe(&state).is_some());
    let addr =
        irsync_daemon::daemon_addr::wait_for(&state, d.pid(), false, Duration::from_secs(10));
    assert!(addr.is_some(), "daemon wrote no address");
    // No console to share is a fact about the machine (a detached test
    // run), not a missing right, so the test skips even with `CI` set.
    match common::bin::send_ctrl_break(d.pid()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
            eprintln!("skipping: no console to send Ctrl-Break through: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    }
    let status = wait_up_to_10s(&mut d.guard.0);
    // Exit 0, not the code of a process the console event ended.
    assert!(status.success(), "daemon exit status: {status:?}");
    assert!(irsync_daemon::daemon_lock::probe(&state).is_none());
    assert_eq!(irsync_daemon::daemon_addr::read(&state), None);
}

/// A daemon started as setup starts one in the background, with a console
/// of its own that no window shows, stops through its stop event as
/// cleanly as Ctrl-Break stops one: exit 0, the lock released and
/// `daemon.addr` removed.
#[test]
fn the_stop_event_stops_a_background_daemon_cleanly() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("xdg").join("irsync");
    let mut d = common::spawn_daemon_binary_with(home.path(), |cmd| {
        irsync_engine::platform::daemonize::new_session(cmd);
    });
    let addr =
        irsync_daemon::daemon_addr::wait_for(&state, d.pid(), false, Duration::from_secs(10));
    assert!(addr.is_some(), "daemon wrote no address");
    irsync_engine::platform::daemonize::send_stop(d.pid()).unwrap();
    let status = wait_up_to_10s(&mut d.guard.0);
    assert!(status.success(), "daemon exit status: {status:?}");
    assert!(irsync_daemon::daemon_lock::probe(&state).is_none());
    assert_eq!(irsync_daemon::daemon_addr::read(&state), None);
}

/// Stops the daemon `pid` when dropped, in case a test fails while a
/// daemon it did not start itself still runs.
struct StopOnDrop(Option<u32>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = irsync_engine::platform::daemonize::send_stop(pid);
        }
    }
}

/// `irsync setup --no-service` starts the daemon in the background, and
/// `setup --daemon=no` stops it again, cleanly (#1403).
#[test]
fn setup_without_a_service_starts_the_daemon_and_daemon_no_stops_it() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let state = home.join("xdg").join("irsync");
    let o = common::irsync_bin(
        &home,
        &[
            "setup",
            "--client=no",
            "--daemon=yes",
            "--yes",
            "--no-service",
        ],
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(err.contains("until you sign out"), "{err}");
    let pid = irsync_daemon::daemon_lock::probe(&state)
        .map(|i| i.pid)
        .filter(|&p| p != 0)
        .expect("the daemon holds the lock");
    let _guard = StopOnDrop(Some(pid));
    let o = common::irsync_bin(&home, &["setup", "--daemon=no", "--yes"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(irsync_daemon::daemon_lock::probe(&state).is_none(), "{err}");
    assert_eq!(irsync_daemon::daemon_addr::read(&state), None);
}

/// A pull killed in the middle of a file leaves its part file, which no
/// handle holds; the next run completes the file and leaves no part file.
#[test]
fn an_interrupted_sync_leaves_a_part_file_the_next_run_deals_with() {
    let dir = tempfile::tempdir().unwrap();
    let (server, client) = (dir.path().join("server"), dir.path().join("client"));
    let (export, dest) = (dir.path().join("export"), dir.path().join("dest"));
    for d in [&server, &client, &export, &dest] {
        fs::create_dir_all(d).unwrap();
    }
    // 4 MiB in which no chunk repeats, sent at 1 MiB/s: about 4 s to kill
    // the pull in.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let data: Vec<u8> = (0..4 << 20)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    fs::write(export.join("big.bin"), &data).unwrap();
    let daemon = common::spawn_daemon_binary(&server);
    common::bin::add_client_key(&client);
    let client_id = bin_ok(&client, &["id", "show"])
        .lines()
        .last()
        .unwrap()
        .to_string();
    bin_ok(
        &server,
        &["export", "add", &format!("m:{}", export.display())],
    );
    bin_ok(&server, &["grant", "add", "m", &client_id]);
    let address = format!("127.0.0.1:{}", daemon.listen.port());
    let remote = format!("{}:m/", daemon.id);
    let to = format!("{}/", dest.display());
    let part = dest.join(".irsync.big.bin.part");
    let mut child = common::irsync_command(&client)
        .args(["--address", &address, "-a", "--bwlimit", "1M", &remote, &to])
        .state_home(client.join("xdg"))
        .env("IRSYNC_RSH", "false")
        .env_remove("IRSYNC_PASSPHRASE")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !part.metadata().is_ok_and(|m| m.len() > 0) {
        if let Some(s) = child.try_wait().unwrap() {
            panic!("the pull ended ({s:?}) before its part file had data");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no part file within 30 s"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(!dest.join("big.bin").exists(), "the file arrived whole");
    // Nothing holds it: it opens with no sharing at all.
    drop(common::open_sharing(&part, 0));
    let o = common::irsync_bin(&client, &["--address", &address, "-a", &remote, &to]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(fs::read(dest.join("big.bin")).unwrap(), data);
    assert_eq!(names(&dest), ["big.bin"]);
    drop(daemon);
}

/// A second daemon on the same state is refused while the first runs, and
/// starts once the first is gone, even when that one ended with no chance
/// to clean up (as when its console is closed).
#[test]
fn a_second_daemon_on_the_same_state_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("xdg").join("irsync");
    let mut first = common::spawn_daemon_binary(home.path());
    let o = common::irsync_bin(home.path(), &["daemon", "--listen", "127.0.0.1:0"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains(&format!("pid {}", first.pid())),
        "stderr: {err}"
    );
    // Ended at once (`TerminateProcess`): the system lets go of the lock.
    first.guard.0.kill().unwrap();
    first.guard.0.wait().unwrap();
    assert!(irsync_daemon::daemon_lock::probe(&state).is_none());
    let second = common::spawn_daemon_binary(home.path());
    assert_eq!(
        irsync_daemon::daemon_lock::probe(&state).map(|i| i.pid),
        Some(second.pid())
    );
}

/// Windows has no SIGHUP: a change to the `[daemon]` settings waits for a
/// restart. Here `debug_addr`, added while the daemon runs, opens no port
/// until the daemon starts again. No help text tells the user to send a
/// signal to reload.
#[test]
fn the_daemon_does_not_reload() {
    let home = tempfile::tempdir().unwrap();
    let config = home
        .path()
        .join(".config")
        .join("irsync")
        .join("irsync.toml");
    // The config ends in the `[daemon]` table.
    let add_debug_port = || {
        let mut text = fs::read_to_string(&config).unwrap();
        text.push_str("debug_addr = \"127.0.0.1:0\"\n");
        irsync_engine::fs::private::write(&config, text).unwrap();
    };
    let d = common::spawn_daemon_binary(home.path());
    add_debug_port();
    assert_eq!(d.next_line(Duration::from_secs(3)), None);
    let log = fs::read_to_string(&d.log).unwrap();
    assert!(!log.contains("reload"), "{log}");
    d.stop();
    // Started again (the start writes the config anew), it reads the change.
    let d = common::spawn_daemon_binary_with(home.path(), |_| add_debug_port());
    let line = d
        .next_line(Duration::from_secs(15))
        .expect("a debug port line");
    assert!(line.starts_with("debug port: 127.0.0.1:"), "{line}");
    drop(d);
    for args in [&["--help"][..], &["daemon", "--help"]] {
        let help = bin_ok(home.path(), args);
        assert!(!help.contains("SIGHUP"), "{args:?}: {help}");
        assert!(!help.contains("reload"), "{args:?}: {help}");
    }
}

/// `irsync setup` sets up the client role. The web admin panel cannot be
/// set up on Windows yet: asking for it is refused and makes nothing. (The
/// daemon as a Windows service: `tests/windows_service.rs`.)
#[test]
fn setup_makes_the_client_key_and_refuses_the_panel() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let o = common::irsync_bin(&home, &["setup", "--daemon=yes", "--panel=yes"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(
        err.contains("the panel cannot be set up on Windows yet"),
        "{err}"
    );
    assert!(!home.join(".irsync").join("id_ed25519").exists());
    let out = bin_ok(&home, &["setup", "--yes"]);
    assert!(home.join(".irsync").join("id_ed25519").is_file());
    assert!(out.starts_with("client "), "{out}");
}

/// `irsync update` runs the release's own PowerShell installer, once its
/// signature is checked, and hands it `--yes` as `-Yes`.
#[test]
fn update_runs_the_signed_powershell_installer() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    let rel = d.path().join("rel");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&rel).unwrap();
    let marker = d.path().join("ran.txt");
    let script = rel.join("irsync-installer.ps1");
    fs::write(
        &script,
        "[CmdletBinding()]\nparam([switch]$Yes)\n\
         [IO.File]::WriteAllText($env:UPDATE_MARKER, \"yes=$Yes\")\n\
         if ($env:UPDATE_FAILS) { throw 'stopped' }\n",
    )
    .unwrap();
    let url = |p: &Path| format!("file:///{}", p.display().to_string().replace('\\', "/"));
    let list = rel.join("releases.json");
    fs::write(&list, r#"[{"tag_name": "v99.0.0"}]"#).unwrap();
    let update = |key: &str, fails: bool| {
        signing::sign_both(&script, key, "irsync v99.0.0");
        let _ = fs::remove_file(&marker);
        let mut cmd = common::irsync_command(&home);
        // This irsync is not where the installer puts one, hence --force.
        cmd.args(["update", "--yes", "--force"])
            .env("IRSYNC_TEST_RELEASES_URL", url(&list))
            .env("IRSYNC_TEST_RELEASE_URL", url(&rel))
            .env("IRSYNC_TEST_RELEASE_KEYS", signing::keys_file(&rel))
            .env("UPDATE_MARKER", &marker);
        if fails {
            cmd.env("UPDATE_FAILS", "1");
        }
        let o = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        (o.status.code(), err)
    };
    let (code, err) = update("a", false);
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(fs::read_to_string(&marker).unwrap(), "yes=True", "{err}");
    assert!(err.contains("updated irsync here to 99.0.0"), "{err}");
    let (code, err) = update("a", true);
    assert_eq!(code, Some(1), "{err}");
    assert!(marker.exists() && !err.contains("updated irsync"), "{err}");
    let (code, err) = update("b", false);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("signature check"), "{err}");
    assert!(!marker.exists(), "an unsigned installer ran");
}
