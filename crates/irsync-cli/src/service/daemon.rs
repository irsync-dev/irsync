//! This machine's daemon: run as a user service when there is a service
//! manager, else in the background; kept when it runs this build,
//! restarted when it runs another, and stopped again. `irsync setup` and
//! `irsync ssh-setup` both start it here.
//!
//! It stops or restarts only a daemon started from this executable; any
//! other daemon is reported as foreign and left alone.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context};

use irsync_daemon::daemon_lock::{clear_stopped, probe, LockInfo};
use irsync_engine::build_info::LONG_VERSION;
use irsync_engine::config::paths::Paths;

use super::{self as service, ServiceOutcome};

/// How long to wait for a daemon to stop or to start.
const DAEMON_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonOutcome {
    /// This copy's daemon, at this version, was already running.
    Running,
    /// This copy's daemon was running and was told to re-read its settings
    /// (`SIGHUP`), because `ssh-setup` changed them.
    Reloaded,
    Started,
    /// This copy's daemon ran an older build; it was stopped and started again.
    Restarted {
        old_version: String,
    },
    /// A daemon from another executable holds the lock; it was left alone.
    Foreign {
        exe: PathBuf,
        version: String,
    },
}

/// Where the daemon writes its own log when no systemd service runs it:
/// `~/Library/Logs/irsync/daemon.log` on macOS, else `daemon.log` in the
/// state directory `state`. It keeps it small itself
/// (`irsync daemon --log-file`).
pub fn log_path(state: &Path) -> PathBuf {
    let home = usable_home(irsync_engine::config::paths::home_dir());
    irsync_engine::platform::daemon_log_dir(home.as_deref(), state).join("daemon.log")
}

/// Beside the log `log`: what the daemon prints before its log is open,
/// such as an error it stops with at start.
pub fn err_path(log: &Path) -> PathBuf {
    log.with_file_name("daemon.err")
}

/// The daemon running for this machine's state, as `ssh-setup` finds it.
#[derive(Debug, Clone)]
pub enum Running {
    /// One of this executable, at `pid`.
    Ours { pid: u32 },
    /// One of another executable; left alone.
    Foreign { exe: PathBuf, version: String },
}

/// The daemon that holds the lock in `state`; an error, naming
/// `irsync setup`, when none does. Starts nothing.
pub fn running(state: &Path) -> anyhow::Result<Running> {
    let exe = std::env::current_exe().context("finding this executable")?;
    match probe(state) {
        Some(i) if i.pid != 0 && i.exe == exe => Ok(Running::Ours { pid: i.pid }),
        Some(i) if i.pid != 0 => Ok(Running::Foreign {
            exe: i.exe,
            version: i.version,
        }),
        _ => bail!(
            "the daemon is not running on this machine. `irsync setup` here starts it \
             (as a user service where there is one), then pair again"
        ),
    }
}

impl Running {
    /// What became of it: told to re-read its settings when `reload`.
    pub fn reload_if(&self, reload: bool) -> anyhow::Result<DaemonOutcome> {
        Ok(match self {
            Running::Ours { pid } if reload => {
                reload_daemon(*pid)?;
                DaemonOutcome::Reloaded
            }
            Running::Ours { .. } => DaemonOutcome::Running,
            Running::Foreign { exe, version } => DaemonOutcome::Foreign {
                exe: exe.clone(),
                version: version.clone(),
            },
        })
    }
}

/// Whether this machine runs a daemon set up by irsync: one holds the lock
/// in `state`, or a service file irsync wrote is there.
pub fn installed(state: &Path) -> bool {
    if probe(state).is_some() {
        return true;
    }
    if super::scm::allowed() {
        return super::scm::installed();
    }
    let home = usable_home(irsync_engine::config::paths::home_dir());
    match (irsync_engine::platform::service_manager(), home) {
        (Some(m), Some(h)) => {
            std::fs::read_to_string(service::unit_path(service::Which::Daemon, &h, m))
                .is_ok_and(|t| t.contains(service::MARKER))
        }
        _ => false,
    }
}

