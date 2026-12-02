//! Default locations of the config and state files, from
//! [`crate::platform::default_locations`] and this process's environment.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::platform::Locations;

/// This process's environment, as the platform's lookups take it.
fn process_env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// The default locations for this process's environment.
fn locations() -> Locations {
    crate::platform::default_locations(&process_env)
}

/// A default location the system names no folder for. Such a location is
/// the empty path, never one under the current directory: reading the
/// config there finds no file, and everything that would write there
/// refuses with this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoPlace {
    #[error(
        "no place for the config file: the system names no home or app data folder; name one with --config PATH"
    )]
    Config,
    #[error(
        "no place for irsync's state: the system names no home or local app data folder; set `state_dir` in the config file"
    )]
    State,
}

/// `dir`, the state directory; [`NoPlace::State`] when it is empty (see
/// [`state_dir`]).
pub fn require_state_dir(dir: &Path) -> Result<&Path, NoPlace> {
    if dir.as_os_str().is_empty() {
        return Err(NoPlace::State);
    }
    Ok(dir)
}

/// The file `name` in `dir`, a directory from [`config_dir`]: empty when
/// `dir` is, never `name` in the current directory.
pub fn beside_config(dir: &Path, name: &str) -> PathBuf {
    if dir.as_os_str().is_empty() {
        return PathBuf::new();
    }
    dir.join(name)
}

/// The user's home directory (`HOME` on Unix, `%USERPROFILE%` on Windows):
/// what `~` in a configured path stands for.
pub fn home_dir() -> Option<PathBuf> {
    crate::platform::home_dir(&process_env)
}

