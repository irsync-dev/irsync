//! The daemon as a Windows service (ADR-0071): run inside the Service
//! Control Manager (SCM), and the SCM calls that install, start, stop and
//! remove one.
//!
//! [`run_service`] hands the main thread to the SCM's dispatcher, which
//! calls `service_main` on a thread of its own. That thread runs the body,
//! which builds the Tokio runtime itself: the runtime never wraps the
//! dispatcher. A stop or pre-shutdown request from the SCM ends
//! [`crate::stop_signal`], in place of the console events, which a service
//! must not listen for: a log-off event from any user would stop it.

use std::ffi::{OsStr, OsString};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceSidType, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_dispatcher;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

/// What the service runs: the daemon, returning its exit code.
type Body = Box<dyn FnOnce() -> i32 + Send>;

/// The body [`run_service`] was given, taken once by `service_main`.
static BODY: Mutex<Option<Body>> = Mutex::new(None);

/// Set when `service_main` starts: what the SCM's stop request sends on.
/// Its presence is what says this process runs as a service.
static STOP: OnceLock<tokio::sync::watch::Sender<bool>> = OnceLock::new();

/// Where the service stands, and its handle to report that to the SCM. One
/// lock, so a late "stop pending" never follows "stopped".
static STATUS: Mutex<Option<Status>> = Mutex::new(None);

struct Status {
    handle: service_control_handler::ServiceStatusHandle,
    phase: Phase,
    checkpoint: u32,
}

/// In the order a service goes through them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Starting,
    Running,
    Stopping,
    Stopped,
}

/// How long the SCM is told to wait between two reports while the service
/// starts or stops; the stop is reported again well before that.
const WAIT_HINT: Duration = Duration::from_secs(30);

/// How often a stop that takes a while is reported again.
const STOP_REPORT_EVERY: Duration = Duration::from_secs(5);

/// `ERROR_FAILED_SERVICE_CONTROLLER_CONNECT`: run by hand, not by the SCM.
const NOT_FROM_SCM: i32 = 1063;

windows_service::define_windows_service!(ffi_service_main, service_main);

/// Runs `body` as the service the SCM started this process for, and
/// returns its exit code once the service has stopped. Fails at once when
/// the SCM did not start this process.
pub fn run_service(body: impl FnOnce() -> i32 + Send + 'static) -> anyhow::Result<i32> {
    *BODY.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(body));
    // The name is ignored for a service that has a process of its own.
    match service_dispatcher::start("irsync", ffi_service_main) {
        Ok(()) => Ok(EXIT.get().copied().unwrap_or(1)),
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NOT_FROM_SCM) => bail!(
            "this command is run by Windows' service manager, not by hand: \
             use irsync daemon, or irsync setup --daemon=yes"
        ),
        Err(e) => Err(anyhow!(e).context("connecting to Windows' service manager")),
    }
}

/// The body's exit code, for [`run_service`] to return.
static EXIT: OnceLock<i32> = OnceLock::new();

fn service_main(args: Vec<OsString>) {
    // The SCM passes the service's name first.
    let name = args.into_iter().next().unwrap_or_else(|| "irsync".into());
    let stop = STOP.get_or_init(|| tokio::sync::watch::channel(false).0);
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Preshutdown => {
            stop.send_replace(true);
            begin_stop();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    // Without a handle there is nobody to report to; the SCM sees the
    // service fail to start.
    let Ok(handle) = service_control_handler::register(&name, handler) else {
        return;
    };
    *STATUS.lock().unwrap_or_else(PoisonError::into_inner) = Some(Status {
        handle,
        phase: Phase::Starting,
        checkpoint: 0,
    });
    report(Phase::Starting, ServiceExitCode::NO_ERROR);

    let body = BODY.lock().unwrap_or_else(PoisonError::into_inner).take();
    let code = body.map_or(1, |body| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).unwrap_or(101)
    });
    let _ = EXIT.set(code);
    let exit = match u32::try_from(code) {
        Ok(0) => ServiceExitCode::NO_ERROR,
        Ok(n) => ServiceExitCode::ServiceSpecific(n),
        Err(_) => ServiceExitCode::ServiceSpecific(1),
    };
    report(Phase::Stopped, exit);
}

/// Sets the service's phase and reports it, with a new checkpoint while it
/// starts or stops. Nothing changes once it has stopped.
fn report(phase: Phase, exit_code: ServiceExitCode) {
    let mut guard = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(status) = guard.as_mut() else { return };
    if status.phase == Phase::Stopped
        || (status.phase == Phase::Stopping && phase < Phase::Stopping)
    {
        return;
    }
    status.phase = phase;
    let (current_state, controls_accepted, pending) = match phase {
        Phase::Starting => (
            ServiceState::StartPending,
            ServiceControlAccept::empty(),
            true,
        ),
        Phase::Running => (
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::PRESHUTDOWN,
            false,
        ),
        Phase::Stopping => (
            ServiceState::StopPending,
            ServiceControlAccept::empty(),
            true,
        ),
        Phase::Stopped => (ServiceState::Stopped, ServiceControlAccept::empty(), false),
    };
    status.checkpoint = if pending { status.checkpoint + 1 } else { 0 };
    let _ = status.handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted,
        exit_code,
        checkpoint: status.checkpoint,
        wait_hint: if pending { WAIT_HINT } else { Duration::ZERO },
        process_id: None,
    });
}

