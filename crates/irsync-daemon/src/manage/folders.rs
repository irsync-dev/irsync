//! The admin folder picker (ADR-0059): the folders directly inside a
//! path, for a client with `admin = "rw"`. Only under `[daemon]
//! browse_roots`, links resolved; never a folder an export may not be
//! (one that holds irsync's own folders, or in a container one not
//! mounted from outside), and nothing in the state directory. A path it will not look into gets the same answer as one
//! that does not exist.

use std::path::{Path, PathBuf};

use irsync_engine::manage::own_folders::OwnFolders;
use irsync_proto::v1::Folders;

/// At most this many names in one answer; `more` says there were others.
pub const MAX_FOLDERS: usize = 5000;

/// `p` with a leading `~` as `home`; `None` when that leaves it relative
/// (no home, or not absolute as written).
fn expand(p: &str, home: Option<&Path>) -> Option<PathBuf> {
    Some(PathBuf::from(super::admin::under(p, home))).filter(|p| p.is_absolute())
}

/// Where `p` really is, links followed; `None` when it does not exist.
fn real(p: &Path) -> Option<PathBuf> {
    irsync_engine::platform::native_path(p)
        .and_then(|n| std::fs::canonicalize(&*n))
        .ok()
}

/// The answer to `ReadFolders { path }`: the roots, and with a `path` the
/// folders directly inside it that could be exported. The error is the
/// refusal's text.
pub fn list(
    path: &str,
    roots: &[PathBuf],
    home: Option<&Path>,
    own: &OwnFolders,
) -> Result<Folders, String> {
    let roots: Vec<PathBuf> = roots
        .iter()
        .filter_map(|r| expand(&r.to_string_lossy(), home))
        .collect();
    let mut reply = Folders {
        roots: roots
            .iter()
            .map(|r| r.to_string_lossy().into_owned())
            .collect(),
        ..Folders::default()
    };
    if path.is_empty() {
        return Ok(reply);
    }
    let missing = || format!("no folder {path} to look into");
    let full = expand(path, home).ok_or_else(missing)?;
    let at = real(&full).ok_or_else(missing)?;
    let real_roots: Vec<PathBuf> = roots.iter().filter_map(|r| real(r)).collect();
    let under_a_root = |p: &Path| real_roots.iter().any(|r| p.starts_with(r));
    if !at.is_dir() || !under_a_root(&at) || own.in_state(&at) {
        return Err(missing());
    }
    let entries = std::fs::read_dir(&at).map_err(|e| {
        tracing::warn!("admin: reading {}: {e}", at.display());
        missing()
    })?;
    let mut names = Vec::new();
    for entry in entries.flatten() {
        // A name that is not UTF-8 cannot be written in the config file.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(target) = real(&at.join(&name)) else {
            continue;
        };
        if target.is_dir() && under_a_root(&target) && own.check(&target).is_ok() {
            names.push(name);
        }
    }
    names.sort();
    reply.more = names.len() > MAX_FOLDERS;
    names.truncate(MAX_FOLDERS);
    reply.names = names;
    reply.path = full.to_string_lossy().into_owned();
    Ok(reply)
}
