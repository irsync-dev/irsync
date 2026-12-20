//! Authorisation: which endpoint may access which exports.
//!
//! A client's [`Permissions`] are its grants (an `rw` or `ro` entry in an
//! export's own lists) and its rights (`all_exports`, `all_paths` and
//! `admin` on its `[clients]` entry); each gives an [`Access`].

use crate::manage::ManageError;
use iroh::EndpointId;
use irsync_engine::config::clients::Clients;
use irsync_engine::config::exports::{Export, Exports};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::Paths;
use irsync_engine::config::ConfigError;
use irsync_engine::manage::own_folders::{self, OwnFolders};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

pub use irsync_engine::config::access::Access;

/// What one client may do: its grants and its rights.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    /// The access each export's own grants give it.
    pub exports: BTreeMap<String, Access>,
    /// The client's right over every export that is not automatic
    /// (`all_exports`).
    pub all_exports: Option<Access>,
    /// The client's right over any path (`all_paths`), when the daemon
    /// allows it (`allow_all_paths`).
    pub all_paths: Option<Access>,
    /// The client's right over the admin service (`admin`): `rw` reads and
    /// changes the configuration, `ro` reads it.
    pub admin: Option<Access>,
}

impl Permissions {
    /// True when they cover nothing at all (no grants, no
    /// `all_exports`, no `all_paths`, no `admin`).
    pub fn is_empty(&self) -> bool {
        self.exports.is_empty()
            && self.all_exports.is_none()
            && self.all_paths.is_none()
            && self.admin.is_none()
    }

    /// The access this key has to `export`, named `name`: its own entry,
    /// else its `all_exports`, except that `all_exports` never reaches an
    /// automatic export; those belong to the client they were made for.
    pub fn access_to(&self, name: &str, export: &Export) -> Option<Access> {
        match self.exports.get(name) {
            Some(a) => Some(*a),
            None if export.auto => None,
            None => self.all_exports,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthzError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Another irsync is editing the config file right now.
    #[error("cannot add an automatic export, the config is locked: {0}")]
    Locked(ManageError),
    #[error("cannot add an automatic export: {0}")]
    Manage(ManageError),
}

impl From<ManageError> for AuthzError {
    fn from(e: ManageError) -> Self {
        match e {
            ManageError::Locked { .. } => AuthzError::Locked(e),
            e => AuthzError::Manage(e),
        }
    }
}

/// Who may use which export, as of one read of the config.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub exports: BTreeMap<String, Export>,
    permissions: HashMap<EndpointId, Permissions>,
}

/// The stronger of two accesses: `rw` beats `ro`.
fn stronger(a: Access, b: Access) -> Access {
    if a == Access::ReadWrite {
        a
    } else {
        b
    }
}

/// Raises `slot` to `access`, as [`stronger`] says; nothing lowers it.
fn raise(slot: &mut Option<Access>, access: Option<Access>) {
    if let Some(a) = access {
        *slot = Some(slot.map_or(a, |s| stronger(s, a)));
    }
}

impl Snapshot {
    /// The rights of each client entry (`all_paths` only when
    /// `allow_all_paths`), and every grant entry resolved against
    /// `clients` (a client name first, then a raw EndpointId). Wherever two
    /// sources give one id a right, `rw` beats `ro`. An entry that
    /// resolves to nobody is skipped with a warning.
    pub fn from_files(clients: &Clients, exports: &Exports, allow_all_paths: bool) -> Snapshot {
        let mut permissions: HashMap<EndpointId, Permissions> = HashMap::new();
        for c in clients.entries.values() {
            let all_paths = c.all_paths.filter(|_| allow_all_paths);
            if c.all_exports.is_none() && all_paths.is_none() && c.admin.is_none() {
                continue;
            }
            let g = permissions.entry(c.client_id).or_default();
            raise(&mut g.all_exports, c.all_exports);
            raise(&mut g.all_paths, all_paths);
            raise(&mut g.admin, c.admin);
        }
        for (name, e) in &exports.exports {
            let lists = [(&e.rw, Access::ReadWrite), (&e.ro, Access::ReadOnly)];
            for (list, access) in lists {
                for entry in list {
                    let Ok(id) = clients.resolve_client(entry) else {
                        tracing::warn!(entry = %entry, export = %name, "grant entry matches nobody");
                        continue;
                    };
                    let g = permissions.entry(id).or_default();
                    g.exports
                        .entry(name.clone())
                        .and_modify(|a| *a = stronger(*a, access))
                        .or_insert(access);
                }
            }
        }
        // An automatic export was made for a client with `all_paths` and
        // names it in its own list. The level written there does not count:
        // the client gets its `all_paths` level now, so lowering or raising
        // it takes effect at once, and removing it (or turning
        // `allow_all_paths` off) ends access through the export.
        for g in permissions.values_mut() {
            let level = g.all_paths;
            g.exports.retain(|name, access| {
                if exports.exports.get(name).is_none_or(|e| !e.auto) {
                    return true;
                }
                match level {
                    Some(l) => {
                        *access = l;
                        true
                    }
                    None => false,
                }
            });
        }
        Snapshot {
            exports: exports.exports.clone(),
            permissions,
        }
    }

