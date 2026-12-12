//! End-to-end: the built harness against the real `irsync`, `filegen` and
//! `fileset` binaries. The harness is stopped as a user stops it, with
//! SIGINT (Ctrl-Break on Windows), and fake tools are shell scripts (`.cmd`
//! files on Windows).

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use irsync_stress::run_file::RunFile;
use irsync_stress::{process, sys};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_irsync-stress"))
}

/// The workspace binary `name`, next to the harness.
fn tool(name: &str) -> PathBuf {
    bin()
        .parent()
        .unwrap()
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// The three tools must sit next to the harness binary: `cargo test --workspace` builds them; `cargo test -p irsync-stress` does not.
fn require_tools() {
    for t in ["irsync", "filegen", "fileset"] {
        assert!(
            tool(t).exists(),
            "{} missing: run `cargo build --workspace` first",
            tool(t).display()
        );
    }
}

/// Writes the script `name` into `dir` and returns its path: `sh` as an
/// executable shell script on Unix, `cmd` as `name.cmd` on Windows.
fn script(dir: &Path, name: &str, sh: &str, cmd: &str) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = cmd;
        let p = dir.join(name);
        std::fs::write(&p, sh).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    #[cfg(windows)]
    {
        let _ = sh;
        let p = dir.join(format!("{name}.cmd"));
        std::fs::write(&p, cmd.replace('\n', "\r\n")).unwrap();
        p
    }
}

/// Starts the harness as `cmd` says, in a process group of its own (and,
/// on Windows, sharing this process's console, made first where there is
/// none), so an interrupt reaches the harness alone, as Ctrl-C would.
fn start(cmd: &mut Command) -> Harness {
    #[cfg(windows)]
    sys::ensure_console().unwrap();
    Harness(process::spawn(cmd).unwrap())
}

fn run_harness(direction: &str, root: &Path, extra: &[&str]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args([
        "--direction",
        direction,
        "--iterations",
        "2",
        "--steps",
        "20",
        "--seed",
        "7",
        "--max-total-size",
        "8M",
        "--max-file-size",
        "1M",
    ])
    .args(extra)
    .arg(root)
    .env_remove("IRSYNC_PASSPHRASE");
    output_within(cmd, Duration::from_secs(300))
}

/// A running harness. If a test panics before it has exited, dropping it
/// interrupts it (so the harness stops its daemon), waits up to 10 s, then
/// kills it; nothing keeps running against a deleted temp dir.
struct Harness(Child);

impl Drop for Harness {
    fn drop(&mut self) {
        process::stop(&mut self.0, Duration::from_secs(10));
    }
}

/// Like `Command::output`, but panics (stopping the harness) if it has not
/// exited within `timeout`.
fn output_within(mut cmd: Command, timeout: Duration) -> Output {
    let mut h = start(
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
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
            "harness still running after {timeout:?}"
        );
        thread::sleep(Duration::from_millis(50));
    };
    Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}

/// Runs two iterations in `direction`, asserts they pass and leave every
/// artefact, and returns the temp dir holding the run root `run`.
fn assert_two_passing_iterations(direction: &str) -> tempfile::TempDir {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("run");
    let o = run_harness(direction, &root, &[]);
    assert!(
        o.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("iter 0001/0002")
            && out.contains("iter 0002/0002")
            && out.contains("check ok"),
        "stdout:\n{out}"
    );
    for f in [
        "run.toml",
        "logs/daemon.log",
        "logs/ping.client.log",
        "logs/filegen.stderr.log",
        "logs/iter-0001.client.log",
        "logs/iter-0002.client.log",
        "logs/iter-0001.check.txt",
        "logs/iter-0002.manifest.blake3",
        "DST/data/.fileset.sqlite",
        "SRC/data/.fileset.sqlite",
        "filegen/filegen-7.state.yaml",
        "filegen/filegen-7.log",
    ] {
        assert!(root.join(f).exists(), "{f} missing");
    }
    let daemon_log = std::fs::read_to_string(root.join("logs/daemon.log")).unwrap();
    assert!(daemon_log.contains("=== ping ===") && daemon_log.contains("=== iteration 2 ==="));
    let run = std::fs::read_to_string(root.join("run.toml")).unwrap();
    assert!(
        run.contains("seed = 7")
            && run.contains(&format!("direction = \"{direction}\""))
            && run.contains("endpoint_id"),
        "run.toml:\n{run}"
    );
    t
}

