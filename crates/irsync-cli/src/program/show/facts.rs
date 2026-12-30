//! What `show` prints, found only when a printer asks for it (ADR-0042,
//! "One gathering layer, filled lazily"). Each group is filled once, the
//! first time it is asked for, and only reads: no key is made, no
//! passphrase asked for, no file written. A fact that cannot be found is
//! an `error` in its group, and the rest goes on.
//!
//! While it gathers, [`Facts`] records what is private ([`Private`]), so
//! the output can hide it.

mod config;
mod index;

use std::cell::{OnceCell, RefCell};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use irsync_daemon::daemon_lock::{self, LockState};
use irsync_engine::build_info::{BuildInfo, LONG_VERSION};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::{self, Paths};
use irsync_engine::config::settings::Settings;
use irsync_engine::config::ConfigError;
use irsync_engine::identity::{open_to_others, read_public};
use irsync_engine::platform;
use toml_edit::DocumentMut;

use super::node::Node;
use crate::cli::FilesArgs;
use crate::service::{self, Manager};

/// How long an index file may stay locked by another process before it
/// is that file's error.
const INDEX_BUSY: Duration = Duration::from_secs(1);
/// How long `systemctl` or `launchctl` may take to answer.
const SERVICE_DEADLINE: Duration = Duration::from_secs(2);

/// Which kind of name the config gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameKind {
    Server,
    Client,
    Export,
}

/// What the gathered facts hold that is private, each value once, in the
/// order it was met.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Private {
    pub home: Option<String>,
    pub host: Option<String>,
    pub user: Option<String>,
    pub uid: Option<String>,
    /// Server, client and export names, in config order.
    pub names: Vec<(NameKind, String)>,
    /// Export roots and index roots, the user's data; and the folder of
    /// each path irsync chose outside the home (see [`own_root`]).
    pub roots: Vec<String>,
    /// Full EndpointIds.
    pub ids: Vec<String>,
    /// Addresses, relay URLs, ssh destinations, and the values of
    /// `IRSYNC_*` and `OTEL_*` variables that are not a short plain word
    /// (see [`env_secret`]).
    pub secrets: Vec<String>,
    /// Public key lines: hidden whole, wherever they show.
    pub public_keys: Vec<String>,
    /// The hash in each index file's name, in the order of the index
    /// group's files.
    pub index_hashes: Vec<String>,
}

impl Private {
    fn note_name(&mut self, kind: NameKind, name: &str) {
        if !name.is_empty() && !self.names.iter().any(|(k, n)| *k == kind && n == name) {
            self.names.push((kind, name.to_string()));
        }
    }

    fn note_root(&mut self, v: &str) {
        note(&mut self.roots, v);
    }

    fn note_id(&mut self, v: &str) {
        note(&mut self.ids, v);
    }

    fn note_secret(&mut self, v: &str) {
        note(&mut self.secrets, v);
    }

    fn note_public_key(&mut self, v: &str) {
        note(&mut self.public_keys, v);
    }

    fn note_index_hash(&mut self, v: &str) {
        note(&mut self.index_hashes, v);
    }
}

fn note(list: &mut Vec<String>, v: &str) {
    if !v.is_empty() && !list.iter().any(|x| x == v) {
        list.push(v.to_string());
    }
}

/// The facts `show` prints, each gathered the first time it is asked for.
pub struct Facts<'a> {
    files: &'a FilesArgs,
    /// The environment every lookup of `Facts` itself reads.
    vars: Vec<(String, OsString)>,
    private: RefCell<Private>,
    paths: OnceCell<Paths>,
    config: OnceCell<Result<Config, String>>,
    /// The kind of the config's error, when it does not load.
    config_kind: OnceCell<&'static str>,
    /// The config file as TOML reads it, before irsync checks it; an
    /// error with its kind.
    raw: OnceCell<Result<DocumentMut, (String, &'static str)>>,
    /// The settings when the config does not load.
    defaults: OnceCell<Settings>,
    /// This binary, links resolved.
    exe: OnceCell<Result<PathBuf, String>>,
    build: OnceCell<Node>,
    binary: OnceCell<Node>,
    path_hits: OnceCell<Node>,
    config_file: OnceCell<Node>,
    client_identity: OnceCell<Node>,
    daemon_identity: OnceCell<Node>,
    state: OnceCell<Node>,
    daemon: OnceCell<Node>,
    service: OnceCell<Node>,
    index: OnceCell<Node>,
    env: OnceCell<Node>,
    system: OnceCell<Node>,
}

