//! `irsync serve` (ADR-0059): the daemon and the panel as two child
//! processes of one, for a container, where no service manager runs them.
//! Either one that stops is started again, after a wait that doubles from
//! 1 s up to a minute; SIGTERM or Ctrl-C stops both, and SIGHUP is passed
//! on to the daemon, which re-reads its settings. Their output goes to
//! this process's, each line marked with which one wrote it.

use std::ffi::OsString;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use irsync_engine::config::file::Config;
use irsync_engine::platform::Platform;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

use super::{file_paths, id_path, IdRole};
use crate::cli::{FilesArgs, LogArgs, ServeArgs};
use crate::service::daemon;

/// The wait before the first restart of a child that stopped.
const FIRST_WAIT: Duration = Duration::from_secs(1);
/// The longest wait before a restart.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// A child that ran this long was healthy: its next restart waits
/// [`FIRST_WAIT`] again.
const HEALTHY: Duration = Duration::from_secs(60);
/// How long a child has to stop after SIGTERM before it is killed.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// One of the two children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Daemon,
    Panel,
}

impl Part {
    /// Its irsync command, also the mark on its lines.
    fn command(self) -> &'static str {
        match self {
            Part::Daemon => "daemon",
            Part::Panel => "panel",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Part::Daemon => "the daemon",
            Part::Panel => "the panel",
        }
    }
}

pub fn run(a: &ServeArgs, log: LogArgs, f: &FilesArgs) -> i32 {
    if !Platform::CURRENT.sets_up_a_daemon() {
        eprintln!(
            "irsync serve: not on this system yet: it runs a daemon, and irsync cannot \
             set one up here"
        );
        return 1;
    }
    if super::running_as_root() {
        eprintln!("irsync serve: refusing to run as root: run it as the daemon's account");
        return 1;
    }
    let ready = (|| {
        if a.setup {
            super::setup::for_serve(log, f)?;
        }
        ready(f)?;
        std::env::current_exe().context("finding this executable")
    })();
    let exe = match ready {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("irsync serve: {e:#}");
            return 1;
        }
    };
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("irsync serve: {e:#}");
            return 1;
        }
    };
    let run = Run {
        exe,
        words: words(log, f),
        panel_listen: a.panel_listen,
    };
    rt.block_on(supervise(run, log.quiet));
    0
}

/// Refuses to start when the daemon or the panel has no key, or when
/// a daemon runs already: the child would only stop again, over and over.
fn ready(f: &FilesArgs) -> anyhow::Result<()> {
    let settings = Config::load(&file_paths(f))?.settings;
    let missing: Vec<&str> = [(IdRole::Daemon, Part::Daemon), (IdRole::Panel, Part::Panel)]
        .into_iter()
        .filter(|(role, _)| id_path(f, &settings, *role).symlink_metadata().is_err())
        .map(|(_, part)| part.name())
        .collect();
    if !missing.is_empty() {
        bail!(
            "{} {} not set up here: `irsync serve --setup` sets {} up",
            missing.join(" and "),
            if missing.len() == 1 { "is" } else { "are" },
            if missing.len() == 1 { "it" } else { "them" },
        );
    }
    if let Ok(running) = daemon::running(&settings.state_dir) {
        let pid = match running {
            daemon::Running::Ours { pid } => format!(" (pid {pid})"),
            daemon::Running::Foreign { .. } => String::new(),
        };
        bail!(
            "a daemon runs here already{pid}: stop it first (`irsync setup --daemon=no` \
             stops one that irsync set up)"
        );
    }
    Ok(())
}

/// What each child is started with.
#[derive(Debug, Clone)]
struct Run {
    exe: PathBuf,
    /// Before the child's command, see [`words`].
    words: Vec<OsString>,
    /// `--panel-listen`: the panel's `--listen`.
    panel_listen: Option<SocketAddr>,
}