#[test]
fn push_two_iterations_pass_and_leave_the_artefacts() {
    assert_two_passing_iterations("push");
}

#[test]
fn pull_two_iterations_pass() {
    let t = assert_two_passing_iterations("pull");
    // The sentinel sync carried the ping file into the copy, unless filegen
    // deleted or renamed it later: it takes over the whole tree, and which
    // steps a seed takes differs between systems.
    let root = t.path().join("run");
    let gone = step_lines(&root).iter().any(|(op, path, to, _)| {
        path.as_slice() == b".irsync-stress-ping" && (op == "delete_file" || to.is_some())
    });
    assert!(gone || root.join("DST/data/.irsync-stress-ping").exists());
}

#[test]
fn non_empty_root_exits_2() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("x"), b"").unwrap();
    let o = run_harness("push", t.path(), &[]);
    assert_eq!(o.status.code(), Some(2));
}

/// A short push run: `--iterations <iterations> --steps 5`, small sizes,
/// `extra` flags, then `root`.
fn run_short(iterations: &str, root: &Path, extra: &[&OsStr]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args([
        "--direction",
        "push",
        "--iterations",
        iterations,
        "--steps",
        "5",
        "--seed",
        "7",
        "--max-total-size",
        "8M",
        "--max-file-size",
        "1M",
    ])
    .args(extra)
    .arg(root)
    .env_remove("IRSYNC_PASSPHRASE");
    output_within(cmd, Duration::from_secs(300))
}

/// `root` as the harness names it in what it prints: canonicalised as
/// `Layout::create` does it, so on Windows in the long form (`\\?\C:\…`)
/// and with each short 8.3 name (`RUNNER~1`, as a CI runner's temp
/// folder has) spelled out.
fn shown(root: &Path) -> PathBuf {
    root.canonicalize().unwrap()
}

fn show(o: &Output) -> String {
    format!(
        "status: {}\nstdout:\n{}\nstderr:\n{}",
        o.status,
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn missing_tool_leaves_the_root_untouched() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("run");
    let o = run_short(
        "1",
        &root,
        &[OsStr::new("--irsync"), OsStr::new("/nonexistent/irsync")],
    );
    assert_eq!(o.status.code(), Some(2), "{}", show(&o));
    assert!(!root.exists(), "the harness created {}", root.display());
    // The same root is still usable.
    let o = run_short("1", &root, &[]);
    assert_eq!(o.status.code(), Some(0), "{}", show(&o));
}

/// A fake `fileset` whose `check` always reports one deleted file. `init`
/// creates an empty manifest (the sync carries it, so both sides hash the
/// same); `update` keeps it.
fn failing_fileset(dir: &Path) -> PathBuf {
    script(
        dir,
        "fileset",
        "#!/bin/sh\n\
         case \"$1\" in\n\
         --version) echo 'fileset fake' ;;\n\
         init) : > \"$3/.fileset.sqlite\" ;;\n\
         update) [ -e \"$3/.fileset.sqlite\" ] || : > \"$3/.fileset.sqlite\" ;;\n\
         check) echo 'added=0 deleted=1 changed=0 unchanged=1 warnings=0' >&2; exit 1 ;;\n\
         *) exit 2 ;;\n\
         esac\n",
        "@echo off\n\
         if \"%~1\"==\"--version\" echo fileset fake& exit /b 0\n\
         if \"%~1\"==\"init\" type nul > \"%~3\\.fileset.sqlite\"& exit /b 0\n\
         if \"%~1\"==\"update\" (\n\
         if not exist \"%~3\\.fileset.sqlite\" type nul > \"%~3\\.fileset.sqlite\"\n\
         exit /b 0\n\
         )\n\
         if \"%~1\"==\"check\" (\n\
         >&2 echo added=0 deleted=1 changed=0 unchanged=1 warnings=0\n\
         exit /b 1\n\
         )\n\
         exit /b 2\n",
    )
}

#[test]
fn a_failed_check_stops_the_run_without_keep_going() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let fileset = failing_fileset(t.path());
    let root = t.path().join("run");
    let o = run_short("3", &root, &[OsStr::new("--fileset"), fileset.as_os_str()]);
    assert_eq!(o.status.code(), Some(1), "{}", show(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("iter 0001/0003") && out.contains("check FAILED"),
        "{}",
        show(&o)
    );
    assert!(!out.contains("iter 0002"), "{}", show(&o));
    assert!(!root.join("logs/iter-0002.client.log").exists());
    // The check report's path follows the iteration line.
    let lines: Vec<&str> = out.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("iter 0001/0003"))
        .unwrap();
    let report = shown(&root).join("logs").join("iter-0001.check.txt");
    assert_eq!(
        lines.get(at + 1).copied(),
        Some(report.to_str().unwrap()),
        "{}",
        show(&o)
    );
}