impl<'a> Facts<'a> {
    /// The facts for this process and its environment.
    pub fn new(files: &'a FilesArgs) -> Facts<'a> {
        let vars = std::env::vars_os()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v))
            .collect();
        Facts::with_env(files, vars)
    }

    /// The facts with `vars` as the environment `Facts` reads. Code in
    /// other crates that it calls (the default paths) still reads the
    /// process's own.
    pub fn with_env(files: &'a FilesArgs, vars: Vec<(String, OsString)>) -> Facts<'a> {
        Facts {
            files,
            vars,
            private: RefCell::default(),
            paths: OnceCell::new(),
            config: OnceCell::new(),
            config_kind: OnceCell::new(),
            raw: OnceCell::new(),
            defaults: OnceCell::new(),
            exe: OnceCell::new(),
            build: OnceCell::new(),
            binary: OnceCell::new(),
            path_hits: OnceCell::new(),
            config_file: OnceCell::new(),
            client_identity: OnceCell::new(),
            daemon_identity: OnceCell::new(),
            state: OnceCell::new(),
            daemon: OnceCell::new(),
            service: OnceCell::new(),
            index: OnceCell::new(),
            env: OnceCell::new(),
            system: OnceCell::new(),
        }
    }

    /// The variable `name`; on Windows, whatever its case.
    fn var(&self, name: &str) -> Option<&OsString> {
        self.vars
            .iter()
            .find(|(k, _)| {
                if cfg!(windows) {
                    k.eq_ignore_ascii_case(name)
                } else {
                    k == name
                }
            })
            .map(|(_, v)| v)
    }

    fn home(&self) -> Option<PathBuf> {
        platform::home_dir(&|name| self.var(name).cloned())
    }

    /// The config file's path.
    pub fn paths(&self) -> &Paths {
        self.paths
            .get_or_init(|| Paths::resolve(self.files.config.as_deref()))
    }

    /// The config, loaded as every command loads it; the error as text.
    pub fn config(&self) -> &Result<Config, String> {
        self.config.get_or_init(|| {
            // The names it holds are private, also for plain `show`.
            let _ = self.raw();
            let config = Config::load(self.paths()).map_err(|e| {
                let _ = self.config_kind.set(error_kind(&e));
                e.to_string()
            });
            if let Ok(c) = &config {
                let mut p = self.private.borrow_mut();
                for e in c.exports.exports.values() {
                    p.note_root(&e.path.to_string_lossy());
                }
            }
            config
        })
    }

    /// The config file as TOML reads it; a missing file is an empty one.
    fn raw(&self) -> &Result<DocumentMut, (String, &'static str)> {
        self.raw.get_or_init(|| {
            let path = &self.paths().config;
            let text = if path.as_os_str().is_empty() {
                String::new()
            } else {
                match std::fs::read_to_string(path) {
                    Ok(t) => t,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(e) => return Err((format!("{}: {e}", path.display()), OTHER_ERROR)),
                }
            };
            let doc = text
                .parse::<DocumentMut>()
                .map_err(|e| (e.to_string(), TOML_SYNTAX))?;
            config::note(&doc, &mut self.private.borrow_mut());
            Ok(doc)
        })
    }

    /// Whether the config file sets the key at `path`.
    fn sets(&self, path: &[&str]) -> bool {
        self.raw().as_ref().is_ok_and(|d| config::has(d, path))
    }

    /// The settings of the config, or the defaults when it does not load.
    fn settings(&self) -> &Settings {
        match self.config() {
            Ok(c) => &c.settings,
            Err(_) => self.defaults.get_or_init(Settings::default),
        }
    }

    /// This binary, links resolved.
    fn exe(&self) -> &Result<PathBuf, String> {
        self.exe.get_or_init(|| {
            std::env::current_exe()
                .and_then(std::fs::canonicalize)
                .map_err(|e| e.to_string())
        })
    }

    /// Whether `p` is this binary, after resolving links.
    fn is_this(&self, p: &Path) -> bool {
        match (self.exe(), std::fs::canonicalize(p)) {
            (Ok(exe), Ok(p)) => *exe == p,
            _ => false,
        }
    }

    /// irsync's build: as `--version` prints it, and what it was built with.
    pub fn build(&self) -> &Node {
        self.build.get_or_init(|| {
            let b = BuildInfo::current();
            Node::map()
                .with("version", b.version)
                .with("commit", b.commit)
                .with("dirty", b.dirty)
                .with("commit_date", b.date)
                .with("os", std::env::consts::OS)
                .with("arch", std::env::consts::ARCH)
                .with("otel", cfg!(feature = "otel"))
                .with("sqlite", irsync_engine::index::sqlite_version())
        })
    }

    /// The file this process runs from.
    pub fn binary(&self) -> &Node {
        self.binary.get_or_init(|| {
            let started_as = std::env::args_os()
                .next()
                .map(|a| a.to_string_lossy().into_owned());
            let exe = match self.exe() {
                Ok(exe) => exe,
                Err(e) => {
                    return Node::map()
                        .with("path", Node::Null)
                        .with("started_as", started_as)
                        .with("error", e.as_str())
                }
            };
            let n = Node::map()
                .with("path", Node::path(exe))
                .with("started_as", started_as);
            let meta = match std::fs::metadata(exe) {
                Ok(m) => m,
                Err(e) => return n.with("error", e.to_string()),
            };
            let n = n
                .with("size", meta.len())
                .with("modified", file_time(&meta));
            match crate::ssh::release::sha256_of(exe) {
                Ok(sum) => n.with("sha256", sum),
                Err(e) => n.with("sha256", Node::Null).with("error", format!("{e:#}")),
            }
        })
    }

    /// Every `irsync` on `PATH`, in order.
    pub fn path_hits(&self) -> &Node {
        self.path_hits.get_or_init(|| {
            let names: Vec<String> = if cfg!(windows) {
                let exts = self
                    .var("PATHEXT")
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_string());
                exts.split(';')
                    .filter(|e| !e.is_empty())
                    .map(|e| format!("irsync{e}"))
                    .collect()
            } else {
                vec![format!("irsync{}", std::env::consts::EXE_SUFFIX)]
            };
            let mut hits = Vec::new();
            if let Some(path) = self.var("PATH") {
                for dir in std::env::split_paths(path) {
                    for name in &names {
                        let candidate = dir.join(name);
                        if candidate.is_file() {
                            hits.push(
                                Node::map()
                                    .with("path", Node::path(&candidate))
                                    .with("is_this", self.is_this(&candidate)),
                            );
                        }
                    }
                }
            }
            Node::map().with("hits", Node::List(hits))
        })
    }

    /// The config file: where, whether it loads, and every key it sets.
    pub fn config_file(&self) -> &Node {
        self.config_file.get_or_init(|| {
            let path = &self.paths().config;
            let n = Node::map()
                .with("dir", Node::path(&paths::config_dir()))
                .with("path", Node::path(path));
            let (n, stat_error) = stat(n, path);
            let keys = match self.raw() {
                Ok(doc) => config::keys(doc),
                Err(_) => Vec::new(),
            };
            let error = stat_error
                .map(|e| (e, OTHER_ERROR))
                .or_else(|| {
                    let e = self.config().as_ref().err()?;
                    Some((e.clone(), self.config_error_kind()))
                })
                .or_else(|| self.raw().as_ref().err().cloned());
            let n = n.with("parses", self.config().is_ok());
            let n = match error {
                Some((e, kind)) => n.with("error", e).with("error_kind", kind),
                None => n,
            };
            n.with("keys", Node::List(keys))
        })
    }

    /// The kind of the error of a config that does not load: the one the
    /// loader names, or a TOML syntax error when TOML itself cannot read
    /// the file. A file open to other users is refused before it is read,
    /// so that comes first.
    fn config_error_kind(&self) -> &'static str {
        match (self.config_kind.get().copied(), self.raw()) {
            (Some(OPEN_TO_OTHERS), _) => OPEN_TO_OTHERS,
            (_, Err((_, kind))) => kind,
            (Some(kind), _) => kind,
            (None, _) => OTHER_ERROR,
        }
    }

    /// The client's key file, as `--identity`, the config or the default
    /// chooses it.
    fn client_key(&self) -> PathBuf {
        let s = self.settings();
        match &self.files.identity {
            Some(p) => p.clone(),
            None => s.identity.clone(),
        }
    }

    /// The client's key file, and where that choice came from.
    pub fn client_identity(&self) -> &Node {
        self.client_identity.get_or_init(|| {
            let s = self.settings();
            let (path, by) = match &self.files.identity {
                Some(p) => (p.as_path(), "--identity"),
                None => (
                    s.identity.as_path(),
                    if self.sets(&["defaults", "identity"]) {
                        "config"
                    } else {
                        "default"
                    },
                ),
            };
            self.identity(path, by, "irsync")
        })
    }

    /// The daemon's key file.
    pub fn daemon_identity(&self) -> &Node {
        self.daemon_identity.get_or_init(|| {
            let by = if self.sets(&["daemon", "identity"]) {
                "config"
            } else {
                "default"
            };
            let path = &self.settings().daemon.identity;
            self.identity(path, by, "irsync-daemon")
        })
    }

    /// One identity group, from the key file's public half only.
    fn identity(&self, path: &Path, by: &str, comment: &str) -> Node {
        let exists = !path.as_os_str().is_empty() && path.symlink_metadata().is_ok();
        let n = Node::map()
            .with("path", Node::path(path))
            .with("chosen_by", by)
            .with("exists", exists);
        let unknown = |n: Node| {
            n.with("encrypted", Node::Null)
                .with("open_to_others", Node::Null)
                .with("endpoint_id", Node::Null)
                .with("public_key", Node::Null)
        };
        if !exists {
            return unknown(n);
        }
        match read_public(path, comment) {
            Ok(key) => {
                let id = key.id.to_string();
                let mut p = self.private.borrow_mut();
                p.note_id(&id);
                p.note_public_key(&key.line);
                n.with("encrypted", key.encrypted)
                    .with("open_to_others", open_to_others(path))
                    .with("endpoint_id", id)
                    .with("public_key", key.line)
            }
            Err(e) => unknown(n).with("error", e.to_string()),
        }
    }

    /// The state directory.
    pub fn state(&self) -> &Node {
        self.state.get_or_init(|| {
            let dir = &self.settings().state_dir;
            let by = if self.sets(&["state_dir"]) {
                "config"
            } else {
                "default"
            };
            Node::map()
                .with("dir", Node::path(dir))
                .with("chosen_by", by)
                .with("exists", !dir.as_os_str().is_empty() && dir.is_dir())
        })
    }

    /// Whether a daemon holds the state directory's lock, and which.
    pub fn daemon(&self) -> &Node {
        self.daemon
            .get_or_init(|| match daemon_lock::check(&self.settings().state_dir) {
                LockState::NotHeld => Node::map().with("lock", "not held"),
                LockState::Held(info) => {
                    self.note_own_path(&info.exe);
                    Node::map()
                        .with("lock", "held")
                        .with("pid", i64::from(info.pid))
                        .with("exe", Node::path(&info.exe))
                        .with("version", info.version.as_str())
                        .with("is_this_binary", self.is_this(&info.exe))
                        .with("is_this_version", info.version == *LONG_VERSION)
                }
                LockState::Unknown(e) => Node::map().with("lock", "unknown").with("error", e),
            })
    }

    /// The user service: its manager, its file, whether it runs, its log.
    pub fn service(&self) -> &Node {
        self.service.get_or_init(|| {
            let log_file = || {
                let path = service::daemon::log_path(&self.settings().state_dir);
                let n = Node::map()
                    .with("kind", "file")
                    .with("path", Node::path(&path));
                stat(n, &path).0
            };
            if platform::service::SERVICES {
                return windows_service(log_file());
            }
            let Some(m) = platform::service_manager() else {
                return Node::map()
                    .with("manager", "none")
                    .with("reachable", false)
                    .with("log", log_file());
            };
            let (name, reachable, log) = match m {
                Manager::Systemd => (
                    "systemd",
                    service::run_until(
                        "systemctl",
                        &["--user", "show-environment"],
                        Some(SERVICE_DEADLINE),
                    )
                    .is_ok(),
                    Node::map().with("kind", "journal"),
                ),
                Manager::Launchd => ("launchd", service::detect().is_some(), log_file()),
            };
            let n = Node::map()
                .with("manager", name)
                .with("reachable", reachable);
            let Some(home) = self.home() else {
                return n
                    .with("log", log)
                    .with("error", "no home directory, so no service file");
            };
            let path = service::unit_path(service::Which::Daemon, &home, m);
            let text = std::fs::read_to_string(&path);
            let mut error = match &text {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Some(format!("{}: {e}", path.display()))
                }
                _ => None,
            };
            let text = text.ok();
            let starts = text
                .as_deref()
                .and_then(|t| service::service_binary(t, m, &home));
            let active = if reachable {
                match service::query(service::Which::Daemon, m, SERVICE_DEADLINE) {
                    Ok(a) => Node::Bool(a),
                    Err(e) => {
                        error.get_or_insert(e);
                        Node::Null
                    }
                }
            } else {
                Node::Null
            };
            let n = n
                .with("path", Node::path(&path))
                .with("exists", path.symlink_metadata().is_ok())
                .with(
                    "written_by_irsync",
                    text.as_deref().map(|t| t.contains(service::MARKER)),
                )
                .with("starts", starts.as_deref().map(Node::path))
                .with(
                    "starts_this_binary",
                    starts.as_deref().map(|s| self.is_this(s)),
                )
                .with("active", active)
                .with("log", log);
            match error {
                Some(e) => n.with("error", e),
                None => n,
            }
        })
    }

    /// The index files in the state directory.
    pub fn index(&self) -> &Node {
        self.index.get_or_init(|| {
            let state = &self.settings().state_dir;
            let dir = if state.as_os_str().is_empty() {
                PathBuf::new()
            } else {
                state.join("index")
            };
            index::group(&dir, &mut self.private.borrow_mut())
        })
    }

    /// The variables irsync reads, set or not, by name in capitals.
    /// `IRSYNC_PASSPHRASE` only ever says whether it is set. Names are
    /// matched whatever their case, as Windows reads them, so no spelling
    /// of the passphrase's name lets its value through. The values of the
    /// `IRSYNC_*` and `OTEL_*` variables are private: hidden, the report
    /// shows them as `<set>`, and those that are not a short plain word
    /// are recorded, so free text hides them too (see [`env_secret`]).
    pub fn env(&self) -> &Node {
        self.env.get_or_init(|| {
            let mut names: Vec<String> = [
                "APPDATA",
                "HOME",
                PASSPHRASE,
                "LOCALAPPDATA",
                "RUST_LOG",
                "USERPROFILE",
                "XDG_CONFIG_HOME",
                "XDG_STATE_HOME",
            ]
            .map(String::from)
            .into();
            for (k, _) in &self.vars {
                let k = k.to_ascii_uppercase();
                if is_private_var(&k) {
                    names.push(k);
                }
            }
            names.sort();
            names.dedup();
            let mut p = self.private.borrow_mut();
            let vars = names
                .into_iter()
                .map(|name| {
                    let value = self.var_any_case(&name).map(|v| {
                        if name == PASSPHRASE {
                            "<set>".to_string()
                        } else {
                            let v = v.to_string_lossy().into_owned();
                            if is_private_var(&name) && env_secret(&v) {
                                p.note_secret(&v);
                            }
                            v
                        }
                    });
                    Node::map().with("name", name).with("value", value)
                })
                .collect();
            Node::map().with("vars", Node::List(vars))
        })
    }

    /// The variable `name`: spelled so if there is one, else in any case.
    fn var_any_case(&self, name: &str) -> Option<&OsString> {
        self.vars
            .iter()
            .find(|(k, _)| k == name)
            .or_else(|| self.vars.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
            .map(|(_, v)| v)
    }

    /// The system this runs on.
    pub fn system(&self) -> &Node {
        self.system.get_or_init(|| {
            let os = platform::os_info();
            Node::map()
                .with("os", os.name)
                .with("os_version", os.version)
                .with("kernel", os.kernel)
                .with("arch", std::env::consts::ARCH)
        })
    }

    /// Records the folder of `path`, a path irsync chose, as a root when it
    /// is private (see [`own_root`]).
    /// A relative path (`--config ./irsync.toml`) is made absolute first:
    /// its folder as given (`.`) would match inside unrelated text.
    fn note_own_path(&self, path: &Path) {
        let absolute;
        let path = if path.is_relative() && !path.as_os_str().is_empty() {
            let Ok(p) = std::path::absolute(path) else {
                return;
            };
            absolute = p;
            &absolute
        } else {
            path
        };
        if let Some(root) = own_root(path, self.home().as_deref()) {
            self.private.borrow_mut().note_root(&root);
        }
    }

    /// What the groups gathered so far hold that is private, with the
    /// home directory, host name, user name and uid, and the folders of
    /// the paths irsync chose outside the home: the config file, the state
    /// directory, the key files and the XDG folders.
    pub fn private(&self) -> Private {
        let s = self.settings();
        let mut own = vec![
            self.paths().config.clone(),
            s.state_dir.clone(),
            self.client_key(),
            s.daemon.identity.clone(),
        ];
        for name in ["XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
            if let Some(v) = self.var(name) {
                own.push(PathBuf::from(v));
            }
        }
        for path in &own {
            self.note_own_path(path);
        }
        let mut p = self.private.borrow().clone();
        p.home = self
            .home()
            .map(|h| h.to_string_lossy().into_owned())
            .filter(|h| !h.is_empty());
        p.host = platform::host_name().ok().filter(|h| !h.is_empty());
        let uid = platform::euid();
        p.user = platform::user_name(uid).filter(|u| !u.is_empty());
        // Windows has no Unix uid: its stand-in 0 is no fact about the user.
        p.uid = cfg!(unix).then(|| uid.to_string());
        p
    }

    /// The names of the groups gathered so far.
    #[cfg(test)]
    fn filled(&self) -> Vec<&'static str> {
        [
            ("build", self.build.get().is_some()),
            ("binary", self.binary.get().is_some()),
            ("path_hits", self.path_hits.get().is_some()),
            ("config_file", self.config_file.get().is_some()),
            ("client_identity", self.client_identity.get().is_some()),
            ("daemon_identity", self.daemon_identity.get().is_some()),
            ("state", self.state.get().is_some()),
            ("daemon", self.daemon.get().is_some()),
            ("service", self.service.get().is_some()),
            ("index", self.index.get().is_some()),
            ("env", self.env.get().is_some()),
            ("system", self.system.get().is_some()),
        ]
        .into_iter()
        .filter_map(|(name, filled)| filled.then_some(name))
        .collect()
    }
}

