//! The web admin as a user service beside the daemon's (ADR-0059):
//! `irsync setup --web-admin=yes` writes and starts it, `--web-admin=no`
//! stops and removes it. Outside a service manager, or with
//! `--no-service`, it is not started: `irsync web-admin` runs it.

use std::path::{Path, PathBuf};

use anyhow::Context;

use super::{Existing, Manager, Which};

/// What became of the web admin's service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebOutcome {
    /// Started now, by `m`.
    Started(Manager),
    /// It ran, and was restarted on this build.
    Restarted(Manager),
    /// `--no-service`: not started.
    Skipped,
    /// No service manager to run it.
    Unavailable,
    /// A service file irsync did not write is there; left alone.
    Foreign(PathBuf),
    /// The manager refused, with this error.
    Failed(String),
}

/// Where launchd's agent writes the web admin's output.
pub fn log_path(state: &Path) -> PathBuf {
    state.join("web-admin.log")
}

fn home() -> Option<PathBuf> {
    super::daemon::usable_home(irsync_engine::config::paths::home_dir())
}

/// Runs the web admin for `config` as a user service, restarting one
/// that runs, so it runs this build. `state` is the state directory.
pub fn run(config: &Path, state: &Path, no_service: bool) -> anyhow::Result<WebOutcome> {
    if no_service {
        return Ok(WebOutcome::Skipped);
    }
    let Some((m, h)) = super::detect().zip(home()) else {
        return Ok(WebOutcome::Unavailable);
    };
    let exe = std::env::current_exe().context("finding this executable")?;
    let config =
        std::path::absolute(config).with_context(|| format!("finding {}", config.display()))?;
    let file = super::unit_path(Which::WebAdmin, &h, m);
    let text = std::fs::read_to_string(&file).ok();
    if super::classify(Which::WebAdmin, text.as_deref(), m, &exe, &h) == Existing::Foreign {
        return Ok(WebOutcome::Foreign(file));
    }
    let active = super::is_active(Which::WebAdmin, m);
    let result = super::prepare(Which::WebAdmin, m, &h, &exe, &config, &log_path(state))
        .and_then(|()| super::activate(Which::WebAdmin, m, &h, active));
    Ok(match result {
        Ok(()) if active => WebOutcome::Restarted(m),
        Ok(()) => WebOutcome::Started(m),
        Err(e) => WebOutcome::Failed(e),
    })
}

/// Restarts the web admin's service when it runs: after its password
/// was reset, so it prints a new code. Returns whether it did.
pub fn restart() -> anyhow::Result<bool> {
    let Some((m, h)) = super::detect().zip(home()) else {
        return Ok(false);
    };
    if !super::is_active(Which::WebAdmin, m) {
        return Ok(false);
    }
    super::activate(Which::WebAdmin, m, &h, true).map_err(anyhow::Error::msg)?;
    Ok(true)
}

/// Stops the web admin's service and removes the file irsync wrote for
/// it. Returns that file, when there was one; a file irsync did not
/// write is left alone, with a line saying so.
pub fn remove() -> anyhow::Result<(Option<PathBuf>, Vec<String>)> {
    let mut left = Vec::new();
    let Some((m, h)) = irsync_engine::platform::service_manager().zip(home()) else {
        return Ok((None, left));
    };
    let file = super::unit_path(Which::WebAdmin, &h, m);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Ok((None, left));
    };
    let exe = std::env::current_exe().context("finding this executable")?;
    if super::classify(Which::WebAdmin, Some(&text), m, &exe, &h) != Existing::Ours {
        left.push(format!(
            "{} was not written by irsync; left it alone",
            file.display()
        ));
        return Ok((None, left));
    }
    if super::detect().is_none() {
        left.push(format!(
            "no systemd or launchd user session to stop the web admin in; left {} in place",
            file.display()
        ));
        return Ok((None, left));
    }
    super::deactivate(Which::WebAdmin, m).map_err(anyhow::Error::msg)?;
    std::fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
    super::forget(m).map_err(anyhow::Error::msg)?;
    Ok((Some(file), left))
}