#[test]
fn a_failed_check_is_recorded_and_the_run_goes_on_with_keep_going() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let fileset = failing_fileset(t.path());
    let root = t.path().join("run");
    let o = run_short(
        "3",
        &root,
        &[
            OsStr::new("--keep-going"),
            OsStr::new("--fileset"),
            fileset.as_os_str(),
        ],
    );
    assert_eq!(o.status.code(), Some(1), "{}", show(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.contains("iter 0003/0003") && out.contains("passed=0 failed=3"),
        "{}",
        show(&o)
    );
}

/// Polls `run.toml` every 100 ms until it names the daemon's pid.
fn wait_for_daemon_pid(run_toml: &Path, timeout: Duration) -> u32 {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(Some(d)) = RunFile::read(run_toml).map(|r| r.daemon) {
            return d.pid;
        }
        assert!(
            Instant::now() < deadline,
            "no daemon pid in {} after {timeout:?}",
            run_toml.display()
        );
        thread::sleep(Duration::from_millis(100));
    }
}

/// True once `pid` no longer exists, polling every 50 ms up to `timeout`.
fn wait_until_gone(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !sys::running(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    !sys::running(pid)
}

/// SIGINT on Unix, Ctrl-Break on Windows: the harness stops its daemon
/// and exits 130.
#[test]
fn an_interrupt_terminates_the_daemon() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("run");
    let mut child = start(
        Command::new(bin())
            .args([
                "--direction",
                "push",
                "--iterations",
                "1000",
                "--steps",
                "200",
                "--seed",
                "7",
                "--max-total-size",
                "64M",
                "--max-file-size",
                "4M",
            ])
            .arg(&root)
            .env_remove("IRSYNC_PASSPHRASE")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    // wait until run.toml names the daemon pid (written once startup is parsed)
    let pid = wait_for_daemon_pid(&root.join("run.toml"), Duration::from_secs(30));
    sys::interrupt(child.0.id()).unwrap();
    let status = child.0.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    // the daemon is gone (poll up to 5 s: the handler interrupts it, and the daemon exits on its own)
    assert!(wait_until_gone(pid, Duration::from_secs(5)));
    assert!(root.exists()); // never deleted
}

/// A `--concurrent` run of three rounds, seed 7, in `direction`, with
/// `extra` flags before the root.
///
/// The pace is a gentle steady:20, a few steps per sync: these tests check
/// the harness, not irsync. At full speed the judge finds real races
/// (see the campaigns in `bug-hunting.md`), which would make them flaky.
fn run_concurrent(direction: &str, root: &Path, extra: &[&OsStr]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args([
        "--direction",
        direction,
        "--concurrent",
        "--pace",
        "steady:20",
        "--iterations",
        "3",
        "--steps",
        "50",
        "--seed",
        "7",
        "--max-total-size",
        "8M",
        // filegen refuses a file cap (default 256M) above the total cap.
        "--max-file-size",
        "1M",
    ])
    .args(extra)
    .arg(root)
    .env_remove("IRSYNC_PASSPHRASE");
    // Generous: replaying a fast round on a loaded machine takes a while.
    output_within(cmd, Duration::from_secs(900))
}

/// Asserts a three-round concurrent run ended 0 or 4 and left its
/// per-round artefacts.
fn assert_concurrent_run(o: &Output, root: &Path) {
    assert!(matches!(o.status.code(), Some(0) | Some(4)), "{}", show(o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("  clones:   "), "{}", show(o));
    for i in 1..=3 {
        assert!(out.contains(&format!("iter {i:04}/0003")), "{}", show(o));
        for f in [
            format!("logs/iter-{i:04}.judge.txt"),
            format!("logs/iter-{i:04}.client.log"),
            format!("logs/iter-{i:04}.quiet.client.log"),
        ] {
            assert!(root.join(&f).exists(), "{f} missing\n{}", show(o));
        }
    }
    let rounds = std::fs::read_to_string(root.join("logs/rounds.tsv")).unwrap();
    assert_eq!(rounds.lines().count(), 3, "{rounds}");
    if o.status.code() == Some(4) {
        assert!(
            out.contains("concurrent writes did not bite"),
            "{}",
            show(o)
        );
    }
    let run = std::fs::read_to_string(root.join("run.toml")).unwrap();
    assert!(run.contains("concurrent = true"), "run.toml:\n{run}");
}

#[test]
fn concurrent_push_and_pull_run() {
    require_tools();
    for direction in ["push", "pull"] {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("run");
        let o = run_concurrent(direction, &root, &[]);
        assert_concurrent_run(&o, &root);
    }
}

/// What a step did: op, path, to, bytes.
type Step = (String, Vec<u8>, Option<Vec<u8>>, u64);

/// Every step line in filegen's log under `root`.
fn step_lines(root: &Path) -> Vec<Step> {
    std::fs::read_to_string(root.join("filegen/filegen-7.log"))
        .unwrap()
        .lines()
        .filter_map(filegen::log::parse_step_line)
        .map(|s| (s.op.name().to_string(), s.path, s.to, s.bytes))
        .collect()
}

#[test]
fn replay_rounds_reproduces_steps() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let first = t.path().join("first");
    let o = run_concurrent("push", &first, &[]);
    assert_concurrent_run(&o, &first);
    let rounds = first.join("logs/rounds.tsv");
    let again = t.path().join("again");
    let o = run_concurrent(
        "push",
        &again,
        &[OsStr::new("--replay-rounds"), rounds.as_os_str()],
    );
    assert_concurrent_run(&o, &again);
    assert_eq!(
        std::fs::read_to_string(&rounds).unwrap(),
        std::fs::read_to_string(again.join("logs/rounds.tsv")).unwrap()
    );
    assert_eq!(step_lines(&first), step_lines(&again));
}

/// An `irsync` that runs the real one, but makes a concurrent client sync
/// (the only client run with a file report) exit 1 after it finished.
fn irsync_failing_concurrent_syncs(dir: &Path) -> PathBuf {
    let real = tool("irsync");
    let real = real.display();
    script(
        dir,
        "irsync",
        &format!(
            "#!/bin/sh\n\
             if [ -n \"$IRSYNC_FILE_REPORT\" ] && [ \"$1\" != daemon ]; then\n\
             \"{real}\" \"$@\"; exit 1\n\
             fi\n\
             exec \"{real}\" \"$@\"\n"
        ),
        &format!(
            "@echo off\n\
             if not defined IRSYNC_FILE_REPORT goto real\n\
             if \"%~1\"==\"daemon\" goto real\n\
             \"{real}\" %*\n\
             exit /b 1\n\
             :real\n\
             \"{real}\" %*\n\
             exit /b %ERRORLEVEL%\n"
        ),
    )
}

/// Asserts that round `i` of the run in `root` failed for its concurrent
/// sync's exit 1: the round kept as `round-NNNN`, the rerun printed.
fn assert_round_failed_for_exit_1(o: &Output, root: &Path, i: u64) {
    let out = String::from_utf8_lossy(&o.stdout);
    let root = shown(root);
    assert!(
        out.contains(&format!("iter {i:04}/0003"))
            && out.contains(&format!(
                "  the concurrent sync exited 1; see {}",
                root.join("logs")
                    .join(format!("iter-{i:04}.client.log"))
                    .display()
            ))
            && out.contains(&format!(
                "  round kept in {}",
                root.join(format!("round-{i:04}")).display()
            ))
            && out.contains("  rerun: irsync-stress ")
            && out.contains("--replay-rounds"),
        "{}",
        show(o)
    );
    assert!(root.join(format!("round-{i:04}/start")).is_dir());
}

#[test]
fn an_odd_concurrent_exit_fails_the_round() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let irsync = irsync_failing_concurrent_syncs(t.path());
    let root = t.path().join("run");
    let o = run_concurrent("push", &root, &[OsStr::new("--irsync"), irsync.as_os_str()]);
    assert_eq!(o.status.code(), Some(1), "{}", show(&o));
    assert_round_failed_for_exit_1(&o, &root, 1);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(!out.contains("iter 0002/0003"), "{}", show(&o));
    assert!(out.contains("passed=0 failed=1 "), "{}", show(&o));
    let rounds = std::fs::read_to_string(root.join("logs/rounds.tsv")).unwrap();
    assert_eq!(rounds.lines().count(), 1, "{rounds}");
    assert!(rounds.starts_with("1\tsteady:20\t"), "{rounds}");
}

