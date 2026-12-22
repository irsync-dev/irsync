//! Wrappers for the `filegen` binary's `run` verb.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};

use crate::{process, signals, sys};

pub struct FilegenOpts<'a> {
    pub steps: u64,
    pub max_total_size: Option<&'a str>,
    pub max_file_size: Option<&'a str>,
    pub sets: &'a [String],
}

fn common_flags(args: &mut Vec<OsString>, o: &FilegenOpts) {
    args.push("-q".into());
    if let Some(s) = o.max_total_size {
        args.extend(["--max-total-size".into(), s.into()]);
    }
    if let Some(s) = o.max_file_size {
        args.extend(["--max-file-size".into(), s.into()]);
    }
    for kv in o.sets {
        args.extend(["--set".into(), kv.into()]);
    }
}

/// `run --seed <seed> --steps <n> --out-dir <out_dir> -q [--max-total-size S]
/// [--max-file-size S] [--set KV]... <tree>`.
pub fn fill_args(seed: u64, out_dir: &Path, tree: &Path, o: &FilegenOpts) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "run".into(),
        "--seed".into(),
        seed.to_string().into(),
        "--steps".into(),
        o.steps.to_string().into(),
        "--out-dir".into(),
        out_dir.into(),
    ];
    common_flags(&mut args, o);
    args.push(tree.into());
    args
}

/// `run --resume <state> --steps <n> -q [same size flags and sets] <tree>`.
pub fn mutate_args(state: &Path, tree: &Path, o: &FilegenOpts) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "run".into(),
        "--resume".into(),
        state.into(),
        "--steps".into(),
        o.steps.to_string().into(),
    ];
    common_flags(&mut args, o);
    args.push(tree.into());
    args
}

/// Runs `<filegen> <args>` with stdin null, stdout discarded and stderr
/// appended to `stderr_log`; a non-zero exit is an error naming the exit
/// status and `stderr_log`.
pub fn run(filegen: &Path, args: &[OsString], stderr_log: &Path) -> Result<()> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(stderr_log)
        .with_context(|| format!("opening {}", stderr_log.display()))?;
    let status = process::status(
        Command::new(filegen)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log)),
    )
    .with_context(|| format!("running {}", filegen.display()))?;
    if !status.success() {
        bail!(
            "filegen run failed ({status}); see {}",
            stderr_log.display()
        );
    }
    Ok(())
}

/// How long a dropped `RunningFilegen` gets after SIGTERM before SIGKILL.
const DROP_GRACE: Duration = Duration::from_secs(5);
/// How long `stop` waits for filegen to exit.
const STOP_WAIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(10);

/// A filegen running in the background. Its pid is in the signal
/// handler's background slot while it runs. Dropping it (on every path,
/// `Err` included) sends SIGTERM, waits up to 5 s, then SIGKILLs.
pub struct RunningFilegen {
    child: Option<Child>,
    pid: u32,
    stderr_log: PathBuf,
}