    /// The admin right of `id`; none when it has none.
    pub fn admin(&self, id: &EndpointId) -> Option<Access> {
        self.permissions.get(id).and_then(|g| g.admin)
    }

    /// The permissions of `id`; empty when it may do nothing.
    pub fn permissions(&self, id: &EndpointId) -> Permissions {
        self.permissions.get(id).cloned().unwrap_or_default()
    }

    /// The access `id` has to the export `name`; none when there is no
    /// such export. An automatic export never comes from `all_exports`.
    pub fn access(&self, id: &EndpointId, name: &str) -> Option<Access> {
        self.permissions(id)
            .access_to(name, self.exports.get(name)?)
    }

    /// True when `id` may read (or, with `write`, write) the export `name`.
    pub fn allows(&self, id: &EndpointId, name: &str, write: bool) -> bool {
        self.access(id, name).is_some_and(|a| a.permits(write))
    }

    /// [`Authorizer::add_auto_export`] in this snapshot only: nothing is
    /// written anywhere. A dry run uses it, which must change nothing on
    /// the server (#456).
    pub fn add_auto_export(&mut self, root: &Path, client: EndpointId, access: Access) {
        if covered(self, root, &client) {
            return;
        }
        let name = crate::manage::exports::unique_auto_name(root, |n| self.exports.contains_key(n));
        let listed = vec![client.to_string()];
        let (rw, ro) = match access {
            Access::ReadWrite => (listed, Vec::new()),
            Access::ReadOnly => (Vec::new(), listed),
        };
        let export = Export {
            path: root.to_path_buf(),
            read_only: false,
            index_at_start: false,
            fsync: false,
            auto: true,
            rw,
            ro,
        };
        self.exports.insert(name.clone(), export);
        let permissions = self.permissions.entry(client).or_default();
        permissions.exports.insert(name, access);
    }
}

pub trait Authorizer: Send + Sync {
    /// The current exports and grants. Errors fail closed.
    fn snapshot(&self) -> Result<Snapshot, AuthzError>;

    /// Makes sure an export `client` may use contains `root` (a canonical
    /// absolute directory): when none does, adds an automatic export of
    /// `root` that lists `client` with `access`, seen by the next
    /// [`Authorizer::snapshot`].
    fn add_auto_export(
        &self,
        root: &Path,
        client: EndpointId,
        access: Access,
    ) -> Result<(), AuthzError>;

    /// The config file the grants are read from; none when they are not
    /// from a file (then there is nothing to administer).
    fn config_path(&self) -> Option<&Path> {
        None
    }