impl Run {
    /// The arguments that run `part`.
    fn args(&self, part: Part) -> Vec<OsString> {
        let mut args = self.words.clone();
        args.push(part.command().into());
        if let (Part::Panel, Some(addr)) = (part, self.panel_listen) {
            args.push("--listen".into());
            args.push(addr.to_string().into());
        }
        args
    }
}

/// The words before each child's command: the log level and the files
/// this command was given.
fn words(log: LogArgs, f: &FilesArgs) -> Vec<OsString> {
    let mut w: Vec<OsString> = Vec::new();
    if log.quiet {
        w.push("-q".into());
    } else if log.verbose > 0 {
        w.push(format!("-{}", "v".repeat(log.verbose.into())).into());
    }
    for (flag, value) in [
        ("--config", &f.config),
        ("--identity", &f.identity),
        ("--passphrase-file", &f.passphrase_file),
    ] {
        if let Some(v) = value {
            w.push(flag.into());
            w.push(v.into());
        }
    }
    w
}

/// Runs both children until SIGTERM or SIGINT, then stops them. Passes
/// SIGHUP on to the daemon.
async fn supervise(run: Run, quiet: bool) {
    // Listening before the children start: a signal then is not lost.
    let signal = irsync_engine::platform::stop_signal();
    let stop = CancellationToken::new();
    // The daemon's pid while it runs, else 0.
    let daemon = Arc::new(AtomicU32::new(0));
    let reload = {
        let daemon = daemon.clone();
        tokio::spawn(irsync_engine::platform::on_each_reload_signal(
            move || match daemon.load(Ordering::SeqCst) {
                0 => eprintln!("irsync serve: SIGHUP, but the daemon is not running"),
                pid => {
                    if let Err(e) = irsync_engine::platform::daemonize::send_reload(pid) {
                        eprintln!("irsync serve: {e:#}");
                    }
                }
            },
        ))
    };
    let children: Vec<_> = [Part::Daemon, Part::Panel]
        .into_iter()
        .map(|part| {
            let pid = (part == Part::Daemon).then(|| daemon.clone());
            tokio::spawn(keep_running(part, run.clone(), stop.clone(), pid, quiet))
        })
        .collect();
    signal.await;
    reload.abort();
    note(quiet, "stopping the daemon and the panel");
    stop.cancel();
    for child in children {
        let _ = child.await;
    }
}

/// Runs `part`, and again each time it stops, until `stop`. Keeps its
/// pid in `pid_slot` while it runs, when there is one.
async fn keep_running(
    part: Part,
    run: Run,
    stop: CancellationToken,
    pid_slot: Option<Arc<AtomicU32>>,
    quiet: bool,
) {
    let set = |pid: u32| {
        if let Some(slot) = &pid_slot {
            slot.store(pid, Ordering::SeqCst);
        }
    };
    let mut wait = FIRST_WAIT;
    loop {
        let started = Instant::now();
        let why = match spawn(part, &run) {
            Err(e) => format!("could not start: {e}"),
            Ok(mut child) => {
                let pid = child.id();
                set(pid.unwrap_or(0));
                note(
                    quiet,
                    &format!("started {} (pid {})", part.name(), pid.unwrap_or(0)),
                );
                let why = tokio::select! {
                    status = child.wait() => match status {
                        Ok(s) => format!("stopped ({s})"),
                        Err(e) => format!("stopped: {e}"),
                    },
                    () = stop.cancelled() => {
                        set(0);
                        end(part, &mut child, pid).await;
                        return;
                    }
                };
                set(0);
                why
            }
        };
        if stop.is_cancelled() {
            return;
        }
        if started.elapsed() >= HEALTHY {
            wait = FIRST_WAIT;
        }
        // Said even with -q: something went wrong.
        eprintln!(
            "irsync serve: {} {why}; starting it again in {} s",
            part.name(),
            wait.as_secs()
        );
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = stop.cancelled() => return,
        }
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// Starts `part` as `run` says, in a session of its own, so a Ctrl-C on the
/// terminal reaches only this process, which stops both in turn. Its
/// output is passed on, line by line, with its mark.
fn spawn(part: Part, run: &Run) -> std::io::Result<Child> {
    let mut cmd = std::process::Command::new(&run.exe);
    cmd.args(run.args(part))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    irsync_engine::platform::daemonize::new_session(&mut cmd);
    let mut child = tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .spawn()?;
    if let Some(out) = child.stdout.take() {
        tokio::spawn(pass_on(out, part, Stream::Out));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(pass_on(err, part, Stream::Err));
    }
    Ok(child)
}

/// Tells `part` to stop (SIGTERM), and kills it when it has not stopped
/// within [`STOP_WAIT`].
async fn end(part: Part, child: &mut Child, pid: Option<u32>) {
    if let Some(pid) = pid {
        let _ = irsync_engine::platform::daemonize::send_stop(pid);
    }
    if tokio::time::timeout(STOP_WAIT, child.wait()).await.is_err() {
        eprintln!(
            "irsync serve: {} did not stop within {} s; killing it",
            part.name(),
            STOP_WAIT.as_secs()
        );
        let _ = child.kill().await;
    }
}

#[derive(Debug, Clone, Copy)]
enum Stream {
    Out,
    Err,
}

/// Copies `from` to this process's stdout or stderr, each line marked
/// with `part`. Bytes that are not UTF-8 are replaced, not lost.
async fn pass_on(from: impl AsyncRead + Unpin, part: Part, to: Stream) {
    let mut from = BufReader::new(from);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match from.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let line = mark(part, &buf);
        let _ = match to {
            Stream::Out => std::io::stdout().lock().write_all(line.as_bytes()),
            Stream::Err => std::io::stderr().lock().write_all(line.as_bytes()),
        };
    }
}

