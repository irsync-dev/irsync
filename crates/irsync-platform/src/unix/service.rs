//! Windows services (ADR-0071), which Unix does not have: a service
//! manager there runs `irsync daemon` itself.

/// Fails: only Windows runs the daemon through a service manager's own
/// entry point.
pub fn run_service(_body: impl FnOnce() -> i32 + Send + 'static) -> anyhow::Result<i32> {
    anyhow::bail!("this command runs the daemon as a Windows service; elsewhere use irsync daemon")
}

/// Does nothing: there is no service manager to tell.
pub fn ready() {}
