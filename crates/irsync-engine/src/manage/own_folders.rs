//! Exports never hold irsync's own files (ADR-0059): the folder of the
//! config file, the folders of the keys and the state directory. A device
//! with read access to a folder that holds the daemon's key could copy it,
//! and one that can write there could rewrite the grants. So an export may
//! not hold any of these folders, and may not lie inside the state
//! directory, whose files the daemon reads back as it runs (the index,
//! the daemon lock, its address). Lying inside the config or a key folder
//! gives a device nothing it should not have, and a config file kept
//! beside the user's own folders (`--config /srv/irsync.toml`) must not
//! stop `/srv/photos` from being shared.
//!
//! Paths are compared where they really lead: the deepest part that exists
//! is resolved (links followed, as the daemon follows them), and the rest
//! is taken as written.

use super::container::HostMounts;
use super::ManageError;
use crate::config::settings::Settings;
use std::path::{Component, Path, PathBuf};

/// One of irsync's own folders.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Own {
    /// As configured, made absolute: what messages name.
    shown: PathBuf,
    /// Where it really is ([`real_place`]).
    real: PathBuf,
    /// The state directory: no export may lie inside it either.
    state: bool,
}

/// irsync's own folders, from a config and its settings; in a container
/// also the folders mounted from outside it, where every export must lie
/// ([`super::container`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnFolders {
    folders: Vec<Own>,
    container: Option<HostMounts>,
}

/// Why a folder may not be exported: the own folder in its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conflict<'a> {
    /// The own folder, as configured.
    pub own: &'a Path,
    /// True when the folder lies inside `own` (the state directory);
    /// false when it holds it.
    pub inside: bool,
}

impl OwnFolders {
    /// The own folders of the config file `config` with `settings`:
    /// the folder of `config`, the folders of `[defaults] identity` and
    /// `[daemon] identity`, and `state_dir`. An empty path (the system
    /// names no place for it) is left out. In a container, also its mounts
    /// from outside.
    pub fn of(config: &Path, settings: &Settings) -> OwnFolders {
        OwnFolders::with_container(config, settings, HostMounts::detect())
    }

    /// As [`OwnFolders::of`], with `container` as the mounts from outside
    /// (`None`: not in a container).
    pub fn with_container(
        config: &Path,
        settings: &Settings,
        container: Option<HostMounts>,
    ) -> OwnFolders {
        let parent = |p: &Path| -> Option<PathBuf> {
            if p.as_os_str().is_empty() {
                return None;
            }
            absolute(p).parent().map(Path::to_path_buf)
        };
        let candidates = [
            (parent(config), false),
            (parent(&settings.identity), false),
            (parent(&settings.daemon.identity), false),
            (parent(&settings.web_admin.identity), false),
            (parent(&settings.web_admin.cert_key), false),
            (
                Some(settings.state_dir.clone()).filter(|p| !p.as_os_str().is_empty()),
                true,
            ),
        ];
        let mut folders: Vec<Own> = Vec::new();
        for (shown, state) in candidates {
            let Some(shown) = shown else { continue };
            let shown = absolute(&shown);
            let real = real_place(&shown);
            match folders.iter_mut().find(|o| o.real == real) {
                Some(o) => o.state |= state,
                None => folders.push(Own { shown, real, state }),
            }
        }
        OwnFolders { folders, container }
    }

    /// The mounts from outside, when irsync runs in a container.
    pub fn container(&self) -> Option<&HostMounts> {
        self.container.as_ref()
    }

    /// The own folder that `folder` holds (or is), or, for the state
    /// directory, lies inside; `None` when it may be exported.
    pub fn conflict(&self, folder: &Path) -> Option<Conflict<'_>> {
        let real = real_place(folder);
        self.folders.iter().find_map(|o| {
            if o.real.starts_with(&real) {
                Some(Conflict {
                    own: &o.shown,
                    inside: false,
                })
            } else if o.state && real.starts_with(&o.real) {
                Some(Conflict {
                    own: &o.shown,
                    inside: true,
                })
            } else {
                None
            }
        })
    }

    /// True when `folder` is the state directory or lies inside it: the
    /// admin folder picker never looks there.
    pub fn in_state(&self, folder: &Path) -> bool {
        let real = real_place(folder);
        self.folders
            .iter()
            .any(|o| o.state && real.starts_with(&o.real))
    }

    /// [`ManageError::OwnFolder`] when `folder` may not be exported;
    /// in a container, [`ManageError::NotMounted`] when it is not on a
    /// mount from outside.
    pub fn check(&self, folder: &Path) -> Result<(), ManageError> {
        if let Some(c) = self.conflict(folder) {
            return Err(ManageError::OwnFolder {
                folder: folder.to_path_buf(),
                own: c.own.to_path_buf(),
                inside: c.inside,
            });
        }
        match &self.container {
            Some(m) if m.holding(folder).is_none() => Err(ManageError::NotMounted {
                folder: folder.to_path_buf(),
            }),
            _ => Ok(()),
        }
    }
}

/// `p` made absolute, as written (no link followed); `p` itself when
/// that fails.
fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Where `path` really leads: its deepest part that exists, resolved
/// (`canonicalize`; verbatim on Windows, as the daemon opens it), with
/// the rest below it as written, `.` dropped and `..` taking the name
/// before it away. A part that cannot be resolved for any reason moves on
/// to the next shorter one; when none can, the path as written.
pub(crate) fn real_place(path: &Path) -> PathBuf {
    let abs = absolute(path);
    for ancestor in abs.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        let real = crate::platform::native_path(ancestor).and_then(|p| std::fs::canonicalize(&*p));
        if let Ok(real) = real {
            let rest = abs.strip_prefix(ancestor).unwrap_or(Path::new(""));
            return joined(real, rest);
        }
    }
    joined(PathBuf::new(), &abs)
}

/// `rest` below `base`, by its names.
fn joined(mut base: PathBuf, rest: &Path) -> PathBuf {
    for c in rest.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                base.pop();
            }
            other => base.push(other.as_os_str()),
        }
    }
    base
}

/// The exports of the typed `config` that break the rule, by name, each
/// with its path and the own folder in the way.
pub fn breaking(
    config: &crate::config::file::Config,
    path: &Path,
) -> Vec<(String, PathBuf, ManageError)> {
    let own = OwnFolders::of(path, &config.settings);
    config
        .exports
        .exports
        .iter()
        .filter_map(|(name, e)| {
            own.check(&e.path)
                .err()
                .map(|err| (name.clone(), e.path.clone(), err))
        })
        .collect()
}