#[test]
fn an_odd_concurrent_exit_with_keep_going_runs_the_next_round() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let irsync = irsync_failing_concurrent_syncs(t.path());
    let root = t.path().join("run");
    let o = run_concurrent(
        "push",
        &root,
        &[
            OsStr::new("--keep-going"),
            OsStr::new("--irsync"),
            irsync.as_os_str(),
        ],
    );
    assert_eq!(o.status.code(), Some(1), "{}", show(&o));
    for i in 1..=3 {
        assert_round_failed_for_exit_1(&o, &root, i);
    }
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("passed=0 failed=3 "), "{}", show(&o));
    let rounds = std::fs::read_to_string(root.join("logs/rounds.tsv")).unwrap();
    assert_eq!(rounds.lines().count(), 3, "{rounds}");
}

/// An `irsync` that runs the real one, but kills the daemon (SIGKILL; on
/// Windows `taskkill /F` of the daemon the harness started, this script,
/// and the irsync it runs, by the pid in `root`'s `run.toml`) after the
/// first concurrent client sync.
fn irsync_killing_the_daemon(dir: &Path, root: &Path) -> PathBuf {
    let real = tool("irsync");
    let pid = dir.join("daemon.pid");
    script(
        dir,
        "irsync",
        &format!(
            "#!/bin/sh\n\
             if [ \"$1\" = daemon ]; then echo $$ > \"{pid}\"; exec \"{real}\" \"$@\"; fi\n\
             if [ -n \"$IRSYNC_FILE_REPORT\" ]; then\n\
             \"{real}\" \"$@\"; code=$?\n\
             kill -9 \"$(cat \"{pid}\")\"; sleep 1; exit $code\n\
             fi\n\
             exec \"{real}\" \"$@\"\n",
            pid = pid.display(),
            real = real.display(),
        ),
        &format!(
            "@echo off\n\
             if \"%~1\"==\"daemon\" goto real\n\
             if not defined IRSYNC_FILE_REPORT goto real\n\
             \"{real}\" %*\n\
             set code=%ERRORLEVEL%\n\
             for /f \"tokens=3\" %%p in ('findstr /b /c:\"pid = \" \"{run}\"') do taskkill /f /t /pid %%p >nul 2>&1\n\
             ping -n 2 127.0.0.1 >nul\n\
             exit /b %code%\n\
             :real\n\
             \"{real}\" %*\n\
             exit /b %ERRORLEVEL%\n",
            real = real.display(),
            run = root.join("run.toml").display(),
        ),
    )
}