/// The directory of the config file (`$XDG_CONFIG_HOME/irsync` when that
/// is an absolute path, else `~/.config/irsync`, on every Unix;
/// `%APPDATA%\irsync` on Windows); the default keys live there. Empty
/// when the system names no folder for it (see [`NoPlace`]).
pub fn config_dir() -> PathBuf {
    locations()
        .config
        .and_then(|c| c.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// The client key when the config names none: loaded, or generated when
/// nothing else serves. `id_ed25519` under [`config_dir`] on Unix;
/// `%USERPROFILE%\.irsync\id_ed25519` on Windows. Empty when the system
/// names no folder for it, never `./id_ed25519`: the key commands refuse
/// an empty path with a clear error
/// ([`crate::identity::IdentityError::NoKeyPlace`]).
pub fn identity() -> PathBuf {
    locations().identity.unwrap_or_default()
}

/// The key tried when the config's own client key does not exist yet:
/// `~/.ssh/id_ed25519`, the key ssh itself tries first. `None` without a
/// home, and on Windows, where the key irsync looks for in the home is
/// [`identity`] itself.
pub fn ssh_identity() -> Option<PathBuf> {
    let l = locations();
    l.key.filter(|k| Some(k) != l.identity.as_ref())
}

/// `$XDG_STATE_HOME/irsync` when that is an absolute path, else
/// `~/.local/state/irsync`, on every Unix; `%LOCALAPPDATA%\irsync` on
/// Windows. Empty when the system names no folder for it: everything that
/// keeps state refuses it ([`require_state_dir`]).
pub fn state_dir() -> PathBuf {
    locations().state.unwrap_or_default()
}

/// The config file: the one file irsync is configured with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
}

impl Paths {
    /// `config`, or `irsync.toml` under [`config_dir`]: empty when the
    /// system names no folder for it, which reads as no file and is never
    /// written ([`NoPlace::Config`]).
    pub fn resolve(config: Option<&Path>) -> Paths {
        let config = config
            .map(Path::to_path_buf)
            .unwrap_or_else(|| beside_config(&config_dir(), "irsync.toml"));
        Paths { config }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A lookup over `vars` only.
    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |k| map.get(k).cloned()
    }

    /// No config folder: the config is the empty path, which reads as no
    /// file (the defaults apply) but is never locked or written.
    #[test]
    fn no_config_place_reads_defaults_and_refuses_writes() {
        let none = Paths {
            config: PathBuf::new(),
        };
        let config = crate::config::file::Config::load(&none).expect("the defaults");
        assert!(config.exports.exports.is_empty());
        let err = crate::manage::lock_config(&none.config)
            .map(|_| ())
            .unwrap_err();
        assert!(
            matches!(err, crate::manage::ManageError::NoPlace(NoPlace::Config)),
            "{err}"
        );
        assert!(err.to_string().contains("--config"), "{err}");
        assert!(crate::manage::edit(&none.config, |_| Ok::<_, anyhow::Error>(())).is_err());
    }

    /// No state folder: the empty state directory, which every user of
    /// the state refuses before it creates anything.
    #[test]
    fn no_state_place_is_refused() {
        let empty = Path::new("");
        let err = require_state_dir(empty).unwrap_err();
        assert!(err.to_string().contains("state_dir"), "{err}");
        assert_eq!(require_state_dir(Path::new("/s")).unwrap(), Path::new("/s"));
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            crate::index::Index::open(empty, root.path()).map(|_| ()),
            Err(crate::index::IndexError::NoPlace(NoPlace::State))
        ));
        assert!(matches!(
            crate::daemon_lock::acquire(empty).map(|_| ()),
            Err(crate::daemon_lock::LockError::NoPlace(NoPlace::State))
        ));
    }

    /// A file next to the config: none without a config folder, never one
    /// in the current directory.
    #[test]
    fn beside_no_config_is_empty() {
        assert_eq!(
            beside_config(Path::new(""), "daemon_ed25519"),
            PathBuf::new()
        );
        assert_eq!(
            beside_config(Path::new("/c/irsync"), "daemon_ed25519"),
            PathBuf::from("/c/irsync/daemon_ed25519")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_locations() {
        let all = [
            ("APPDATA", r"C:\t\roaming"),
            ("LOCALAPPDATA", r"C:\t\local"),
            ("USERPROFILE", r"C:\t\me"),
            ("HOME", r"C:\elsewhere"),
            ("XDG_STATE_HOME", r"C:\elsewhere\xdg"),
            ("XDG_CONFIG_HOME", r"C:\elsewhere\config"),
        ];
        let l = crate::platform::default_locations(&env_of(&all));
        assert_eq!(
            l.config,
            Some(PathBuf::from(r"C:\t\roaming\irsync\irsync.toml"))
        );
        assert_eq!(l.state, Some(PathBuf::from(r"C:\t\local\irsync")));
        assert_eq!(l.key, Some(PathBuf::from(r"C:\t\me\.irsync\id_ed25519")));
        // The client key is generated there too; `.ssh` is never tried.
        assert_eq!(
            l.identity,
            Some(PathBuf::from(r"C:\t\me\.irsync\id_ed25519"))
        );
        assert_eq!(
            crate::platform::home_dir(&env_of(&all)),
            Some(PathBuf::from(r"C:\t\me"))
        );
        // A missing or empty variable: that one location is the system's
        // folder (its path is read, nothing touched), never `.`; the other
        // two still come from the environment.
        let config = dirs::config_dir().unwrap().join(r"irsync\irsync.toml");
        let state = dirs::data_local_dir().unwrap().join("irsync");
        let key = dirs::home_dir().unwrap().join(r".irsync\id_ed25519");
        for missing in ["APPDATA", "LOCALAPPDATA", "USERPROFILE"] {
            let some: Vec<_> = all.iter().copied().filter(|(k, _)| *k != missing).collect();
            let empty: Vec<_> = all
                .iter()
                .map(|&(k, v)| (k, if k == missing { "" } else { v }))
                .collect();
            for (vars, how) in [(some, "missing"), (empty, "empty")] {
                let l = crate::platform::default_locations(&env_of(&vars));
                let want = |var: &str, from_env: PathBuf, system: &PathBuf| {
                    if var == missing {
                        system.clone()
                    } else {
                        from_env
                    }
                };
                assert_eq!(
                    l.config,
                    Some(want(
                        "APPDATA",
                        PathBuf::from(r"C:\t\roaming\irsync\irsync.toml"),
                        &config
                    )),
                    "{missing} {how}"
                );
                assert_eq!(
                    l.state,
                    Some(want(
                        "LOCALAPPDATA",
                        PathBuf::from(r"C:\t\local\irsync"),
                        &state
                    )),
                    "{missing} {how}"
                );
                assert_eq!(
                    l.key,
                    Some(want(
                        "USERPROFILE",
                        PathBuf::from(r"C:\t\me\.irsync\id_ed25519"),
                        &key
                    )),
                    "{missing} {how}"
                );
                assert_eq!(l.identity.as_ref(), l.key.as_ref(), "{missing} {how}");
                for p in [l.config.as_ref().unwrap(), l.state.as_ref().unwrap()] {
                    assert!(p.is_absolute(), "{missing} {how}: {}", p.display());
                }
            }
        }
        assert_eq!(
            crate::platform::home_dir(&env_of(&[])),
            dirs::home_dir(),
            "the profile without USERPROFILE"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_locations_are_unchanged() {
        let l = crate::platform::default_locations(&env_of(&[("HOME", "/h")]));
        assert_eq!(
            l.config,
            Some(PathBuf::from("/h/.config/irsync/irsync.toml"))
        );
        assert_eq!(l.state, Some(PathBuf::from("/h/.local/state/irsync")));
        assert_eq!(l.key, Some(PathBuf::from("/h/.ssh/id_ed25519")));
        assert_eq!(
            l.identity,
            Some(PathBuf::from("/h/.config/irsync/id_ed25519"))
        );
        let with_xdg = [
            ("HOME", "/h"),
            ("XDG_STATE_HOME", "/x"),
            ("XDG_CONFIG_HOME", "/c"),
        ];
        let l = crate::platform::default_locations(&env_of(&with_xdg));
        assert_eq!(l.config, Some(PathBuf::from("/c/irsync/irsync.toml")));
        assert_eq!(l.state, Some(PathBuf::from("/x/irsync")));
        assert_eq!(l.key, Some(PathBuf::from("/h/.ssh/id_ed25519")));
        assert_eq!(l.identity, Some(PathBuf::from("/c/irsync/id_ed25519")));
        // A relative XDG variable is ignored, as the spec says.
        let relative = [
            ("HOME", "/h"),
            ("XDG_STATE_HOME", "x"),
            ("XDG_CONFIG_HOME", "c"),
        ];
        let l = crate::platform::default_locations(&env_of(&relative));
        assert_eq!(l.state, Some(PathBuf::from("/h/.local/state/irsync")));
        assert_eq!(
            l.config,
            Some(PathBuf::from("/h/.config/irsync/irsync.toml"))
        );
        assert_eq!(
            crate::platform::home_dir(&env_of(&[("HOME", "/h")])),
            Some(PathBuf::from("/h"))
        );
    }
}
