//! A daemon started in the background (`irsync ssh-setup`), and told by
//! its pid to reload or to stop: not available on Windows yet. Each entry
//! point that can fail does, with a plain message.

use std::fs::File;
use std::path::Path;
use std::process::Command;

/// What every entry point says.
const NOT_YET: &str =
    "starting and signalling a background daemon (ssh setup) is not available on Windows yet";

/// Not on Windows yet.
pub fn send_reload(_pid: u32) -> anyhow::Result<()> {
    anyhow::bail!(NOT_YET)
}

/// Not on Windows yet.
pub fn send_stop(_pid: u32) -> anyhow::Result<()> {
    anyhow::bail!(NOT_YET)
}

/// Opens the daemon's log `log` to append to, made if missing. Windows
/// has no modes; the file takes the folder's permissions.
pub fn open_log(log: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
}

/// Does nothing: no daemon is started in the background on Windows yet.
pub fn new_session(_cmd: &mut Command) {}
