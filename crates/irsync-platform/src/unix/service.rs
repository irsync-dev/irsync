//! Windows services (ADR-0071), which Unix does not have: a service
//! manager there runs `irsync daemon` itself. Each call fails, or says
//! there is nothing, so the code that uses them compiles everywhere.

use std::ffi::OsString;
use std::time::Duration;

pub use crate::service_types::*;

/// This system has no Windows services.
pub const SERVICES: bool = false;

const NONE: &str = "Windows services exist only on Windows";

/// Fails: only Windows runs the daemon through a service manager's own
/// entry point.
pub fn run_service(_body: impl FnOnce() -> i32 + Send + 'static) -> anyhow::Result<i32> {
    anyhow::bail!("this command runs the daemon as a Windows service; elsewhere use irsync daemon")
}

/// Does nothing: there is no service manager to tell.
pub fn ready() {}

/// Fails: no Windows services here.
pub fn install_service(_spec: &ServiceSpec) -> anyhow::Result<()> {
    anyhow::bail!(NONE)
}

/// Fails: no Windows services here.
pub fn start_service(_name: &str) -> anyhow::Result<()> {
    anyhow::bail!(NONE)
}

/// None: no Windows services here.
pub fn service_status(_name: &str) -> anyhow::Result<Option<ServiceStatusInfo>> {
    Ok(None)
}

/// Fails: no Windows services here.
pub fn wait_for_service(
    _name: &str,
    _state: ServiceRunState,
    _timeout: Duration,
) -> anyhow::Result<ServiceStatusInfo> {
    anyhow::bail!(NONE)
}

/// Fails: no Windows services here.
pub fn stop_service(_name: &str, _timeout: Duration) -> anyhow::Result<u32> {
    anyhow::bail!(NONE)
}

/// Nothing to remove: no Windows services here.
pub fn remove_service(_name: &str, _timeout: Duration) -> anyhow::Result<()> {
    Ok(())
}

/// None: no Windows services here.
pub fn service_command_line(_name: &str) -> anyhow::Result<Option<OsString>> {
    Ok(None)
}

/// Whether this process runs as root.
pub fn is_elevated() -> bool {
    super::euid() == 0
}

/// Never refused here: there is no prompt.
pub const PROMPT_REFUSED: i32 = 1223;

/// Fails: only Windows asks for an admin's rights this way.
pub fn run_as_admin(
    _program: &std::path::Path,
    _args: &[OsString],
    _show: bool,
) -> std::io::Result<u32> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// None: only Windows has these services.
pub fn list_services() -> anyhow::Result<Vec<String>> {
    Ok(Vec::new())
}

/// None: only Windows has these services.
pub fn service_account_name(_name: &str) -> anyhow::Result<Option<String>> {
    Ok(None)
}

/// Fails: only Windows names its users by SID.
pub fn current_user_sid() -> anyhow::Result<String> {
    anyhow::bail!(NONE)
}

/// Fails: only Windows names its users by SID.
pub fn account_sid(_account: &str) -> anyhow::Result<String> {
    anyhow::bail!(NONE)
}

/// Fails: only Windows checks a password this way.
pub fn check_password(_user: &str, _password: &str) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
