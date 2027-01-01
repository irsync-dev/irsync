//! `irsync health`: whether the daemon and the panel of this machine run
//! and answer, as an exit code, for a container's health check (#1322).

use std::path::Path;

use anyhow::{bail, Context};
use irsync_engine::config::file::Config;
use irsync_engine::config::settings::Settings;

use super::{file_paths, id_path, IdRole};
use crate::cli::{FilesArgs, LogArgs};

/// Exits 0 when all that is set up here is well, else 1. Each part says
/// how it is, on a line of its own.
pub fn run(log: LogArgs, f: &FilesArgs) -> i32 {
    let settings = match Config::load(&file_paths(f)) {
        Ok(c) => c.settings,
        Err(e) => {
            eprintln!("irsync health: {e:#}");
            return 1;
        }
    };
    let mut checks = vec![("the daemon", daemon(&settings.state_dir))];
    // A machine without the panel is well without it.
    if id_path(f, &settings, IdRole::Panel)
        .symlink_metadata()
        .is_ok()
    {
        checks.push(("the panel", panel(&settings)));
    }
    let mut code = 0;
    for (name, result) in checks {
        match result {
            Ok(()) if log.quiet => {}
            Ok(()) => println!("{name}: ok"),
            Err(e) => {
                eprintln!("irsync health: {name}: {e:#}");
                code = 1;
            }
        }
    }
    code
}

/// The daemon holds its lock, and has written where it listens: it does
/// that once it takes connections.
fn daemon(state: &Path) -> anyhow::Result<()> {
    let Some(lock) = irsync_daemon::daemon_lock::probe(state) else {
        bail!("it is not running");
    };
    match irsync_daemon::daemon_addr::read(state) {
        Some(at) if at.pid == lock.pid && !at.addrs.is_empty() => Ok(()),
        _ => bail!("it runs, but does not take connections yet"),
    }
}

fn panel(settings: &Settings) -> anyhow::Result<()> {
    tokio::runtime::Runtime::new()
        .context("starting the check")?
        .block_on(irsync_web::health::check(&settings.state_dir))
}
