#![allow(dead_code)]

use fileset::compare::{Field, Tier};
use fileset::engine::check::{check, CheckOpts};
use fileset::engine::update::{update, Mode, UpdateOpts};
use fileset::engine::{CommonOpts, Outcome};
use fileset::progress::NoProgress;
use fileset::store::{self, Backend, OpenMode, Store};
use std::fs::{File, FileTimes};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

/// A built-in exclude of this platform.
#[cfg(unix)]
pub const EXCLUDE: &str = ".Trashes";
#[cfg(windows)]
pub const EXCLUDE: &str = "$RECYCLE.BIN";
/// Another built-in exclude of this platform, one the system keeps unreadable.
#[cfg(unix)]
pub const UNREADABLE_EXCLUDE: &str = ".Spotlight-V100";
#[cfg(windows)]
pub const UNREADABLE_EXCLUDE: &str = "System Volume Information";

/// Creates a temp dir holding `spec` files (`"a/b.txt" => content`); parents are created.
pub fn tree(spec: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in spec {
        let p = dir.path().join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, content).unwrap();
    }
    dir
}

pub fn symlink(dir: &Path, name: &str, target: &str) {
    fileset::platform::testutil::symlink(Path::new(target), &dir.join(name)).unwrap();
}

/// Sets the permission bits of `path`. There are none on Windows.
#[cfg(unix)]
pub fn chmod(path: &Path, mode: u32) {
    fileset::platform::testutil::set_mode(path, mode);
}

pub fn set_mtime(path: &Path, sec: u64, nsec: u32) {
    let t = UNIX_EPOCH + Duration::new(sec, nsec);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(t))
        .unwrap();
}

/// Creates a FIFO at `path`; false where there are none (Windows).
pub fn mkfifo(path: &Path) -> bool {
    fileset::platform::testutil::mkfifo(path)
}

/// False when this user may not create symlinks here: a test that needs one returns.
pub fn symlinks_available(dir: &Path) -> bool {
    fileset::platform::testutil::symlinks_available(dir)
}

/// Options for `init` when `root` holds no manifest for `backend` yet, else for `update`;
/// mirrors what a user would type on a fresh tree versus a tracked one.
pub fn update_opts(
    root: &Path,
    backend: Backend,
    rehash: bool,
    fail_on_warnings: bool,
) -> UpdateOpts {
    let mode = if root.join(store_name(backend)).symlink_metadata().is_ok() {
        Mode::Update {
            rehash,
            force_xattr_reads: false,
        }
    } else {
        Mode::Init {
            backend: Some(backend),
        }
    };
    UpdateOpts {
        seal: Default::default(),
        common: CommonOpts {
            root: root.to_path_buf(),
            manifest: None,
            cross_mount_points: false,
            sort: true,
            jobs: 2,
            walk_threads: 4,
            fail_on_warnings,
            builtin_excludes: true,
            verbose: false,
        },
        mode,
        compact: true,
    }
}

/// Runs `update`; returns the outcome and captured stderr. Asserts nothing went to stdout.
pub fn run_update_opts(opts: &UpdateOpts) -> anyhow::Result<(Outcome, String)> {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let outcome = update(opts, &mut out, &mut err, &NoProgress)?;
    assert!(
        out.is_empty(),
        "update wrote to stdout: {}",
        String::from_utf8_lossy(&out)
    );
    Ok((outcome, String::from_utf8(err).unwrap()))
}

/// Runs `update`; returns the outcome, captured stdout and captured stderr.
pub fn run_update_out(opts: &UpdateOpts) -> anyhow::Result<(Outcome, String, String)> {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let outcome = update(opts, &mut out, &mut err, &NoProgress)?;
    Ok((
        outcome,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    ))
}

pub fn run_update(
    root: &Path,
    backend: Backend,
    rehash: bool,
    fail_on_warnings: bool,
) -> (Outcome, String) {
    run_update_opts(&update_opts(root, backend, rehash, fail_on_warnings)).unwrap()
}

pub fn check_opts(
    root: &Path,
    tier: Tier,
    ignore: &[Field],
    require: &[Field],
    fail_on_warnings: bool,
) -> CheckOpts {
    CheckOpts {
        seal: Default::default(),
        common: CommonOpts {
            root: root.to_path_buf(),
            manifest: None,
            cross_mount_points: false,
            sort: true,
            jobs: 2,
            walk_threads: 4,
            fail_on_warnings,
            builtin_excludes: true,
            verbose: false,
        },
        tier,
        ignore: ignore.to_vec(),
        require: require.to_vec(),
    }
}

/// Runs `check`; returns the outcome, captured stdout and captured stderr.
pub fn run_check_opts(opts: &CheckOpts) -> anyhow::Result<(Outcome, String, String)> {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let outcome = check(opts, &mut out, &mut err, &NoProgress)?;
    Ok((
        outcome,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    ))
}

pub fn run_check(
    root: &Path,
    tier: Tier,
    ignore: &[Field],
    require: &[Field],
    fail_on_warnings: bool,
) -> (Outcome, String, String) {
    run_check_opts(&check_opts(root, tier, ignore, require, fail_on_warnings)).unwrap()
}

/// Sets the mtime of a file or directory the caller owns, without needing write access.
pub fn set_mtime_ro(path: &Path, t: SystemTime) {
    fileset::platform::testutil::set_mtime(path, t);
}

pub fn store_name(backend: Backend) -> &'static str {
    backend.file_name()
}

pub fn open_ro(root: &Path, backend: Backend) -> Box<dyn Store> {
    store::open(&root.join(store_name(backend)), backend, OpenMode::ReadOnly).unwrap()
}

/// All keys of `store`, in store order.
pub fn keys(store: &dyn Store) -> Vec<String> {
    let mut keys = Vec::new();
    store
        .for_each(&mut |k, _| {
            keys.push(String::from_utf8(k.to_vec()).unwrap());
            Ok(())
        })
        .unwrap();
    keys
}