    /// The folders no export may hold (see [`own_folders`]); none when
    /// the grants are not from a file.
    fn own_folders(&self) -> Result<Option<OwnFolders>, AuthzError> {
        Ok(None)
    }
}

/// How long [`FileAuthorizer::add_auto_export`] waits for a config lock
/// someone else holds (another connection adding its export, or an
/// `irsync export` command).
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Takes the lock of the config file `path` (see
/// [`crate::manage::lock_config`]), waiting up to [`LOCK_WAIT`] while
/// someone else holds it; then it is [`ManageError::Locked`]. Blocks:
/// call it off the async runtime.
pub(crate) fn lock_config_waiting(path: &Path) -> Result<crate::manage::ConfigLock, ManageError> {
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        match crate::manage::lock_config(path) {
            Err(ManageError::Locked { .. }) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => return r,
        }
    }
}

/// True when an export `client` may use in `snap` already contains `root`.
fn covered(snap: &Snapshot, root: &Path, client: &EndpointId) -> bool {
    crate::resolve::containing(root, &snap.exports, &snap.permissions(client), None).is_some()
}

/// Reads the config afresh on every
/// [`Authorizer::snapshot`].
pub struct FileAuthorizer {
    paths: Paths,
    /// The exports skipped for holding irsync's own files and already
    /// logged, by name and path: each is logged once.
    skipped: Mutex<BTreeSet<(String, std::path::PathBuf)>>,
}

impl FileAuthorizer {
    pub fn new(paths: Paths) -> Self {
        Self {
            paths,
            skipped: Mutex::new(BTreeSet::new()),
        }
    }
}

impl Authorizer for FileAuthorizer {
    /// An export that holds irsync's own files, written into the file by
    /// hand (every command refuses to), is left out, with a warning the
    /// first time; the others are served.
    fn snapshot(&self) -> Result<Snapshot, AuthzError> {
        let config = Config::load(&self.paths)?;
        let breaking = own_folders::breaking(&config, &self.paths.config);
        let mut exports = config.exports.clone();
        if !breaking.is_empty() {
            let mut skipped = self.skipped.lock().unwrap_or_else(PoisonError::into_inner);
            for (name, path, why) in breaking {
                exports.exports.remove(&name);
                if skipped.insert((name.clone(), path)) {
                    tracing::warn!(export = %name, "not serving export {name}: {why}");
                }
            }
        }
        Ok(Snapshot::from_files(
            &config.clients,
            &exports,
            config.settings.daemon.allow_all_paths,
        ))
    }

    fn own_folders(&self) -> Result<Option<OwnFolders>, AuthzError> {
        let config = Config::load(&self.paths)?;
        Ok(Some(OwnFolders::of(&self.paths.config, &config.settings)))
    }

    /// Edits the config file under its lock, so that two connections (or
    /// an `irsync export` command) cannot lose each other's change; the
    /// check for an export that already covers `root` is made under the
    /// same lock. A lock held by someone else is waited for, up to
    /// [`LOCK_WAIT`]. Blocks: call it off the async runtime.
    fn add_auto_export(
        &self,
        root: &Path,
        client: EndpointId,
        access: Access,
    ) -> Result<(), AuthzError> {
        use crate::manage::exports;
        let mut lock = lock_config_waiting(&self.paths.config)?;
        if covered(&self.snapshot()?, root, &client) {
            return Ok(());
        }
        let mut msg = lock.load()?;
        let name = exports::add_auto_export(&mut msg, root, client, access)?;
        lock.save(&mut msg)?;
        tracing::info!(
            export = %name,
            path = %root.display(),
            client = %client.fmt_short(),
            "added automatic export"
        );
        Ok(())
    }

    fn config_path(&self) -> Option<&Path> {
        Some(&self.paths.config)
    }
}

/// A set of exports and grants held in memory, for tests; automatic
/// exports are added to it.
pub struct MemoryAuthorizer {
    snapshot: Mutex<Snapshot>,
}

impl MemoryAuthorizer {
    pub fn single(id: EndpointId, permissions: Permissions) -> Self {
        Self {
            snapshot: Mutex::new(Snapshot {
                permissions: HashMap::from([(id, permissions)]),
                ..Snapshot::default()
            }),
        }
    }

    fn inner(&mut self) -> &mut Snapshot {
        self.snapshot
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds (or replaces) the permissions of one more key.
    pub fn with(mut self, id: EndpointId, permissions: Permissions) -> Self {
        self.inner().permissions.insert(id, permissions);
        self
    }

    /// Replaces the exports served.
    pub fn with_exports(mut self, exports: BTreeMap<String, Export>) -> Self {
        self.inner().exports = exports;
        self
    }
}

impl Authorizer for MemoryAuthorizer {
    fn snapshot(&self) -> Result<Snapshot, AuthzError> {
        Ok(self
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    /// Named as the config file would name it.
    fn add_auto_export(
        &self,
        root: &Path,
        client: EndpointId,
        access: Access,
    ) -> Result<(), AuthzError> {
        let mut snap = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        snap.add_auto_export(root, client, access);
        Ok(())
    }
}