impl RunningFilegen {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Clears the background slot if it still holds this child's pid.
    fn clear_slot(&self) {
        let _ = signals::background_slot().compare_exchange(
            self.pid as i32,
            0,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }

    /// Waits up to `limit` (`None`: for as long as it takes) for the
    /// child to exit; `None` if it has not.
    fn wait_for(&mut self, limit: Option<Duration>) -> Result<Option<ExitStatus>> {
        let child = self.child.as_mut().expect("a running filegen");
        let deadline = limit.map(|l| Instant::now() + l);
        loop {
            if let Some(status) = child.try_wait().context("waiting for filegen")? {
                // A filegen that a stop ended is the handler's to report.
                signals::hold_if_stopping();
                self.child = None;
                self.clear_slot();
                return Ok(Some(status));
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(None);
            }
            thread::sleep(POLL);
        }
    }

    /// Asks filegen to finish its step and stop; false only if there is no
    /// way to ask (on Windows, no console shared with it), so it has to be
    /// killed instead. A failed ask (it has just exited) is left to the
    /// wait, as before.
    fn terminate(&self) -> bool {
        match &self.child {
            Some(c) => {
                !sys::terminate(c.id()).is_err_and(|e| e.kind() == std::io::ErrorKind::Unsupported)
            }
            None => true,
        }
    }
}

impl Drop for RunningFilegen {
    fn drop(&mut self) {
        if self.child.is_none() {
            return;
        }
        let grace = if self.terminate() {
            DROP_GRACE
        } else {
            Duration::ZERO
        };
        if !matches!(self.wait_for(Some(grace)), Ok(Some(_))) {
            if let Some(mut c) = self.child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            self.clear_slot();
        }
    }
}

/// Starts `<filegen> <args>` in the background, with stdin null, stdout
/// discarded and stderr appended to `stderr_log`, and publishes its pid to
/// the signal handler.
pub fn spawn(filegen: &Path, args: &[OsString], stderr_log: &Path) -> Result<RunningFilegen> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(stderr_log)
        .with_context(|| format!("opening {}", stderr_log.display()))?;
    // Held from before the spawn until the pid is in the slot, so the
    // handler never misses a filegen that exists.
    let blocked = signals::block();
    let child = process::spawn(
        Command::new(filegen)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log)),
    )
    .with_context(|| format!("running {}", filegen.display()))?;
    let pid = child.id();
    signals::background_slot().store(pid as i32, Ordering::SeqCst);
    let running = RunningFilegen {
        child: Some(child),
        pid,
        stderr_log: stderr_log.to_path_buf(),
    };
    drop(blocked);
    Ok(running)
}

