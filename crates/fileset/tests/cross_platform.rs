//! `check` against a manifest made on the other platform: the tree is held to
//! what irsync makes of each entry between Unix and Windows, and no more.

mod common;

use common::*;
use fileset::compare::{Field, Tier};
use fileset::engine::Outcome;
use fileset::model::{Entry, Kind};
use fileset::platform::Platform;
use fileset::store::{self, Backend, OpenMode};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

const B: Backend = Backend::Sqlite;

/// The platform this test does not run on.
const OTHER: Platform = match Platform::CURRENT {
    Platform::Unix => Platform::Windows,
    Platform::Windows => Platform::Unix,
};

/// A time in steps of 100 ns, as irsync leaves it on either side of a copy.
const SEC: u64 = 1_700_000_000;
const NSEC: u32 = 123_456_700;

/// Gives every path in `rels` the time [`SEC`].[`NSEC`].
fn settle_times(root: &Path, rels: &[&str]) {
    for r in rels {
        set_mtime_ro(&root.join(r), UNIX_EPOCH + Duration::new(SEC, NSEC));
    }
}

/// Records `root`, then rewrites the manifest as the other platform would
/// have recorded the same tree, with `edit` applied to each entry.
fn record_as_other(root: &Path, mut edit: impl FnMut(&[u8], &mut Entry)) {
    run_update(root, B, false, false);
    let mut s = store::open(&root.join(store_name(B)), B, OpenMode::ReadWrite).unwrap();
    let mut items = Vec::new();
    s.for_each(&mut |p, e| {
        let mut e = e.clone();
        as_recorded_on_other(&mut e);
        edit(p, &mut e);
        items.push((p.to_vec(), e));
        Ok(())
    })
    .unwrap();
    s.put_batch(&items).unwrap();
    let mut m = s.meta().unwrap();
    m.platform = OTHER;
    s.set_meta(&m).unwrap();
    s.close().unwrap();
}

/// What the other platform records that this one does not see the same way.
fn as_recorded_on_other(e: &mut Entry) {
    match OTHER {
        // Windows has no modes, owners or xattrs, and its own link counts.
        Platform::Windows => {
            (e.mode, e.uid, e.gid, e.nlink) = (0, 0, 0, 7);
            e.xattrs.clear();
        }
        // Unix has them all, and a time finer than NTFS keeps.
        Platform::Unix => {
            (e.mode, e.uid, e.gid, e.nlink) = (0o640, 1000, 1000, 3);
            e.xattrs = vec![(b"user.x".to_vec(), b"v".to_vec())];
            if e.mtime.nsec == NSEC {
                e.mtime.nsec += 89;
            }
        }
    }
}

/// Adds `entries` to the manifest under `root` as they are.
fn add(root: &Path, entries: &[(&[u8], Entry)]) {
    let mut s = store::open(&root.join(store_name(B)), B, OpenMode::ReadWrite).unwrap();
    let items: Vec<_> = entries
        .iter()
        .map(|(p, e)| (p.to_vec(), e.clone()))
        .collect();
    s.put_batch(&items).unwrap();
    s.close().unwrap();
}

fn stored(root: &Path, rel: &[u8]) -> Entry {
    open_ro(root, B).get(rel).unwrap().unwrap()
}

fn check_with(root: &Path, require: &[Field]) -> (Outcome, String, String) {
    run_check_opts(&check_opts(root, Tier::Default, &[], require, false)).unwrap()
}

#[test]
fn a_copy_from_the_other_platform_is_clean() {
    let dir = tree(&[("f", "content"), ("d/g", "more")]);
    settle_times(dir.path(), &["f", "d/g", "d"]);
    record_as_other(dir.path(), |_, _| {});
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Clean, "{out}{err}");
    assert_eq!(out, "");
    assert!(err.trim_end().ends_with(" notpossible=0"), "{err}");
}

#[test]
fn a_changed_file_is_still_found() {
    let dir = tree(&[("f", "content"), ("d/g", "more")]);
    settle_times(dir.path(), &["f", "d/g", "d"]);
    record_as_other(dir.path(), |_, _| {});
    std::fs::write(dir.path().join("f"), "CONTENT").unwrap();
    settle_times(dir.path(), &["f"]);
    let (outcome, out, _) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Differences);
    assert!(out.starts_with("CHG f blake3="), "{out}");
    assert_eq!(out.lines().count(), 1, "{out}");
}

