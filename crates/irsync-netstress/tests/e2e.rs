//! End-to-end: the built rig against fault builds of `irsync`, `filegen`
//! and `fileset`. The dead zones are real time, so these take about a minute
//! and are ignored by default; `-- --include-ignored` runs them. The rig is
//! stopped with SIGINT (Ctrl-Break on Windows), and stub tools are shell
//! scripts (`.cmd` files on Windows).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use irsync_stress::process;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_irsync-netstress"))
}

/// The workspace root: two levels above this crate. `None`, with a
/// `skipping:` line, for a copy of the crate from crates.io, which has no
/// workspace to build the fault binaries from. Panics instead when `CI` is
/// set.
fn workspace() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if root.join("crates/irsync-netstress/Cargo.toml").is_file() {
        return Some(root.canonicalize().unwrap());
    }
    let why = "this crate is not in irsync's repository";
    assert!(std::env::var_os("CI").is_none(), "CI is set, but {why}");
    eprintln!("skipping: {why}");
    None
}

/// Builds the fault binaries once per test binary and returns their
/// directory, `target/netsim/debug` (`target/netsim/<triple>/debug` when
/// `CARGO_BUILD_TARGET` is set, as the release test gate does for musl).
///
/// `IRSYNC_NETSIM_BIN_DIR` names a directory that already holds netsim
/// builds of the three programs, and skips the build. `tools/ci.sh check`
/// sets it to its own test build, which `--all-features` makes a netsim
/// build: a second build of the workspace into `target/netsim` cost
/// minutes on Windows and filled the CI caches (#1073).
///
/// `None` without a workspace to build them from.
fn netsim_bin_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("IRSYNC_NETSIM_BIN_DIR").filter(|d| !d.is_empty()) {
            return Some(PathBuf::from(dir));
        }
        let ws = workspace()?;
        let target = ws.join("target/netsim");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--workspace", "--features", "netsim"])
            .arg("--target-dir")
            .arg(&target)
            .current_dir(&ws)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "fault build failed: {status}");
        // The nested build reads `CARGO_BUILD_TARGET` itself; follow it here.
        Some(match std::env::var("CARGO_BUILD_TARGET") {
            Ok(triple) if !triple.is_empty() => target.join(triple).join("debug"),
            _ => target.join("debug"),
        })
    })
    .as_deref()
}

/// A running rig. If a test panics before it has exited, dropping it
/// interrupts it (so the rig stops its daemon), waits up to 10 s, then
/// kills it.
struct Rig(Child);

impl Drop for Rig {
    fn drop(&mut self) {
        process::stop(&mut self.0, Duration::from_secs(10));
    }
}

/// Like `Command::output`, but panics (stopping the rig) if it has not
/// exited within `timeout`.
fn output_within(mut cmd: Command, timeout: Duration) -> Output {
    // In a process group of its own, so an interrupt reaches the rig alone;
    // on Windows sharing this process's console (made first where there is
    // none) to send Ctrl-Break through.
    #[cfg(windows)]
    irsync_stress::sys::ensure_console().unwrap();
    let mut h = Rig(process::spawn(
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap());
    let read_all = |mut r: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    };
    let stdout = read_all(Box::new(h.0.stdout.take().unwrap()));
    let stderr = read_all(Box::new(h.0.stderr.take().unwrap()));
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = h.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "rig still running after {timeout:?}"
        );
        thread::sleep(Duration::from_millis(50));
    };
    Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}