/// Gets this copy's daemon running for the config of `paths`, as a user
/// service when there is a service manager and `no_service` is off, else
/// in the background. A daemon from another executable is left alone, and
/// so is the service then: it could not take the lock. With `reload`, a
/// daemon that keeps running is told to re-read its settings.
pub fn run(
    paths: &Paths,
    state: &Path,
    no_service: bool,
    account: Option<crate::cli::ServiceAccountChoice>,
    reload: bool,
) -> anyhow::Result<(DaemonOutcome, ServiceOutcome)> {
    let home = usable_home(irsync_engine::config::paths::home_dir());
    let log = log_path(state);
    let exe = std::env::current_exe().context("finding this executable")?;
    let lock = probe(state);
    let ours = |i: &LockInfo| i.pid != 0 && i.exe == exe;
    // Where a service finds the config: always named, in full, since the
    // service manager's environment may differ from this session's.
    let config = std::path::absolute(&paths.config)
        .with_context(|| format!("finding {}", paths.config.display()))?;
    let bg = |lock| background(lock, &exe, paths, state, &log, reload, &ours);
    let windows = super::scm::allowed();
    if account.is_some() && !irsync_engine::platform::service::SERVICES {
        bail!("--service-account is for Windows, where the daemon runs as a service of its own");
    }
    let (daemon, service) = if windows && !no_service {
        // Windows: a service of the service manager, not a user service.
        match super::scm::foreign()? {
            Some(name) => (bg(lock)?, ServiceOutcome::ForeignService(name)),
            None => super::scm::run(paths, &config, state, &log, account, reload, lock)?,
        }
    } else if lock.as_ref().is_some_and(|i| !ours(i)) {
        (bg(lock)?, ServiceOutcome::NotTouched)
    } else if no_service {
        (bg(lock)?, ServiceOutcome::Skipped)
    } else {
        match service::detect().zip(home.as_deref()) {
            None => (bg(lock)?, ServiceOutcome::Unavailable),
            Some((m, h)) => {
                let file = service::unit_path(service::Which::Daemon, h, m);
                let text = std::fs::read_to_string(&file).ok();
                if service::classify(service::Which::Daemon, text.as_deref(), m, &exe, h)
                    == service::Existing::Foreign
                {
                    (bg(lock)?, ServiceOutcome::Foreign(file))
                } else {
                    match as_service(m, h, lock, &exe, &config, state, &log, reload) {
                        Ok(d) => (
                            d,
                            match m {
                                service::Manager::Systemd => ServiceOutcome::Systemd,
                                service::Manager::Launchd => ServiceOutcome::Launchd,
                            },
                        ),
                        // As if there were no service manager.
                        Err(e) => (bg(probe(state))?, ServiceOutcome::Failed(e)),
                    }
                }
            }
        }
    };

    Ok((daemon, service))
}

/// What [`remove`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Removed {
    /// A daemon of this copy was running and was stopped.
    pub stopped: bool,
    /// The service file irsync wrote, now removed.
    pub service_file: Option<PathBuf>,
    /// The Windows service irsync set up, now removed: its name.
    pub windows_service: Option<String>,
    /// What was left alone, and why, one line each.
    pub left: Vec<String>,
}

/// Takes the daemon role away: stops this copy's daemon and removes the
/// service irsync wrote for it. A service file irsync did not write, and a
/// daemon from another executable, are left alone. The keys stay.
pub fn remove(paths: &Paths, state: &Path) -> anyhow::Result<Removed> {
    let mut r = Removed::default();
    if super::scm::allowed() {
        let w = super::scm::remove(paths, state)?;
        r.stopped = w.stopped;
        r.windows_service = w.service;
        r.left = w.left;
    }
    let home = usable_home(irsync_engine::config::paths::home_dir());
    let exe = std::env::current_exe().context("finding this executable")?;
    if let (Some(m), Some(h)) = (irsync_engine::platform::service_manager(), home.as_deref()) {
        let file = service::unit_path(service::Which::Daemon, h, m);
        if let Ok(text) = std::fs::read_to_string(&file) {
            if service::classify(service::Which::Daemon, Some(&text), m, &exe, h)
                != service::Existing::Ours
            {
                r.left.push(format!(
                    "{} was not written by irsync; left it alone",
                    file.display()
                ));
            } else if service::detect().is_none() {
                r.left.push(format!(
                    "no systemd or launchd user session to stop the service in; left {} \
                     in place",
                    file.display()
                ));
            } else {
                r.stopped |= service::is_active(service::Which::Daemon, m);
                service::deactivate(service::Which::Daemon, m).map_err(anyhow::Error::msg)?;
                std::fs::remove_file(&file)
                    .with_context(|| format!("removing {}", file.display()))?;
                service::forget(m).map_err(anyhow::Error::msg)?;
                r.service_file = Some(file);
            }
        }
    }
    match probe(state) {
        Some(i) if i.pid != 0 && i.exe == exe => {
            stop_daemon(i.pid, state)?;
            r.stopped = true;
        }
        Some(LockInfo { exe, version, .. }) if !r.stopped => r.left.push(format!(
            "another irsync daemon is running here ({}, {version}); left it alone",
            exe.display()
        )),
        _ => {}
    }
    Ok(r)
}

