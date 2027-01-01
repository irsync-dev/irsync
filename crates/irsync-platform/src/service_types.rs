//! What the Windows service calls (ADR-0071) take and give, on every
//! system, so the code that uses them compiles everywhere; only Windows
//! has services to run them on.

use std::ffi::OsString;
use std::path::Path;

/// Who a service runs as.
pub enum ServiceAccount {
    /// Its own virtual account, `NT SERVICE\\NAME`: no password.
    Virtual,
    /// A user's account (`MACHINE\\name`, or `.\\name` for a local one),
    /// with its password, which the SCM keeps. The account is given the
    /// right to log on as a service.
    User { name: String, password: String },
}

/// A service to install.
pub struct ServiceSpec<'a> {
    /// The service's name, which is also its virtual account's.
    pub name: &'a str,
    pub display_name: &'a str,
    /// Its description, which holds the marker that says irsync wrote it.
    pub description: &'a str,
    pub program: &'a Path,
    pub args: Vec<OsString>,
    pub account: ServiceAccount,
    /// The SID, as text (`S-1-5-21-...`), of the user who may start, stop
    /// and query the service without an admin: the one who set it up.
    /// Without one, only those Windows lets anyway, admins and the system.
    pub controller: Option<&'a str>,
}

/// What [`service_status`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceRunState {
    Stopped,
    Starting,
    Running,
    Stopping,
    /// Paused, or about to be.
    Other,
}

/// A service's state and the exit code it reported last: its own code
/// when it set one, else the Win32 error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceStatusInfo {
    pub state: ServiceRunState,
    pub exit_code: u32,
}