/// Reports "stop pending" now, and again every few seconds from a thread
/// of its own until the service has stopped, so the SCM sees the stop
/// progress however long the daemon takes.
fn begin_stop() {
    let first = {
        let guard = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().is_some_and(|s| s.phase < Phase::Stopping)
    };
    report(Phase::Stopping, ServiceExitCode::NO_ERROR);
    if !first {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("service-stop".into())
        .spawn(|| loop {
            std::thread::sleep(STOP_REPORT_EVERY);
            let guard = STATUS.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.as_ref().is_none_or(|s| s.phase == Phase::Stopped) {
                return;
            }
            drop(guard);
            report(Phase::Stopping, ServiceExitCode::NO_ERROR);
        });
}

/// Tells the SCM the service is running and may be asked to stop. Called
/// by the daemon once it holds its lock and listens. Does nothing outside
/// a service.
pub fn ready() {
    report(Phase::Running, ServiceExitCode::NO_ERROR);
}

/// When this process runs as a service: what turns true when the SCM asks
/// it to stop. `None` otherwise.
pub(crate) fn stop_requested() -> Option<tokio::sync::watch::Receiver<bool>> {
    STOP.get().map(tokio::sync::watch::Sender::subscribe)
}

// ---------------------------------------------------------------------------
// Installing, controlling and removing a service, through the SCM. Each
// needs an admin, except what the service's own rights allow its user.

pub use crate::service_types::*;

/// This system has Windows services.
pub const SERVICES: bool = true;

fn manager(access: ServiceManagerAccess) -> anyhow::Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access)
        .context("opening Windows' service manager (this needs an admin)")
}

/// Installs `spec`: started automatically at boot, a little after the
/// rest; restarted 5 s, 30 s and 60 s after a failure, also one that
/// exits with an error, the count reset after a day; 30 s to stop before
/// the machine shuts down. Its `controller` may start, stop and query it
/// without an admin (ADR-0071, 2). Not started.
pub fn install_service(spec: &ServiceSpec) -> anyhow::Result<()> {
    let (account_name, account_password) = match &spec.account {
        ServiceAccount::Virtual => (Some(format!(r"NT SERVICE\{}", spec.name).into()), None),
        ServiceAccount::User { name, password } => {
            super::native::add_account_right(name, "SeServiceLogonRight")
                .with_context(|| format!("giving {name} the right to log on as a service"))?;
            (Some(name.into()), Some(password.into()))
        }
    };
    let info = ServiceInfo {
        name: spec.name.into(),
        display_name: spec.display_name.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: spec.program.to_path_buf(),
        launch_arguments: spec.args.clone(),
        dependencies: vec![],
        account_name,
        account_password,
    };
    let scm = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let service = scm
        .create_service(
            &info,
            // Restart actions need START as well.
            ServiceAccess::CHANGE_CONFIG | ServiceAccess::START | ServiceAccess::DELETE,
        )
        .with_context(|| format!("creating the service {}", spec.name))?;
    let set_up = || -> windows_service::Result<()> {
        service.set_description(spec.description)?;
        service.set_delayed_auto_start(true)?;
        service.set_preshutdown_timeout(Duration::from_secs(30))?;
        service.set_config_service_sid_info(ServiceSidType::Unrestricted)?;
        let restart = |secs| ServiceAction {
            action_type: ServiceActionType::Restart,
            delay: Duration::from_secs(secs),
        };
        service.update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 60 * 60)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![restart(5), restart(30), restart(60)]),
        })?;
        service.set_failure_actions_on_non_crash_failures(true)
    };
    let set_up = set_up().map_err(anyhow::Error::from).and_then(|()| {
        let Some(sid) = spec.controller else {
            return Ok(());
        };
        super::native::let_control_service(spec.name, sid)
            .with_context(|| format!("letting the user {sid} start and stop it"))
    });
    if let Err(e) = set_up {
        let _ = service.delete();
        return Err(e.context(format!("setting up the service {}", spec.name)));
    }
    Ok(())
}

/// Starts the service `name`, without waiting for it to run.
pub fn start_service(name: &str) -> anyhow::Result<()> {
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    let service = scm
        .open_service(name, ServiceAccess::START)
        .with_context(|| format!("opening the service {name}"))?;
    service
        .start::<&OsStr>(&[])
        .with_context(|| format!("starting the service {name}"))
}