/// The daemon without a service: started in the background, in a session
/// of its own, when the lock is free. A daemon of `ours` at this version is
/// left running (and told to reload when `reload`); one at another
/// version is restarted; any other is left alone.
fn background(
    lock: Option<LockInfo>,
    exe: &Path,
    paths: &Paths,
    state: &Path,
    log: &Path,
    reload: bool,
    ours: &dyn Fn(&LockInfo) -> bool,
) -> anyhow::Result<DaemonOutcome> {
    Ok(match lock {
        None => {
            start_daemon(exe, paths, state, log)?;
            DaemonOutcome::Started
        }
        Some(i) if ours(&i) => {
            if i.version == *LONG_VERSION && i.exe == exe && reload {
                if irsync_engine::platform::daemonize::RELOAD {
                    reload_daemon(i.pid)?;
                    DaemonOutcome::Reloaded
                } else {
                    // Windows: no reload, so started again on the new settings.
                    stop_daemon(i.pid, state)?;
                    start_daemon(exe, paths, state, log)?;
                    DaemonOutcome::Started
                }
            } else if i.version == *LONG_VERSION && i.exe == exe {
                DaemonOutcome::Running
            } else {
                stop_daemon(i.pid, state)?;
                start_daemon(exe, paths, state, log)?;
                DaemonOutcome::Restarted {
                    old_version: i.version,
                }
            }
        }
        Some(LockInfo { exe, version, .. }) => DaemonOutcome::Foreign { exe, version },
    })
}