#[test]
fn a_dead_daemon_fails_the_round_and_ends_the_run() {
    require_tools();
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("run");
    let irsync = irsync_killing_the_daemon(t.path(), &root);
    let o = run_concurrent(
        "push",
        &root,
        &[
            OsStr::new("--keep-going"),
            OsStr::new("--irsync"),
            irsync.as_os_str(),
        ],
    );
    assert_eq!(o.status.code(), Some(1), "{}", show(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    let root = shown(&root);
    assert!(
        out.contains("iter 0001/0003  FAILED: daemon died")
            && out.contains(&format!(
                "  round kept in {}",
                root.join("round-0001").display()
            ))
            && out.contains("  rerun: irsync-stress ")
            && out.contains("passed=0 failed=1 "),
        "{}",
        show(&o)
    );
    assert!(!out.contains("iter 0002/0003"), "{}", show(&o));
    let rounds = std::fs::read_to_string(root.join("logs/rounds.tsv")).unwrap();
    assert_eq!(rounds.lines().count(), 1, "{rounds}");
}

#[test]
fn version_flag_prints_the_long_version() {
    let out = Command::new(bin()).arg("--version").output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("irsync-stress {}\n", irsync_stress::VERSION)
    );
    // Built in a checkout, so the commit follows the version.
    let v = irsync_stress::VERSION;
    assert!(
        v.starts_with(concat!(env!("CARGO_PKG_VERSION"), " (")),
        "{v}"
    );
}