/// The variable whose value is never kept, only whether it is set.
pub(super) const PASSPHRASE: &str = "IRSYNC_PASSPHRASE";

/// Whether the variable `name` (in capitals) holds a setting whose value
/// is private: every `IRSYNC_*` and `OTEL_*` one but the passphrase, whose
/// value is never kept at all.
pub(super) fn is_private_var(name: &str) -> bool {
    (name.starts_with("IRSYNC_") || name.starts_with("OTEL_")) && name != PASSPHRASE
}

/// Whether the value of an `IRSYNC_*` or `OTEL_*` variable is hidden in
/// free text too. A short plain word (`ssh`, `irsync`, `grpc`) is not: it
/// would turn every `ssh` and every `irsync` folder into `<set>`. The
/// variable's own value is `<set>` either way.
fn env_secret(v: &str) -> bool {
    !super::redact::plain_word(v) || v.chars().count() >= 12
}

/// The kinds of error a config can have, kept when the error is hidden:
/// they say what went wrong and nothing of the file.
pub(super) const TOML_SYNTAX: &str = "TOML syntax";
pub(super) const UNKNOWN_KEY: &str = "unknown key";
pub(super) const OPEN_TO_OTHERS: &str = "open to other users";
pub(super) const OTHER_ERROR: &str = "other";