/// `part`'s line `raw` as passed on: its mark, then the line, ending in one
/// newline.
fn mark(part: Part, raw: &[u8]) -> String {
    let line = String::from_utf8_lossy(raw);
    format!(
        "{}: {}\n",
        part.command(),
        line.trim_end_matches(['\n', '\r'])
    )
}

/// A line of this command's own, unless -q.
fn note(quiet: bool, line: &str) {
    if !quiet {
        eprintln!("irsync serve: {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_prefixes_and_ends_each_line_once() {
        assert_eq!(mark(Part::Daemon, b"ready\n"), "daemon: ready\n");
        assert_eq!(mark(Part::Panel, b"x\r\n"), "panel: x\n");
        assert_eq!(mark(Part::Daemon, b"no newline"), "daemon: no newline\n");
        assert_eq!(mark(Part::Daemon, b"\xff\n"), "daemon: \u{fffd}\n");
    }

    #[test]
    fn only_the_panel_gets_the_panel_address() {
        let run = Run {
            exe: "irsync".into(),
            words: vec!["-vv".into()],
            panel_listen: Some("0.0.0.0:30400".parse().unwrap()),
        };
        assert_eq!(
            run.args(Part::Daemon),
            ["-vv", "daemon"].map(OsString::from)
        );
        assert_eq!(
            run.args(Part::Panel),
            ["-vv", "panel", "--listen", "0.0.0.0:30400"].map(OsString::from)
        );
    }

    #[test]
    fn words_pass_the_log_level_and_files_on() {
        let files = FilesArgs {
            config: Some("/c/irsync.toml".into()),
            passphrase_file: None,
            identity: None,
        };
        let vv = LogArgs {
            verbose: 2,
            quiet: false,
        };
        assert_eq!(
            words(vv, &files),
            ["-vv", "--config", "/c/irsync.toml"].map(OsString::from)
        );
        let q = LogArgs {
            verbose: 3,
            quiet: true,
        };
        let none = FilesArgs {
            config: None,
            passphrase_file: None,
            identity: None,
        };
        assert_eq!(words(q, &none), [OsString::from("-q")]);
        let plain = LogArgs {
            verbose: 0,
            quiet: false,
        };
        assert!(words(plain, &none).is_empty());
    }
}