#[test]
fn a_relative_symlink_target_is_compared_as_irsync_writes_it() {
    let dir = tree(&[("d/g", "x")]);
    if !symlinks_available(dir.path()) {
        eprintln!("skipping: this user may not create symlinks");
        return;
    }
    symlink(dir.path(), "l", if cfg!(windows) { "d\\g" } else { "d/g" });
    settle_times(dir.path(), &["d/g", "d"]);
    let there: &[u8] = if cfg!(windows) { b"d/g" } else { b"d\\g" };
    // The other side's size for a symlink: its target's length on Unix, 0 on Windows.
    let size = if cfg!(windows) { there.len() as u64 } else { 0 };
    record_as_other(dir.path(), |p, e| {
        if p == b"l" {
            e.target = Some(there.to_vec());
            e.size = size;
        }
    });
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Clean, "{out}{err}");

    let mut e = stored(dir.path(), b"l");
    e.target = Some(if cfg!(windows) {
        b"d/x".to_vec()
    } else {
        b"d\\x".to_vec()
    });
    add(dir.path(), &[(b"l", e)]);
    let (outcome, out, _) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Differences);
    assert!(out.starts_with("CHG l target="), "{out}");
}

#[test]
fn an_absolute_symlink_target_is_kept_as_it_is() {
    let dir = tree(&[("g", "x")]);
    if !symlinks_available(dir.path()) {
        eprintln!("skipping: this user may not create symlinks");
        return;
    }
    let abs = if cfg!(windows) {
        "C:\\nowhere\\x"
    } else {
        "/nowhere/x"
    };
    symlink(dir.path(), "l", abs);
    settle_times(dir.path(), &["g"]);
    record_as_other(dir.path(), |p, e| {
        if p == b"l" {
            e.size = if cfg!(windows) { abs.len() as u64 } else { 0 };
        }
    });
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Clean, "{out}{err}");
}

#[test]
fn require_mode_still_compares_mode() {
    let dir = tree(&[("f", "content")]);
    settle_times(dir.path(), &["f"]);
    record_as_other(dir.path(), |p, e| {
        if p == b"f" {
            e.mode ^= 0o7;
        }
    });
    let (outcome, out, _) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Clean, "{out}");
    let (outcome, out, _) = check_with(dir.path(), &[Field::Mode]);
    assert_eq!(outcome, Outcome::Differences);
    assert!(out.contains("CHG f mode="), "{out}");
}

#[test]
fn same_platform_summary_is_unchanged() {
    let dir = tree(&[("f", "content")]);
    run_update(dir.path(), B, false, false);
    let (outcome, _, err) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Clean, "{err}");
    assert!(!err.contains("notpossible"), "{err}");
}

/// An `other` entry (on Windows a junction or another reparse point that is not
/// a symlink) for a path with nothing on disk, as an irsync copy leaves it.
fn other_entry(root: &Path) -> Entry {
    let mut e = stored(root, b"f");
    (e.kind, e.size, e.blake3) = (Kind::Other, 0, None);
    e
}

#[test]
fn a_missing_other_entry_is_not_possible_here() {
    let dir = tree(&[("f", "content")]);
    run_update(dir.path(), B, false, false);
    add(dir.path(), &[(b"j", other_entry(dir.path()))]);
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(out, "NOP j kind=other\n");
    assert_eq!(outcome, Outcome::Clean, "{err}");
    assert!(err.trim_end().ends_with(" notpossible=1"), "{err}");
}

#[test]
fn a_missing_other_entry_from_the_other_platform_is_not_possible_here() {
    let dir = tree(&[("f", "content")]);
    settle_times(dir.path(), &["f"]);
    record_as_other(dir.path(), |_, _| {});
    add(dir.path(), &[(b"j", other_entry(dir.path()))]);
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(out, "NOP j kind=other\n");
    assert_eq!(outcome, Outcome::Clean, "{err}");
    assert!(err.trim_end().ends_with(" notpossible=1"), "{err}");
}

/// An entry of `kind` as Unix records it.
#[cfg(windows)]
fn unix_entry(kind: Kind) -> Entry {
    Entry {
        kind,
        mode: 0o644,
        uid: 1000,
        gid: 1000,
        size: 0,
        nlink: 1,
        ino: 99,
        dev: 1,
        rdev: 0,
        mtime: fileset::model::Timespec {
            sec: SEC as i64,
            nsec: NSEC,
        },
        ctime: fileset::model::Timespec {
            sec: SEC as i64,
            nsec: NSEC,
        },
        blake3: None,
        target: None,
        xattrs: vec![],
        flags: fileset::model::Flags::default(),
        generation: 1,
    }
}