/// Stops a background filegen: SIGTERM, or Ctrl-Break on Windows (filegen
/// finishes the current step, saves its state and exits 143, or 130 on
/// Windows: [`sys::FILEGEN_STOPPED`]) and a wait of at most 60 s; or, with
/// `wait_only`, a wait with no limit for the run to end by itself (a
/// replayed round may be long; the signal handler still stops filegen and
/// the harness on Ctrl-C). Exit 0 or that code is fine, and so is death by
/// our request (filegen sets up its handler as the first thing in a run, so
/// it had not begun: it had touched nothing and there is no new state); anything else, or no exit in time, is an error naming the
/// stderr log. On Windows 130 is also the code of a filegen that a second
/// event ended at once, as a Ctrl-Break pressed in the console and the
/// harness's own both reach it: that counts as a stop too.
pub fn stop(mut f: RunningFilegen, wait_only: bool) -> Result<()> {
    if !wait_only && !f.terminate() {
        // Nothing to ask it with: stop it the hard way. Its state is not
        // saved, so the caller cannot resume from it.
        drop(f);
        bail!("cannot ask the background filegen to stop: it shares no console with the harness");
    }
    let log = f.stderr_log.clone();
    match f.wait_for((!wait_only).then_some(STOP_WAIT))? {
        Some(status) if matches!(status.code(), Some(0) | Some(sys::FILEGEN_STOPPED)) => Ok(()),
        Some(status) if !wait_only && sys::killed_by_terminate(&status) => Ok(()),
        Some(status) => Err(anyhow!(
            "background filegen failed ({status}); see {}",
            log.display()
        )),
        // `f` drops here: SIGTERM, then SIGKILL.
        None => Err(anyhow!(
            "background filegen did not exit within {STOP_WAIT:?}; see {}",
            log.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use super::*;
    use crate::testutil::{fake_tool, Line};

    fn strs(v: Vec<OsString>) -> Vec<String> {
        v.into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn fill_and_mutate_args() {
        let o = FilegenOpts {
            steps: 100,
            max_total_size: Some("8M"),
            max_file_size: Some("1M"),
            sets: &["names.max_len=200".into()],
        };
        let a = strs(fill_args(
            42,
            Path::new("/r/filegen"),
            Path::new("/r/SRC/data"),
            &o,
        ));
        assert_eq!(
            a,
            [
                "run",
                "--seed",
                "42",
                "--steps",
                "100",
                "--out-dir",
                "/r/filegen",
                "-q",
                "--max-total-size",
                "8M",
                "--max-file-size",
                "1M",
                "--set",
                "names.max_len=200",
                "/r/SRC/data"
            ]
        );
        let o2 = FilegenOpts {
            steps: 5,
            max_total_size: None,
            max_file_size: None,
            sets: &[],
        };
        let m = strs(mutate_args(
            Path::new("/r/filegen/filegen-42.state.yaml"),
            Path::new("/r/SRC/data"),
            &o2,
        ));
        assert_eq!(
            m,
            [
                "run",
                "--resume",
                "/r/filegen/filegen-42.state.yaml",
                "--steps",
                "5",
                "-q",
                "/r/SRC/data"
            ]
        );
    }

    /// A real filegen filling `<t>/tree` in the background, with more
    /// steps than it will get to take, its state in `<t>/out` and its
    /// stderr in `<t>/filegen.stderr.log`.
    fn spawn_filegen(t: &Path) -> RunningFilegen {
        let (tree, out) = (t.join("tree"), t.join("out"));
        std::fs::create_dir_all(&tree).unwrap();
        let opts = FilegenOpts {
            steps: 100_000_000,
            max_total_size: Some("4M"),
            max_file_size: Some("64K"),
            sets: &[],
        };
        let args = fill_args(1, &out, &tree, &opts);
        // A console to send Ctrl-Break through, made where there is none
        // (a CI runner).
        #[cfg(windows)]
        sys::ensure_console().unwrap();
        let log = t.join("filegen.stderr.log");
        spawn(&crate::testutil::workspace_bin("filegen"), &args, &log).unwrap()
    }

    /// Waits until `f`, from [`spawn_filegen`], has taken a step: then its
    /// handler for SIGTERM (Ctrl-Break on Windows) is set up, and there is
    /// a step to finish. A step is an entry in the tree other than
    /// filegen's probe files: on Windows it tries what the tree's volume
    /// can do with `.filegen-probe-<pid>` files there first. The limit
    /// only bounds a hang: under a full test run a process can take
    /// seconds to start, so it is long. On a timeout the panic says whether
    /// filegen still runs and shows the end of its stderr, to tell a slow
    /// start from a broken one.
    fn wait_for_a_step(t: &Path, f: &mut RunningFilegen) {
        let tree = t.join("tree");
        let deadline = Instant::now() + Duration::from_secs(60);
        let stepped = || {
            std::fs::read_dir(&tree).unwrap().any(|e| {
                !e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".filegen-probe-")
            })
        };
        while !stepped() {
            if Instant::now() >= deadline {
                let state = match f.child.as_mut().map(Child::try_wait) {
                    Some(Ok(None)) => "still running".to_string(),
                    Some(Ok(Some(status))) => format!("exited ({status})"),
                    Some(Err(e)) => format!("cannot be waited for ({e})"),
                    None => "already reaped".to_string(),
                };
                let log = t.join("filegen.stderr.log");
                let text = std::fs::read_to_string(&log).unwrap_or_default();
                let tail: Vec<&str> = text.lines().rev().take(20).collect();
                let tail: Vec<&str> = tail.into_iter().rev().collect();
                panic!(
                    "filegen (pid {}) took no step in {}; it is {state}; end of {}:\n{}",
                    f.pid(),
                    tree.display(),
                    log.display(),
                    tail.join("\n")
                );
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// A real filegen, filling a tree in the background, gets SIGTERM
    /// (Ctrl-Break on Windows): it finishes its step, saves its state as
    /// interrupted, and that counts as a clean stop. Had `stop` killed it
    /// instead of waiting, its state would not say so.
    #[test]
    fn stop_lets_a_background_filegen_wind_down() {
        let t = tempfile::tempdir().unwrap();
        let mut f = spawn_filegen(t.path());
        wait_for_a_step(t.path(), &mut f);
        stop(f, false).unwrap();
        let state =
            std::fs::read_to_string(t.path().join("out").join("filegen-1.state.yaml")).unwrap();
        assert!(state.contains("interrupted"), "{state}");
    }

    /// Ctrl-Break while filegen is still starting: its config file is a pipe
    /// that this test holds, so it waits there, before it probes the volume.
    /// It then finishes its start, leaves no probe file, and saves a state
    /// to resume from. (On Unix, filegen's own tests cover this.)
    #[test]
    #[cfg(windows)]
    fn stop_during_startup_leaves_a_state_and_no_probe_file() {
        let t = tempfile::tempdir().unwrap();
        let (tree, out) = (t.path().join("tree"), t.path().join("out"));
        std::fs::create_dir_all(&tree).unwrap();
        sys::ensure_console().unwrap();
        let pipe = sys::HeldPipe::new("startup").unwrap();
        let opts = FilegenOpts {
            steps: 100_000_000,
            max_total_size: Some("4M"),
            max_file_size: Some("64K"),
            sets: &[],
        };
        let mut args = fill_args(1, &out, &tree, &opts);
        args.extend(["--config".into(), pipe.path().into()]);
        let log = t.path().join("filegen.stderr.log");
        let mut f = spawn(&crate::testutil::workspace_bin("filegen"), &args, &log).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while !pipe.opened() {
            let ended = f.child.as_mut().unwrap().try_wait().unwrap();
            assert!(
                ended.is_none() && Instant::now() < deadline,
                "filegen did not open its config file ({ended:?}): {}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
            thread::sleep(POLL);
        }
        assert!(f.terminate());
        // The event arrives on a thread of its own. Without the handler it
        // ends filegen here; with it, filegen still waits for the pipe.
        thread::sleep(Duration::from_millis(500));
        let ended = f.child.as_mut().unwrap().try_wait().unwrap();
        assert!(ended.is_none(), "killed while starting: {ended:?}");
        drop(pipe);
        let status = f.wait_for(Some(STOP_WAIT)).unwrap().expect("an exit");
        assert_eq!(status.code(), Some(sys::FILEGEN_STOPPED));
        let state = std::fs::read_to_string(out.join("filegen-1.state.yaml")).unwrap();
        assert!(state.contains("interrupted"), "{state}");
        let probes: Vec<_> = std::fs::read_dir(&tree)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n.to_string_lossy().starts_with(".filegen-probe-"))
            .collect();
        assert!(probes.is_empty(), "{probes:?}");
    }

    #[test]
    fn stop_wait_only_lets_the_run_end_and_a_bad_exit_names_the_log() {
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join("filegen.stderr.log");
        let done = fake_tool(t.path(), "done", &[], 0);
        stop(spawn(&done, &[], &log).unwrap(), true).unwrap();
        let bad = fake_tool(t.path(), "bad", &[Line::Err("broke")], 3);
        let e = stop(spawn(&bad, &[], &log).unwrap(), true)
            .unwrap_err()
            .to_string();
        assert!(e.contains(&log.display().to_string()), "{e}");
        assert!(std::fs::read_to_string(&log).unwrap().contains("broke"));
    }

    #[test]
    #[cfg(unix)] // checks that the pid is gone with kill(pid, 0)
    fn dropping_a_running_filegen_terminates_it() {
        let t = tempfile::tempdir().unwrap();
        let mut f = spawn_filegen(t.path());
        wait_for_a_step(t.path(), &mut f);
        let pid = nix::unistd::Pid::from_raw(f.pid() as i32);
        drop(f);
        // Reaped by the drop, so the pid no longer exists.
        assert!(nix::sys::signal::kill(pid, None).is_err());
    }

    #[test]
    fn non_zero_exit_is_an_error_naming_the_code_and_the_stderr_log() {
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join("filegen.stderr.log");
        let ok = fake_tool(t.path(), "ok", &[Line::Err("first run")], 0);
        run(&ok, &["run".into()], &log).unwrap();
        let bad = fake_tool(t.path(), "bad", &[Line::Err("no space left")], 2);
        let e = run(&bad, &["run".into()], &log).unwrap_err().to_string();
        assert!(e.contains('2'), "{e}");
        assert!(e.contains(&log.display().to_string()), "{e}");
        // Appended, not truncated. A batch file's echo ends its lines
        // with CRLF.
        assert_eq!(
            std::fs::read_to_string(&log).unwrap().replace("\r\n", "\n"),
            "first run\nno space left\n"
        );
    }
}