/// The kind of a config's error, as the loader names it.
fn error_kind(e: &ConfigError) -> &'static str {
    match e {
        ConfigError::TooOpen { .. } => OPEN_TO_OTHERS,
        ConfigError::File { message, .. } if message.starts_with("unknown key ") => UNKNOWN_KEY,
        _ => OTHER_ERROR,
    }
}

/// The system's folders: a path in one says where irsync is installed,
/// nothing about the user. The Windows ones match in any case.
const SYSTEM_DIRS: &[&str] = &[
    "/usr", "/opt", "/etc", "/var/lib", "/bin", "/sbin", "/lib", "/Library", "/System",
];
const WINDOWS_SYSTEM_DIRS: &[&str] = &[r"C:\Program Files", r"C:\Windows"];

/// Whether the path `p` is in one of the system's folders.
fn system_path(p: &str) -> bool {
    let p = p.strip_prefix(r"\\?\").unwrap_or(p);
    let under = |dir: &str, any_case: bool| {
        let Some(head) = p.get(..dir.len()) else {
            return false;
        };
        let same = if any_case {
            head.eq_ignore_ascii_case(dir)
        } else {
            head == dir
        };
        same && matches!(p[dir.len()..].chars().next(), None | Some('/' | '\\'))
    };
    SYSTEM_DIRS.iter().any(|d| under(d, false))
        || WINDOWS_SYSTEM_DIRS.iter().any(|d| under(d, true))
}

/// The folder of `path`, a path irsync chose (the config file, the state
/// directory, a key file, an XDG folder, the daemon's binary), when that
/// is private: outside the home, whose `~` does not hide it then, and
/// not one of the system's folders. Never `/` or a bare drive (`C:\`),
/// which would match every path.
fn own_root(path: &Path, home: Option<&Path>) -> Option<String> {
    if path.as_os_str().is_empty() || home.is_some_and(|h| path.starts_with(h)) {
        return None;
    }
    let parent = path.parent()?.to_string_lossy().into_owned();
    let trimmed = parent.trim_end_matches(['/', '\\']);
    let drive = trimmed.len() == 2 && trimmed.ends_with(':');
    if trimmed.is_empty() || drive || system_path(&parent) {
        return None;
    }
    Some(parent)
}

/// A file's modification time, RFC 3339 in UTC.
fn file_time(meta: &std::fs::Metadata) -> Option<String> {
    let t = meta.modified().ok()?;
    jiff::Timestamp::try_from(t).ok().map(|t| t.to_string())
}

/// `n` with `exists`, `size` and `modified` of the file at `path`, and the
/// error when it is there but cannot be looked at.
fn stat(n: Node, path: &Path) -> (Node, Option<String>) {
    match std::fs::metadata(path) {
        Ok(m) => (
            n.with("exists", true)
                .with("size", m.len())
                .with("modified", file_time(&m)),
            None,
        ),
        Err(e) => {
            let error = (e.kind() != std::io::ErrorKind::NotFound && !path.as_os_str().is_empty())
                .then(|| format!("{}: {e}", path.display()));
            (n.with("exists", false), error)
        }
    }
}

/// The daemon's Windows service (ADR-0071): its name, whether irsync set
/// it up, what it runs, whether it runs, and the code it last stopped with.
fn windows_service(log: Node) -> Node {
    let n = Node::map().with("manager", "windows").with("log", log);
    match service::scm::find() {
        Err(e) => n.with("reachable", false).with("error", format!("{e:#}")),
        Ok(f) => n
            .with("reachable", true)
            .with("name", f.name.as_str())
            .with("exists", f.command_line.is_some())
            .with("written_by_irsync", f.command_line.as_ref().map(|_| f.ours))
            .with(
                "starts",
                f.command_line
                    .as_deref()
                    .map(|l| Node::from(l.to_string_lossy().into_owned())),
            )
            .with(
                "active",
                f.state
                    .map(|s| s == platform::service::ServiceRunState::Running),
            )
            .with("exit_code", f.exit_code.map(u64::from)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A config file with `text` in a temp folder, and the flags naming it.
    fn setup(text: &str) -> (tempfile::TempDir, FilesArgs) {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("irsync.toml");
        std::fs::write(&config, text).unwrap();
        let files = FilesArgs {
            config: Some(config),
            passphrase_file: None,
            identity: None,
        };
        (tmp, files)
    }

    /// A path as a TOML literal string, which needs no escapes.
    fn lit(p: &Path) -> String {
        format!("'{}'", p.display())
    }

    /// Every key and string in `n`.
    fn strings(n: &Node, out: &mut Vec<String>) {
        match n {
            Node::Str(s) => out.push(s.clone()),
            Node::List(l) => l.iter().for_each(|i| strings(i, out)),
            Node::Map(m) => m.iter().for_each(|(k, v)| {
                out.push(k.clone());
                strings(v, out)
            }),
            _ => {}
        }
    }

    fn keys(facts: &Facts) -> Vec<String> {
        let Some(Node::List(keys)) = facts.config_file().get("keys") else {
            panic!("no keys in {:?}", facts.config_file());
        };
        keys.iter()
            .map(|k| match k.get("key") {
                Some(Node::Str(s)) => s.clone(),
                other => panic!("key {other:?}"),
            })
            .collect()
    }

    /// Asking for the config and the client key runs no service command
    /// and opens no index.
    #[test]
    fn plain_getters_touch_nothing_else() {
        let (_tmp, files) = setup("unsafe_config_allowed = true\n");
        let facts = Facts::with_env(&files, Vec::new());
        assert!(
            facts.config().is_ok(),
            "{:?}",
            facts.config().as_ref().err()
        );
        facts.client_identity();
        let filled = facts.filled();
        assert!(!filled.contains(&"service"), "{filled:?}");
        assert!(!filled.contains(&"index"), "{filled:?}");
        assert!(!filled.contains(&"daemon"), "{filled:?}");
        assert!(filled.contains(&"client_identity"), "{filled:?}");
    }

    /// The keys come in the order the file has them, tables included,
    /// spelled as `config list` spells them.
    #[test]
    fn config_keys_keep_file_order() {
        let (_tmp, files) = setup(
            "unsafe_config_allowed = true\n\
             [daemon]\nlisten = [\"0.0.0.0:7000\"]\n\
             [servers.zeta]\nrelay = \"disabled\"\n\
             [defaults]\nparallel = 4\n\
             [servers.alpha]\nrelay = \"connect\"\n\
             [exports.\"my photos\"]\npath = \"/p\"\n",
        );
        let facts = Facts::with_env(&files, Vec::new());
        assert_eq!(
            keys(&facts),
            [
                "unsafe_config_allowed",
                "daemon.listen",
                "servers.zeta.relay",
                "defaults.parallel",
                "servers.alpha.relay",
                "exports.\"my photos\".path",
            ]
        );
        let first = facts.config_file().get("keys").and_then(|k| match k {
            Node::List(l) => l.get(3).cloned(),
            _ => None,
        });
        assert_eq!(
            first.and_then(|k| k.get("value").cloned()),
            Some(Node::Int(4))
        );
    }

    /// A key irsync does not know fails the parse, and the dump still has
    /// every key the file holds.
    #[test]
    fn bad_config_still_dumps_what_toml_reads() {
        let (_tmp, files) =
            setup("unsafe_config_allowed = true\n[defaults]\nno_such_key = \"x\"\n");
        let facts = Facts::with_env(&files, Vec::new());
        let c = facts.config_file();
        assert_eq!(c.get("parses"), Some(&Node::Bool(false)));
        assert!(matches!(c.get("error"), Some(Node::Str(_))), "{c:?}");
        assert!(keys(&facts).contains(&"defaults.no_such_key".to_string()));
    }

    /// The passphrase's value is never kept, only that it is set.
    #[test]
    fn passphrase_value_is_never_kept() {
        let (_tmp, files) = setup("");
        let vars = vec![
            ("IRSYNC_PASSPHRASE".to_string(), OsString::from("hunter2")),
            ("IRSYNC_RSH".to_string(), OsString::from("ssh -p 2")),
            ("UNRELATED".to_string(), OsString::from("nope")),
        ];
        let facts = Facts::with_env(&files, vars);
        let mut all = Vec::new();
        strings(facts.env(), &mut all);
        assert!(all.iter().all(|s| !s.contains("hunter2")), "{all:?}");
        assert!(all.iter().any(|s| s == "<set>"), "{all:?}");
        assert!(all.iter().any(|s| s == "ssh -p 2"), "{all:?}");
        assert!(all.iter().all(|s| s != "UNRELATED"), "{all:?}");
        assert!(!format!("{:?}", facts.private()).contains("hunter2"));
    }

    /// The passphrase's name in another case is the passphrase still, as
    /// Windows reads it: its value is kept nowhere.
    #[test]
    fn passphrase_in_any_case_is_never_kept() {
        let (_tmp, files) = setup("");
        let vars = vec![("Irsync_Passphrase".to_string(), OsString::from("hunter2"))];
        let facts = Facts::with_env(&files, vars);
        let mut all = Vec::new();
        strings(facts.env(), &mut all);
        assert!(all.iter().all(|s| !s.contains("hunter2")), "{all:?}");
        assert!(all.iter().any(|s| s == "<set>"), "{all:?}");
        assert!(!format!("{:?}", facts.private()).contains("hunter2"));
    }

    /// The values of irsync's and OpenTelemetry's variables are private;
    /// `RUST_LOG` and the folder variables are not recorded.
    #[test]
    fn env_secrets_are_recorded() {
        let (_tmp, files) = setup("");
        let vars = vec![
            (
                "OTEL_EXPORTER_OTLP_HEADERS".to_string(),
                OsString::from("authorization=Bearer abc"),
            ),
            ("irsync_rsh".to_string(), OsString::from("ssh -p 2222")),
            ("RUST_LOG".to_string(), OsString::from("debug")),
            ("XDG_STATE_HOME".to_string(), OsString::from("/s")),
            ("IRSYNC_PASSPHRASE".to_string(), OsString::from("hunter2")),
        ];
        let facts = Facts::with_env(&files, vars);
        facts.env();
        let p = facts.private();
        assert!(
            p.secrets.contains(&"authorization=Bearer abc".to_string()),
            "{p:?}"
        );
        assert!(p.secrets.contains(&"ssh -p 2222".to_string()), "{p:?}");
        assert!(
            !p.secrets.iter().any(|s| s == "debug" || s == "/s"),
            "{p:?}"
        );
        assert!(!format!("{p:?}").contains("hunter2"));
    }

    /// A short plain word in a variable (`ssh`, `irsync`) is not recorded,
    /// so free text keeps every `ssh` and `irsync`; a long word is.
    #[test]
    fn plain_word_env_values_are_not_recorded() {
        let (_tmp, files) = setup("");
        let vars = vec![
            ("IRSYNC_RSH".to_string(), OsString::from("ssh")),
            ("OTEL_SERVICE_NAME".to_string(), OsString::from("irsync")),
            ("OTEL_X".to_string(), OsString::from("averylongtoken")),
            ("OTEL_Y".to_string(), OsString::from("http://h:1")),
        ];
        let facts = Facts::with_env(&files, vars);
        facts.env();
        let p = facts.private();
        assert!(!p.secrets.iter().any(|s| s == "ssh" || s == "irsync"));
        assert!(p.secrets.contains(&"averylongtoken".to_string()), "{p:?}");
        assert!(p.secrets.contains(&"http://h:1".to_string()), "{p:?}");
    }

    /// The folder of a path irsync chose is a root when it is outside
    /// the home and not the system's.
    #[test]
    fn own_roots() {
        let home = Some(Path::new("/home/alice"));
        let cases = [
            ("/srv/st/irsync", Some("/srv/st")),
            ("/tmp/tmp.Y/irsync.toml", Some("/tmp/tmp.Y")),
            ("/home/alice/.config/irsync/irsync.toml", None),
            ("/home/alicex/st", Some("/home/alicex")),
            ("/usr/local/bin/irsync", None),
            ("/opt/irsync/bin/irsync", None),
            ("/var/lib/irsync/st", None),
            ("/var/tmp/st", Some("/var/tmp")),
            ("/library/x", Some("/library")),
            ("/st", None),
            ("", None),
        ];
        for (path, want) in cases {
            assert_eq!(
                own_root(Path::new(path), home).as_deref(),
                want,
                "for {path:?}"
            );
        }
        assert_eq!(own_root(Path::new("/srv/x"), None).as_deref(), Some("/srv"));
    }

    /// The system's folders, the Windows ones in any case.
    #[test]
    fn system_paths() {
        for p in [
            "/usr",
            "/usr/bin",
            "/etc/irsync",
            "/Library/x",
            "/System/x",
            r"C:\Program Files\irsync",
            r"c:\windows\system32",
            r"\\?\C:\Windows\x",
        ] {
            assert!(system_path(p), "{p}");
        }
        for p in [
            "/usrx",
            "/var",
            "/var/tmp",
            "/library",
            r"C:\Users\alice",
            r"C:\Windowsx",
            r"D:\Windows",
        ] {
            assert!(!system_path(p), "{p}");
        }
    }

    /// A config path and state directory outside the home are recorded by
    /// their folders.
    #[test]
    fn own_paths_outside_the_home_are_roots() {
        let state = tempfile::tempdir().unwrap();
        let (tmp, files) = setup(&format!(
            "unsafe_config_allowed = true\nstate_dir = {}\n",
            lit(&state.path().join("st"))
        ));
        let home = tempfile::tempdir().unwrap();
        let vars = ["HOME", "USERPROFILE"]
            .map(|k| (k.to_string(), home.path().as_os_str().to_owned()))
            .into();
        let facts = Facts::with_env(&files, vars);
        let p = facts.private();
        for want in [tmp.path(), state.path()] {
            assert!(
                p.roots.contains(&want.to_string_lossy().into_owned()),
                "{want:?} in {p:?}"
            );
        }
    }

    /// A relative config path is recorded by its absolute folder, never
    /// as `.`, which would match inside unrelated text.
    #[test]
    fn relative_own_paths_are_made_absolute() {
        let files = FilesArgs {
            config: Some(PathBuf::from("./irsync-show-test.toml")),
            passphrase_file: None,
            identity: None,
        };
        let home = tempfile::tempdir().unwrap();
        let vars = ["HOME", "USERPROFILE"]
            .map(|k| (k.to_string(), home.path().as_os_str().to_owned()))
            .into();
        let facts = Facts::with_env(&files, vars);
        let p = facts.private();
        let cwd = std::env::current_dir()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            p.roots.iter().all(|r| Path::new(r).is_absolute()),
            "{:?}",
            p.roots
        );
        // A checkout in a system folder, as /opt on a dedicated runner
        // (ADR-0066-dedicated-runners), is no root, like any other there.
        assert_eq!(
            p.roots.contains(&cwd),
            !system_path(&cwd),
            "{cwd:?} in {:?}",
            p.roots
        );
    }

    /// The config error's kind: the loader's, or TOML's own.
    #[test]
    fn config_error_kinds() {
        let cases = [
            (
                "unsafe_config_allowed = true\nno_such_key = 1\n",
                UNKNOWN_KEY,
            ),
            ("unsafe_config_allowed = true\nx = = 1\n", TOML_SYNTAX),
            (
                "unsafe_config_allowed = true\n[defaults]\nparallel = \"x\"\n",
                OTHER_ERROR,
            ),
        ];
        for (text, kind) in cases {
            let (_tmp, files) = setup(text);
            // Private, so a file TOML cannot read is not refused as open
            // to others first.
            platform::set_mode_path_following(files.config.as_ref().unwrap(), 0o600).unwrap();
            let facts = Facts::with_env(&files, Vec::new());
            let c = facts.config_file();
            assert_eq!(c.get("parses"), Some(&Node::Bool(false)), "{text}");
            assert_eq!(c.get("error_kind"), Some(&Node::from(kind)), "{text}");
        }
        let (_tmp, files) = setup("unsafe_config_allowed = true\n");
        let facts = Facts::with_env(&files, Vec::new());
        assert_eq!(facts.config_file().get("error_kind"), None);
    }

    /// A config file other users can read is refused, and says so.
    #[cfg(unix)]
    #[test]
    fn config_open_to_others_kind() {
        let (_tmp, files) = setup("x = = 1\n");
        let path = files.config.as_ref().unwrap();
        platform::set_mode_path_following(path, 0o644).unwrap();
        let facts = Facts::with_env(&files, Vec::new());
        let c = facts.config_file();
        assert_eq!(
            c.get("error_kind"),
            Some(&Node::from(OPEN_TO_OTHERS)),
            "{c:?}"
        );
    }

    /// A missing client key is reported missing, and not made.
    #[test]
    fn missing_key_is_reported_not_generated() {
        let tmp = tempfile::tempdir().unwrap();
        let key = tmp.path().join("id_ed25519");
        let (_c, files) = setup(&format!(
            "unsafe_config_allowed = true\n[defaults]\nidentity = {}\n",
            lit(&key)
        ));
        let facts = Facts::with_env(&files, Vec::new());
        let id = facts.client_identity();
        assert_eq!(id.get("exists"), Some(&Node::Bool(false)), "{id:?}");
        assert_eq!(id.get("chosen_by"), Some(&Node::Str("config".into())));
        assert!(!key.exists());

        // Named on the command line: the same, and said so.
        let flag = FilesArgs {
            identity: Some(PathBuf::from(&key)),
            ..files
        };
        let facts = Facts::with_env(&flag, Vec::new());
        let id = facts.client_identity();
        assert_eq!(id.get("chosen_by"), Some(&Node::Str("--identity".into())));
        assert_eq!(id.get("exists"), Some(&Node::Bool(false)));
        assert!(!key.exists());
    }

    /// Names, ids, roots and addresses are recorded as the file has them,
    /// names in config order.
    #[test]
    fn private_values_are_recorded() {
        let id = iroh::SecretKey::from_bytes(&[7; 32]).public().to_string();
        let data = tempfile::tempdir().unwrap();
        let root = data.path().join("photos");
        let (_tmp, files) = setup(&format!(
            "unsafe_config_allowed = true\n\
             [servers.zeta]\nendpoint_id = \"{id}\"\naddress = [\"10.0.0.1:7000\"]\n\
             ssh = \"alice@box.example\"\nssh_aliases = [\"box\", \"box.lan\"]\n\
             [clients.phone]\nclient_id = \"{id}\"\n\
             [servers.alpha]\nendpoint_id = \"{id}\"\nrelay = \"https://relay.example\"\n\
             [exports.photos]\npath = {}\n",
            lit(&root)
        ));
        let facts = Facts::with_env(&files, Vec::new());
        assert!(
            facts.config().is_ok(),
            "{:?}",
            facts.config().as_ref().err()
        );
        let p = facts.private();
        assert_eq!(
            p.names,
            [
                (NameKind::Server, "zeta".to_string()),
                (NameKind::Server, "alpha".to_string()),
                (NameKind::Client, "phone".to_string()),
                (NameKind::Export, "photos".to_string()),
            ]
        );
        assert_eq!(p.ids, [id]);
        assert!(
            p.roots.contains(&root.to_string_lossy().into_owned()),
            "{p:?}"
        );
        assert!(p.secrets.contains(&"10.0.0.1:7000".to_string()), "{p:?}");
        assert!(p.secrets.contains(&"https://relay.example".to_string()));
        for ssh in ["alice@box.example", "box", "box.lan"] {
            assert!(p.secrets.contains(&ssh.to_string()), "{ssh} {p:?}");
        }
    }

    /// A key that exists: its public half is read, and its id and line
    /// recorded as private.
    #[test]
    fn existing_key_is_read_and_recorded() {
        let tmp = tempfile::tempdir().unwrap();
        let key = tmp.path().join("id_ed25519");
        let secret = irsync_engine::identity::generate_openssh(&key, "irsync").unwrap();
        let files = FilesArgs {
            config: Some(tmp.path().join("none.toml")),
            passphrase_file: None,
            identity: Some(key),
        };
        let facts = Facts::with_env(&files, Vec::new());
        let id = facts.client_identity();
        let want = secret.public().to_string();
        assert_eq!(id.get("endpoint_id"), Some(&Node::Str(want.clone())));
        assert_eq!(id.get("encrypted"), Some(&Node::Bool(false)));
        let p = facts.private();
        assert_eq!(p.ids, [want]);
        assert!(
            p.public_keys.iter().any(|s| s.starts_with("ssh-ed25519 ")),
            "{p:?}"
        );
    }

    /// Every group gathers on this machine without stopping, and a fact it
    /// cannot find is an error in its group, not a failure. All but the
    /// binary, whose hash takes seconds in a debug build; the end-to-end
    /// tests cover it.
    #[test]
    fn every_group_gathers() {
        let data = tempfile::tempdir().unwrap();
        let (_tmp, files) = setup(&format!(
            "unsafe_config_allowed = true\nstate_dir = {}\n",
            lit(&data.path().join("no-such-state"))
        ));
        let vars = std::env::vars_os()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v))
            .collect();
        let facts = Facts::with_env(&files, vars);
        for g in [
            facts.build(),
            facts.path_hits(),
            facts.config_file(),
            facts.client_identity(),
            facts.daemon_identity(),
            facts.state(),
            facts.daemon(),
            facts.service(),
            facts.index(),
            facts.env(),
            facts.system(),
        ] {
            assert!(matches!(g, Node::Map(m) if !m.is_empty()), "{g:?}");
        }
        assert_eq!(facts.filled().len(), 11);
        assert_eq!(facts.state().get("exists"), Some(&Node::Bool(false)));
        assert_eq!(
            facts.daemon().get("lock"),
            Some(&Node::Str("not held".into()))
        );
    }
}