/// The daemon as a user service of `m`. A service that runs this build is
/// left alone (and told to reload when `reload`). Otherwise the service is
/// prepared first, and only then is a daemon of ours that runs outside it
/// stopped, so a refusal (linger, say) leaves that daemon running. A
/// service that runs an older build is restarted. Waits for the lock as
/// [`start_daemon`] does; when it never comes, or the start fails, the
/// service is turned off again, so the background start that follows is
/// the only daemon. `lock`
/// is held by a daemon of ours, or by none.
#[allow(clippy::too_many_arguments)]
fn as_service(
    m: service::Manager,
    home: &Path,
    lock: Option<LockInfo>,
    exe: &Path,
    config: &Path,
    state: &Path,
    log: &Path,
    reload: bool,
) -> Result<DaemonOutcome, String> {
    let active = service::is_active(service::Which::Daemon, m);
    let current = |i: &LockInfo| i.exe == exe && i.version == *LONG_VERSION;
    if let Some(i) = lock.as_ref().filter(|i| active && current(i)) {
        if reload {
            reload_daemon(i.pid).map_err(|e| format!("{e:#}"))?;
            return Ok(DaemonOutcome::Reloaded);
        }
        return Ok(DaemonOutcome::Running);
    }
    service::prepare(service::Which::Daemon, m, home, exe, config, log)?;
    let outcome = match lock {
        Some(i) => {
            if !active {
                stop_daemon(i.pid, state).map_err(|e| format!("{e:#}"))?;
            }
            if current(&i) {
                // A background daemon of this build, moved into the service.
                DaemonOutcome::Started
            } else {
                DaemonOutcome::Restarted {
                    old_version: i.version,
                }
            }
        }
        None => DaemonOutcome::Started,
    };
    // The wait below knows the new daemon only by its record in the lock,
    // so one that a stopped daemon of this build left must not be there.
    clear_stopped(state).map_err(|e| format!("clearing the old daemon lock: {e}"))?;
    // Turned off again on a failure: `enable --now` may have enabled the
    // service before its start failed.
    let off = |mut e: String| {
        if let Err(off) = service::deactivate(service::Which::Daemon, m) {
            e.push_str(&format!(", and turning it off again failed: {off}"));
        }
        e
    };
    service::activate(service::Which::Daemon, m, home, active).map_err(off)?;
    let deadline = Instant::now() + DAEMON_WAIT;
    while !probe(state).is_some_and(|i| i.pid != 0 && current(&i)) {
        if Instant::now() >= deadline {
            return Err(off(format!(
                "the service did not start the daemon within {} s",
                DAEMON_WAIT.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(outcome)
}

/// The home directory for the user service: none unless it is absolute,
/// so nothing is ever looked up or written relative to the current
/// directory.
pub(super) fn usable_home(home: Option<PathBuf>) -> Option<PathBuf> {
    home.filter(|h| h.is_absolute())
}

/// Tells this copy's daemon `pid` to re-read its settings.
fn reload_daemon(pid: u32) -> anyhow::Result<()> {
    irsync_engine::platform::daemonize::send_reload(pid)
}

/// Tells this copy's daemon `pid` to stop (SIGTERM, or its stop event on
/// Windows) and waits for its lock to go.
fn stop_daemon(pid: u32, state: &Path) -> anyhow::Result<()> {
    irsync_engine::platform::daemonize::send_stop(pid)?;
    let deadline = Instant::now() + DAEMON_WAIT;
    while probe(state).is_some() {
        if Instant::now() >= deadline {
            bail!(
                "the old daemon (pid {pid}) did not stop within {} s",
                DAEMON_WAIT.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// The `exe daemon -vv` command line, without where its output goes.
fn daemon_command(exe: &Path, paths: &Paths) -> Command {
    let mut cmd = Command::new(exe);
    // `-vv`: info logs, as a service definition runs it; the default is warnings.
    cmd.args(["daemon", "-vv"]);
    // A long-lived background daemon must not quietly write TLS secrets or
    // a capture that were meant for one debugging run of the client.
    cmd.env_remove("SSLKEYLOGFILE").env_remove("IRSYNC_CAPTURE");
    if *paths != Paths::resolve(None) {
        cmd.arg("--config").arg(&paths.config);
    }
    cmd
}

/// Starts `exe daemon -vv --log-file log` in its own session and waits
/// until it holds the lock. What it prints before its log is open (and an
/// error it stops with) goes to [`err_path`], begun afresh each start so
/// it stays small.
fn start_daemon(exe: &Path, paths: &Paths, state: &Path, log: &Path) -> anyhow::Result<()> {
    irsync_engine::fs::private::create_dir_all(state)
        .with_context(|| format!("creating {}", state.display()))?;
    if let Some(dir) = log.parent().filter(|p| !p.as_os_str().is_empty()) {
        irsync_engine::fs::private::create_dir_all(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
    }
    let err = err_path(log);
    let _ = std::fs::remove_file(&err);
    // The output names files and peers: for the owner only.
    let out = irsync_engine::platform::daemonize::open_log(&err)
        .with_context(|| format!("opening {}", err.display()))?;
    let mut cmd = daemon_command(exe, paths);
    cmd.arg("--log-file").arg(log);
    cmd.stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    let (mut child, bound) = irsync_engine::platform::daemonize::spawn_detached(&mut cmd)
        .with_context(|| format!("starting {} daemon", exe.display()))?;
    if bound {
        eprintln!(
            "irsync: warning: this session does not let the daemon leave it, so the daemon \
             stops when the session ends; run setup without --no-service to make it a service"
        );
    }
    let pid = child.id();
    let deadline = Instant::now() + DAEMON_WAIT;
    loop {
        if probe(state).is_some_and(|i| i.pid == pid) {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            bail!(
                "the daemon exited ({status}) before it was ready; the end of {}:\n{}\n(its log: {})",
                err.display(),
                tail(&err, 0, 20),
                log.display()
            );
        }
        if Instant::now() >= deadline {
            bail!(
                "the daemon (pid {pid}) was not ready within {} s; see {}",
                DAEMON_WAIT.as_secs(),
                log.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The last `n` lines of `path` written after byte `from`.
fn tail(path: &Path, from: u64, n: usize) -> String {
    let mut text = String::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = f.seek(SeekFrom::Start(from));
        let mut bytes = Vec::new();
        let _ = f.read_to_end(&mut bytes);
        text = String::from_utf8_lossy(&bytes).into_owned();
    }
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn err_file_sits_beside_the_log() {
        let dir = Path::new("/s");
        assert_eq!(err_path(&dir.join("daemon.log")), dir.join("daemon.err"));
    }

    /// A relative `$HOME` is no home: nothing is looked up or removed
    /// relative to the current directory. Unix only: `/home/u` is no
    /// absolute path on Windows.
    #[cfg(unix)]
    #[test]
    fn relative_home_is_no_home() {
        assert_eq!(usable_home(Some(PathBuf::from("relative/home"))), None);
        assert_eq!(usable_home(Some(PathBuf::from(""))), None);
        assert_eq!(usable_home(None), None);
        assert_eq!(
            usable_home(Some(PathBuf::from("/home/u"))),
            Some(PathBuf::from("/home/u"))
        );
    }

    #[test]
    fn daemon_never_inherits_capture_or_key_log() {
        // The daemon outlives this ssh session; a capture or TLS key log
        // meant for one debugging run must not follow it.
        let cmd = daemon_command(Path::new("irsync"), &Paths::resolve(None));
        let envs: Vec<_> = cmd.get_envs().collect();
        for var in ["SSLKEYLOGFILE", "IRSYNC_CAPTURE"] {
            assert!(
                envs.contains(&(std::ffi::OsStr::new(var), None)),
                "{var} is not removed: {envs:?}"
            );
        }
    }
}