/// The state of the service `name`; `None` when there is none.
pub fn service_status(name: &str) -> anyhow::Result<Option<ServiceStatusInfo>> {
    /// `ERROR_SERVICE_DOES_NOT_EXIST`.
    const NO_SERVICE: i32 = 1060;
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    let service = match scm.open_service(name, ServiceAccess::QUERY_STATUS) {
        Ok(s) => s,
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NO_SERVICE) => {
            return Ok(None)
        }
        Err(e) => return Err(anyhow!(e).context(format!("opening the service {name}"))),
    };
    let status = service
        .query_status()
        .with_context(|| format!("asking the state of the service {name}"))?;
    Ok(Some(ServiceStatusInfo {
        state: match status.current_state {
            ServiceState::Stopped => ServiceRunState::Stopped,
            ServiceState::StartPending => ServiceRunState::Starting,
            ServiceState::Running => ServiceRunState::Running,
            ServiceState::StopPending => ServiceRunState::Stopping,
            _ => ServiceRunState::Other,
        },
        exit_code: match status.exit_code {
            ServiceExitCode::Win32(n) | ServiceExitCode::ServiceSpecific(n) => n,
        },
    }))
}

/// Waits up to `timeout` for the service `name` to reach `state`; its
/// status then. An error when it does not, or when it stops on the way.
pub fn wait_for_service(
    name: &str,
    state: ServiceRunState,
    timeout: Duration,
) -> anyhow::Result<ServiceStatusInfo> {
    let end = Instant::now() + timeout;
    loop {
        let status = service_status(name)?.ok_or_else(|| anyhow!("there is no service {name}"))?;
        if status.state == state {
            return Ok(status);
        }
        if status.state == ServiceRunState::Stopped {
            bail!(
                "the service {name} stopped, with exit code {}",
                status.exit_code
            );
        }
        if Instant::now() >= end {
            bail!(
                "the service {name} is {:?} after {timeout:?}, not {state:?}",
                status.state
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Asks the service `name` to stop, and waits up to `timeout` for it to;
/// its exit code. One that is stopped already gives its last.
pub fn stop_service(name: &str, timeout: Duration) -> anyhow::Result<u32> {
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    let service = scm
        .open_service(name, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS)
        .with_context(|| format!("opening the service {name}"))?;
    let status = service
        .query_status()
        .with_context(|| format!("asking the state of the service {name}"))?;
    /// `ERROR_SERVICE_NOT_ACTIVE`: it stopped in the meantime.
    const NOT_ACTIVE: i32 = 1062;
    /// `ERROR_SERVICE_CANNOT_ACCEPT_CTRL`: still starting or stopping.
    const BUSY: i32 = 1061;
    let end = Instant::now() + timeout;
    if status.current_state != ServiceState::Stopped {
        loop {
            match service.stop() {
                Ok(_) => break,
                Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NOT_ACTIVE) => {
                    break
                }
                Err(windows_service::Error::Winapi(e))
                    if e.raw_os_error() == Some(BUSY) && Instant::now() < end =>
                {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => return Err(anyhow!(e).context(format!("stopping the service {name}"))),
            }
        }
    }
    loop {
        let status = service_status(name)?.ok_or_else(|| anyhow!("there is no service {name}"))?;
        if status.state == ServiceRunState::Stopped {
            return Ok(status.exit_code);
        }
        if Instant::now() >= end {
            bail!("the service {name} did not stop within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Stops the service `name` if it runs, removes it, and waits up to
/// `timeout` until Windows has: a deleted service is only marked, and goes
/// once nothing holds it open. Nothing to do when there is none.
pub fn remove_service(name: &str, timeout: Duration) -> anyhow::Result<()> {
    if service_status(name)?.is_none() {
        return Ok(());
    }
    stop_service(name, timeout)?;
    {
        let scm = manager(ServiceManagerAccess::CONNECT)?;
        let service = scm
            .open_service(name, ServiceAccess::DELETE)
            .with_context(|| format!("opening the service {name}"))?;
        service
            .delete()
            .with_context(|| format!("removing the service {name}"))?;
    }
    let end = Instant::now() + timeout;
    while service_status(name)?.is_some() {
        if Instant::now() >= end {
            bail!(
                "the service {name} is marked for removal, but still there after {timeout:?}: \
                 something holds it open, such as the Services window"
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// The command line the service `name` runs, as Windows keeps it (the
/// program, quoted, then its arguments); `None` when there is no such
/// service.
pub fn service_command_line(name: &str) -> anyhow::Result<Option<OsString>> {
    /// `ERROR_SERVICE_DOES_NOT_EXIST`.
    const NO_SERVICE: i32 = 1060;
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    let service = match scm.open_service(name, ServiceAccess::QUERY_CONFIG) {
        Ok(s) => s,
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NO_SERVICE) => {
            return Ok(None)
        }
        Err(e) => return Err(anyhow!(e).context(format!("opening the service {name}"))),
    };
    let config = service
        .query_config()
        .with_context(|| format!("reading the settings of the service {name}"))?;
    Ok(Some(config.executable_path.into_os_string()))
}

/// Whether this process runs with an admin's full rights: elevated, or
/// started by an admin where UAC is off.
pub fn is_elevated() -> bool {
    super::native::token_is_elevated().unwrap_or(false)
}

/// `ERROR_CANCELLED`: the user said no to Windows' admin prompt.
pub const PROMPT_REFUSED: i32 = 1223;

/// Runs `program` with `args` with an admin's rights, which Windows asks
/// the user for, and waits for it: its exit code. Needs a desktop to show
/// the prompt on. Its console window shows only when `show`, for a copy
/// that asks something.
pub fn run_as_admin(
    program: &std::path::Path,
    args: &[OsString],
    show: bool,
) -> std::io::Result<u32> {
    super::native::run_as_admin(program, &command_line(args), show)
}

/// `args` as one Windows command line, each quoted the way programs
/// built with the C runtime, Rust's included, split them again.
pub fn command_line(args: &[OsString]) -> String {
    let mut out = String::new();
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let arg = arg.to_string_lossy();
        if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
            out.push_str(&arg);
            continue;
        }
        out.push('"');
        let mut backslashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => backslashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                    out.push('"');
                    backslashes = 0;
                }
                c => {
                    out.extend(std::iter::repeat_n('\\', backslashes));
                    out.push(c);
                    backslashes = 0;
                }
            }
        }
        out.extend(std::iter::repeat_n('\\', backslashes * 2));
        out.push('"');
    }
    out
}

/// The names of every service on this machine.
pub fn list_services() -> anyhow::Result<Vec<String>> {
    super::native::list_services().context("listing Windows' services")
}

/// The account the service `name` runs as, or `None` when there is no
/// such service.
pub fn service_account_name(name: &str) -> anyhow::Result<Option<String>> {
    /// `ERROR_SERVICE_DOES_NOT_EXIST`.
    const NO_SERVICE: i32 = 1060;
    let scm = manager(ServiceManagerAccess::CONNECT)?;
    let service = match scm.open_service(name, ServiceAccess::QUERY_CONFIG) {
        Ok(s) => s,
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NO_SERVICE) => {
            return Ok(None)
        }
        Err(e) => return Err(anyhow!(e).context(format!("opening the service {name}"))),
    };
    let config = service
        .query_config()
        .with_context(|| format!("reading the settings of the service {name}"))?;
    Ok(Some(
        config
            .account_name
            .map(|a| a.to_string_lossy().into_owned())
            .unwrap_or_default(),
    ))
}

/// The SID of the user this process runs as, as text (`S-1-5-21-...`).
pub fn current_user_sid() -> anyhow::Result<String> {
    super::native::current_user_sid().context("finding your account's id (SID)")
}

/// The SID of `account` (`COMPUTER\\NAME`), as text (`S-1-5-21-...`).
pub fn account_sid(account: &str) -> anyhow::Result<String> {
    super::native::account_sid(account)
        .with_context(|| format!("finding the id (SID) of the account {account}"))
}

/// Whether `password` is the password of this machine's account `user`.
pub fn check_password(user: &str, password: &str) -> std::io::Result<()> {
    super::native::check_password(user, password)
}

#[cfg(test)]
mod tests {
    use super::command_line;
    use std::ffi::OsString;

    fn line(args: &[&str]) -> String {
        command_line(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn the_list_of_services_has_windows_own() {
        let names = super::list_services().unwrap();
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case("EventLog")),
            "{names:?}"
        );
    }

    #[test]
    fn this_user_has_a_sid() {
        let sid = super::current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    /// The SID goes into a security descriptor's text, so anything that is
    /// not one is refused before a service is opened.
    #[test]
    fn only_a_sid_is_let_at_a_service() {
        for bad in ["", "S-1-", "Everyone", "WD", "S-1-5-32-545)(A;;GA;;;WD"] {
            let err = crate::windows::native::let_control_service("EventLog", bad).unwrap_err();
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::InvalidInput,
                "{bad:?}: {err}"
            );
        }
    }

    #[test]
    fn command_lines_quote_what_needs_it() {
        assert_eq!(line(&["a", "b"]), "a b");
        assert_eq!(line(&["C:\\Program Files\\x"]), "\"C:\\Program Files\\x\"");
        assert_eq!(line(&[""]), "\"\"");
        assert_eq!(line(&["a\"b"]), "\"a\\\"b\"");
        assert_eq!(line(&["d e\\"]), "\"d e\\\\\"");
    }
}