fn show(o: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Runs the rig with the given tools, `--seed 7`, `args`, then `root`.
fn run_with_tools(
    irsync: &Path,
    filegen: &Path,
    fileset: &Path,
    root: &Path,
    args: &[&str],
) -> Output {
    let mut cmd = Command::new(bin());
    cmd.arg("--irsync")
        .arg(irsync)
        .arg("--filegen")
        .arg(filegen)
        .arg("--fileset")
        .arg(fileset)
        .args(["--seed", "7"])
        .args(args)
        .arg(root)
        .env_remove("IRSYNC_PASSPHRASE");
    output_within(cmd, Duration::from_secs(300))
}

/// Runs the rig against the fault build; the root is `<tempdir>/run`, and
/// the temp dir is returned with it. With `IRSYNC_NETSTRESS_KEEP_FAILED` set
/// to a folder, the temp dir is made there and kept when the test fails, so
/// CI can upload the run's logs (#678). `None` where there is no fault build:
/// the test then returns.
fn run_rig(args: &[&str]) -> Option<(Output, RunRoot)> {
    let bins = netsim_bin_dir()?;
    let fault_tool = |name: &str| bins.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let keep = std::env::var_os("IRSYNC_NETSTRESS_KEEP_FAILED").filter(|v| !v.is_empty());
    let t = match &keep {
        Some(dir) => {
            std::fs::create_dir_all(dir).unwrap();
            // The test's name, as the test harness names its thread.
            let name = thread::current().name().unwrap_or("netstress").to_owned();
            tempfile::Builder::new()
                .prefix(&format!("{}-", name.replace("::", "-")))
                .tempdir_in(dir)
                .unwrap()
        }
        None => tempfile::tempdir().unwrap(),
    };
    // Held before the run, so a rig that times out keeps its folder too.
    let root = RunRoot {
        root: t.path().join("run"),
        t: Some(t),
        keep_on_failure: keep.is_some(),
    };
    let o = run_with_tools(
        &fault_tool("irsync"),
        &fault_tool("filegen"),
        &fault_tool("fileset"),
        root.path(),
        args,
    );
    Some((o, root))
}

/// The run root and the temp dir holding it, which is deleted when this is
/// dropped unless the test is failing and `keep_on_failure` is set.
struct RunRoot {
    t: Option<tempfile::TempDir>,
    root: PathBuf,
    keep_on_failure: bool,
}

impl Drop for RunRoot {
    fn drop(&mut self) {
        if self.keep_on_failure && thread::panicking() {
            if let Some(t) = self.t.take() {
                eprintln!("kept the run folder: {}", t.keep().display());
            }
        }
    }
}

impl RunRoot {
    fn path(&self) -> &Path {
        &self.root
    }
}

/// Writes a stub `name` into `dir` that prints `line` and exits 0, and
/// returns its path: a shell script on Unix, `name.cmd` on Windows.
fn stub(dir: &Path, name: &str, line: &str) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    #[cfg(windows)]
    {
        let p = dir.join(format!("{name}.cmd"));
        std::fs::write(&p, format!("@echo off\r\necho {line}\r\n")).unwrap();
        p
    }
}

/// Runs the rig with `irsync` as the irsync binary and stub filegen and
/// fileset; the root is `<tempdir>/run`, which must not get created.
fn run_rig_with_irsync(irsync: &Path, args: &[&str]) -> Output {
    let t = tempfile::tempdir().unwrap();
    let filegen = stub(t.path(), "filegen", "filegen 0.1.0");
    let fileset = stub(t.path(), "fileset", "fileset 0.1.0");
    let root = t.path().join("run");
    let o = run_with_tools(irsync, &filegen, &fileset, &root, args);
    assert!(!root.exists(), "the root was created");
    o
}

/// A stub that answers `--version` like an irsync built without netsim.
fn normal_irsync(dir: &Path) -> PathBuf {
    // `(test)` with no special meaning to `cmd` outside a block.
    stub(dir, "irsync", "irsync 0.1.0 (test)")
}