#[cfg(windows)]
#[test]
fn a_fifo_from_unix_is_not_possible_here() {
    let dir = tree(&[("f", "content")]);
    settle_times(dir.path(), &["f"]);
    record_as_other(dir.path(), |_, _| {});
    add(
        dir.path(),
        &[
            (b"p", unix_entry(Kind::Fifo)),
            (b"dev", unix_entry(Kind::CharDev)),
        ],
    );
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(out, "NOP dev kind=chardev\nNOP p kind=fifo\n");
    assert_eq!(outcome, Outcome::Clean, "{err}");
    assert!(err.trim_end().ends_with(" notpossible=2"), "{err}");
}

#[cfg(windows)]
#[test]
fn a_rooted_unix_symlink_as_irsync_makes_it_is_clean() {
    let dir = tree(&[("g", "x")]);
    if !symlinks_available(dir.path()) {
        eprintln!("skipping: this user may not create symlinks");
        return;
    }
    // irsync writes /nowhere/x as given in the print name; Windows follows \nowhere\x.
    if let Err(e) = fileset::platform::testutil::symlink_as_irsync(
        &dir.path().join("l"),
        "\\nowhere\\x",
        "/nowhere/x",
    ) {
        assert!(
            std::env::var_os("CI").is_none(),
            "cannot make the link: {e}"
        );
        eprintln!("skipping: cannot make the link as irsync does: {e}");
        return;
    }
    settle_times(dir.path(), &["g"]);
    record_as_other(dir.path(), |p, e| {
        if p == b"l" {
            e.size = b"/nowhere/x".len() as u64;
        }
    });
    assert_eq!(
        stored(dir.path(), b"l").target.as_deref(),
        Some(&b"/nowhere/x"[..])
    );
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Clean, "{out}{err}");
}

#[cfg(windows)]
#[test]
fn a_fifo_that_clashes_by_case_is_not_possible_here() {
    let dir = tree(&[("P", "content")]);
    settle_times(dir.path(), &["P"]);
    record_as_other(dir.path(), |_, _| {});
    add(dir.path(), &[(b"p", unix_entry(Kind::Fifo))]);
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(out, "NOP p kind=fifo\n");
    assert_eq!(outcome, Outcome::Clean, "{err}");
}

#[cfg(windows)]
#[test]
fn a_case_only_clash_is_deleted() {
    let dir = tree(&[("readme", "content")]);
    settle_times(dir.path(), &["readme"]);
    record_as_other(dir.path(), |_, _| {});
    let mut other = stored(dir.path(), b"readme");
    other.ino += 1;
    add(dir.path(), &[(b"README", other)]);
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(out, "DEL README\n");
    assert_eq!(outcome, Outcome::Differences, "{err}");
}

#[cfg(windows)]
#[test]
fn a_directory_case_clash_takes_its_contents() {
    let dir = tree(&[("docs/a", "content")]);
    settle_times(dir.path(), &["docs/a", "docs"]);
    record_as_other(dir.path(), |_, _| {});
    let d = stored(dir.path(), b"docs");
    let a = stored(dir.path(), b"docs/a");
    add(dir.path(), &[(b"Docs", d), (b"Docs/a", a)]);
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(out, "DEL Docs\nDEL Docs/a\n");
    assert_eq!(outcome, Outcome::Differences, "{err}");
}

#[cfg(windows)]
#[test]
fn a_name_windows_cannot_hold_is_deleted() {
    let dir = tree(&[("f", "content")]);
    settle_times(dir.path(), &["f"]);
    record_as_other(dir.path(), |_, _| {});
    add(
        dir.path(),
        &[
            (b"a:b", unix_entry(Kind::File)),
            (b"a\\b", unix_entry(Kind::File)),
            (b"d:x", unix_entry(Kind::Dir)),
            (b"d:x/f", unix_entry(Kind::File)),
        ],
    );
    let (outcome, out, err) = check_with(dir.path(), &[]);
    assert_eq!(outcome, Outcome::Differences, "{err}");
    assert_eq!(out, "DEL a:b\nDEL a\\\\b\nDEL d:x\nDEL d:x/f\n");
    assert!(err.trim_end().ends_with(" notpossible=0"), "{err}");
}