#[test]
#[ignore = "slow: builds the fault binaries; run with --include-ignored"]
fn test_blackout_push_survives_its_dead_zones_over_two_iterations() {
    let Some((o, root)) = run_rig(&[
        "--profile",
        "test-blackout",
        "--direction",
        "push",
        "--iterations",
        "2",
    ]) else {
        return;
    };
    assert_eq!(o.status.code(), Some(0), "{}", show(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("network:   test-blackout"), "{out}");
    let iters: Vec<&str> = out.lines().filter(|l| l.starts_with("iter ")).collect();
    assert_eq!(iters.len(), 2, "{out}");
    // The fill moves megabytes, so the first sync always crosses the 256 KiB
    // threshold; a later one may move too little and is then noted, not failed.
    assert!(iters[0].contains("outages 1"), "{out}");
    assert!(out.contains("outages="), "{out}");
    let run = std::fs::read_to_string(root.path().join("run.toml")).unwrap();
    assert!(
        run.contains("[network]") && run.contains("profile = \"test-blackout\""),
        "{run}"
    );
}

#[test]
#[ignore = "slow: builds the fault binaries; run with --include-ignored"]
fn test_blackout_pull_passes() {
    let Some((o, _root)) = run_rig(&[
        "--profile",
        "test-blackout",
        "--direction",
        "pull",
        "--iterations",
        "1",
    ]) else {
        return;
    };
    assert_eq!(o.status.code(), Some(0), "{}", show(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("outages 1"), "{out}");
}

#[test]
#[ignore = "slow: builds the fault binaries; run with --include-ignored"]
fn too_little_traffic_means_faults_did_not_bite() {
    let Some((o, _root)) = run_rig(&[
        "--profile",
        "test-blackout",
        "--direction",
        "push",
        "--iterations",
        "1",
        "--max-total-size",
        "64K",
        "--max-file-size",
        "16K",
        "--steps",
        "5",
    ]) else {
        return;
    };
    assert_eq!(o.status.code(), Some(3), "{}", show(&o));
}

#[test]
#[ignore = "slow: builds the fault binaries; run with --include-ignored"]
fn dsl_video_pull_passes_without_reconnects() {
    let Some((o, _root)) = run_rig(&[
        "--profile",
        "dsl-video",
        "--direction",
        "pull",
        "--iterations",
        "1",
        "--max-total-size",
        "2M",
        "--max-file-size",
        "512K",
        "--steps",
        "20",
    ]) else {
        return;
    };
    assert_eq!(o.status.code(), Some(0), "{}", show(&o));
}

#[test]
fn a_normal_irsync_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let o = run_rig_with_irsync(
        &normal_irsync(t.path()),
        &["--profile", "dsl-video", "--direction", "push"],
    );
    assert_eq!(o.status.code(), Some(2), "{}", show(&o));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("--features netsim"),
        "{}",
        show(&o)
    );
}

#[test]
#[ignore = "slow: netsim; run with --include-ignored"]
fn concurrent_netstress_runs() {
    let Some((o, root)) = run_rig(&[
        "--profile",
        "test-blackout",
        "--direction",
        "push",
        "--concurrent",
        "--pace",
        "steady:20",
        "--iterations",
        "2",
    ]) else {
        return;
    };
    assert!(matches!(o.status.code(), Some(0 | 3 | 4)), "{}", show(&o));
    let rounds = std::fs::read_to_string(root.path().join("logs/rounds.tsv")).unwrap();
    assert_eq!(rounds.lines().count(), 2, "{rounds}");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("network:   test-blackout"), "{out}");
    assert!(out.contains("iter 0002/0002"), "{out}");
}

#[test]
fn version_flag_prints_the_long_version() {
    let out = Command::new(bin()).arg("--version").output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("irsync-netstress {}\n", irsync_netstress::VERSION)
    );
    // Built in a checkout, so the commit follows the version.
    let v = irsync_netstress::VERSION;
    assert!(
        v.starts_with(concat!(env!("CARGO_PKG_VERSION"), " (")),
        "{v}"
    );
    // Built from the same commit as irsync. Only the commit: the dirty
    // marker can differ, as each crate asks git when it alone is rebuilt.
    let commit = irsync_engine::build_info::build::SHORT_COMMIT_ID.unwrap();
    assert!(
        v.starts_with(&format!("{} ({commit}", env!("CARGO_PKG_VERSION"))),
        "{v}"
    );
}
