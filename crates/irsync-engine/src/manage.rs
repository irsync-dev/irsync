//! Shared editing layer for the config-managing commands: loading the
//! config file into its message and saving the message back (in the
//! writer's form, comments kept), and the interpretation of a command-line
//! "who" argument.

pub mod canonical;
pub mod container;
pub mod own_folders;
pub mod servers;
pub mod show;

use crate::config::clients::Clients;
use crate::config::file::Config;
use crate::config::paths::Paths;
use crate::config::reader::{self, CONFIG_VERSION};
use crate::config::servers::Servers;
use crate::config::{writer, ConfigError};
use crate::identity::{endpoint_id_of_public_key, parse_endpoint_id};
use iroh::EndpointId;
use irsync_proto::config as pb;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ManageError {
    #[error("no home directory to expand ~")]
    NoHome,
    #[error(transparent)]
    NoPlace(#[from] crate::config::paths::NoPlace),
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("export {0:?} already exists")]
    Exists(String),
    #[error("no such entry {0:?}")]
    NotFound(String),
    #[error("server {0:?} already exists")]
    ServerExists(String),
    #[error("client {0:?} already exists")]
    ClientExists(String),
    #[error("client {name:?} is named by grants in {}: remove those grants first, or pass --force", lists.join(", "))]
    ClientInUse { name: String, lists: Vec<String> },
    #[error("{0:?} is not a valid export name")]
    BadExportName(String),
    #[error("{}", crate::config::exports::reserved(.0))]
    Reserved(String),
    #[error(
        "{0:?} is not a valid name: must not contain ':' or '/' and must be neither all, * nor an EndpointId"
    )]
    BadName(String),
    #[error("no open access: a client must be named (its name, an EndpointId, a public key line or a .pub file)")]
    NoOpenAccess,
    /// Grants name clients: a name that is only a server's names nobody.
    #[error("{0:?} is a server here, not a client; to grant that machine, add it as a client: irsync client add {0} ID")]
    NotAClient(String),
    #[error("{}: not a directory", .0.display())]
    NotADirectory(PathBuf),
    #[error("nothing to remove for {0:?}")]
    NothingToRemove(String),
    #[error("comment {0:?} contains control characters (such as a line break); retype the key line on one line")]
    BadComment(String),
    /// `reason` names the file and line itself; it is no error `source`, so
    /// a printed chain (`{:#}`) does not repeat it.
    #[error("refusing to save, the edited file would not load: {reason}")]
    Invalid { path: PathBuf, reason: ConfigError },
    #[error("{} is being edited by another irsync ({} exists); retry, or delete that file if no irsync is running", path.display(), lock.display())]
    Locked { path: PathBuf, lock: PathBuf },
    #[error("invalid key {0:?}")]
    BadKey(String),
    #[error("unknown key {0:?}")]
    UnknownKey(String),
    #[error("{0}")]
    BadValue(String),
    /// An export that would hold irsync's own files (see [`own_folders`]).
    #[error(
        "cannot export {}: {}",
        folder.display(),
        if *inside {
            format!("it lies inside {}, where irsync keeps its state; export a folder outside it", own.display())
        } else {
            format!("it holds {}, where irsync keeps its own files; export a folder that does not hold it", own.display())
        }
    )]
    OwnFolder {
        folder: PathBuf,
        own: PathBuf,
        inside: bool,
    },
    /// In a container, an export not on a folder mounted from outside it
    /// (see [`container`]).
    #[error(
        "cannot export {}: it is in the container's own files, which are lost when the container is replaced; mount a folder from the host there and export that",
        folder.display()
    )]
    NotMounted { folder: PathBuf },
}

/// A comment kept in a config file must be one line of printable text.
pub fn check_comment(c: &str) -> Result<(), ManageError> {
    if c.chars().any(char::is_control) {
        return Err(ManageError::BadComment(c.to_string()));
    }
    Ok(())
}

/// An endpoint id as the message holds it: its 32 bytes.
pub fn id_bytes(id: EndpointId) -> Vec<u8> {
    id.as_bytes().to_vec()
}

/// The id of 32 bytes; `None` for bytes that are no id.
pub fn id_of(bytes: &[u8]) -> Option<EndpointId> {
    let b = <[u8; 32]>::try_from(bytes).ok()?;
    EndpointId::from_bytes(&b).ok()
}

/// Load the config file for editing; a missing file is the empty message.
/// A file open to other users is refused as it is for use (see
/// [`Config::load`]), and a file the reader refuses is that error, with
/// its line.
pub fn load_message(path: &Path) -> Result<pb::Config, ManageError> {
    read_file(path)
}

/// The config file at `path` as [`reader::read`] reads it; see
/// [`load_message`].
fn read_file(path: &Path) -> Result<pb::Config, ManageError> {
    let text = match crate::config::read_optional(path) {
        Ok(t) => t.unwrap_or_default(),
        Err(ConfigError::Io { path, source }) => return Err(ManageError::Io { path, source }),
        Err(e) => return Err(e.into()),
    };
    Ok(reader::read(&text, path)?)
}

/// Save the config file, refusing a message that would not load; takes
/// and releases the file's lock (see [`lock_config`]). Like
/// [`ConfigLock::save`], it first writes clients by their names.
/// The file is read under the lock first, so a file that does not load
/// is not written over.
pub fn save_config(path: &Path, msg: &mut pb::Config) -> Result<(), ManageError> {
    let mut lock = lock_config(path)?;
    lock.load()?;
    lock.save(msg)
}

/// The typed config of `msg`; one that would not load is an error naming
/// `path`.
pub fn typed(msg: &pb::Config, path: &Path) -> Result<Config, ManageError> {
    Config::from_message(msg, path).map_err(|reason| ManageError::Invalid {
        path: path.to_path_buf(),
        reason,
    })
}

/// Puts the grants of `msg` into their canonical form (see
/// [`canonical::canonicalize`]) with the clients of `msg` itself, so a name
/// added in the same edit already counts. True when `msg` changed. A
/// message that would not load is an error naming `path`.
pub fn canonicalize_doc(msg: &mut pb::Config, path: &Path) -> Result<bool, ManageError> {
    let config = typed(msg, path)?;
    Ok(canonical::canonicalize(msg, &config.clients))
}

/// As [`canonicalize_doc`], for a message that the client `name` is
/// about to leave. When another client has the same EndpointId, `name` is
/// not counted: an id written in a grant is then written as that other
/// name and so does not stand in the way of the removal. An id that only
/// `name` names is written as `name`, and is found as a grant naming it.
pub fn canonicalize_without(
    msg: &mut pb::Config,
    path: &Path,
    name: &str,
) -> Result<bool, ManageError> {
    let mut clients = typed(msg, path)?.clients;
    let shared = clients.get(name).map(|e| e.client_id).is_some_and(|id| {
        clients
            .entries
            .iter()
            .any(|(other, e)| other != name && e.client_id == id)
    });
    if shared {
        clients.entries.remove(name);
    }
    Ok(canonical::canonicalize(msg, &clients))
}

/// Exclusive right to edit a config file, held from [`ConfigLock::load`] to
/// [`ConfigLock::save`] so that two edits cannot lose each other's change.
/// The lock is `<file>.lock` beside it, created exclusively, like git's: a
/// second editor is refused while it exists, and a crash leaves it behind
/// for the user to remove. The new content is written into it and renamed
/// over the file, so a save is atomic and releases the lock in one step.
#[derive(Debug)]
pub struct ConfigLock {
    path: PathBuf,
    lock: PathBuf,
    file: Option<std::fs::File>,
    /// The file as [`ConfigLock::load`] read it: an export that already
    /// broke the own-folders rule there may stay (see [`ConfigLock::save`]).
    loaded: Option<pb::Config>,
}

/// Takes the lock of `path`, creating its directory if needed.
pub fn lock_config(path: &Path) -> Result<ConfigLock, ManageError> {
    // The default config when the system names no folder for it: never
    // written, nor locked in the current directory.
    if path.as_os_str().is_empty() {
        return Err(crate::config::paths::NoPlace::Config.into());
    }
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(parent).map_err(|source| ManageError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let lock = parent.join(name);
    let how = crate::platform::Open {
        read: false,
        write: true,
        create: crate::platform::Create::New,
        truncate: false,
        nonblock: false,
        mode: 0o600,
    };
    match crate::platform::open_private(&lock, how) {
        Ok(file) => Ok(ConfigLock {
            path: path.to_path_buf(),
            lock,
            file: Some(file),
            loaded: None,
        }),
        // In use: a lock file that another editor is just releasing, on
        // Windows, where it can keep its name for a moment while it is
        // deleted. Still held, then, for anyone who waits.
        Err(e)
            if matches!(
                crate::platform::cause(&e),
                crate::platform::Cause::AlreadyThere | crate::platform::Cause::InUse
            ) =>
        {
            Err(ManageError::Locked {
                path: path.to_path_buf(),
                lock,
            })
        }
        Err(source) => Err(ManageError::Io { path: lock, source }),
    }
}

/// Changes the config file `config` under its lock: loads it, runs
/// `change` on it and saves the result. Returns what `change` returned and
/// the message as saved (a save writes clients by their names, see
/// [`ConfigLock::save`]). An error from `change` names the file (`in
/// PATH: ...`), and nothing is saved then.
pub fn edit<T, E: Into<anyhow::Error>>(
    config: &Path,
    change: impl FnOnce(&mut pb::Config) -> Result<T, E>,
) -> anyhow::Result<(T, pb::Config)> {
    edit_as_is(config, |msg| {
        change(msg).map_err(|e| e.into().context(format!("in {}", config.display())))
    })
}

/// [`edit`], with an error from `change` as it is.
pub fn edit_as_is<T>(
    config: &Path,
    change: impl FnOnce(&mut pb::Config) -> anyhow::Result<T>,
) -> anyhow::Result<(T, pb::Config)> {
    let mut lock = lock_config(config)?;
    let mut msg = lock.load()?;
    let value = change(&mut msg)?;
    lock.save(&mut msg)?;
    Ok((value, msg))
}

/// Loads the config files of `paths` as a whole and drops the result: a
/// command that would edit a file that does not load gets that error, not
/// a refused save.
pub fn load_first(paths: &Paths) -> Result<(), ConfigError> {
    Config::load(paths)?;
    Ok(())
}

impl ConfigLock {
    /// The file as it is now (empty when missing); see [`load_message`].
    pub fn load(&mut self) -> Result<pb::Config, ManageError> {
        let msg = read_file(&self.path)?;
        self.loaded = Some(msg.clone());
        Ok(msg)
    }

    /// Writes `msg` over the file, in the writer's form and the current
    /// layout (`config_version` [`CONFIG_VERSION`]), and releases the
    /// lock. Clients that have a name are written by it
    /// first (see [`canonicalize_doc`]), so every save leaves the file in
    /// one form. A message that would not load is refused and the file
    /// left as it was, and so is one with an export that holds irsync's
    /// own files ([`own_folders`]) unless the file loaded had that export
    /// at that path already (a hand edit the daemon skips; other edits
    /// still save).
    pub fn save(mut self, msg: &mut pb::Config) -> Result<(), ManageError> {
        msg.config_version = Some(CONFIG_VERSION);
        if canonicalize_doc(msg, &self.path)? {
            // The rewrite only renames and drops entries; checked all the same.
            typed(msg, &self.path)?;
        }
        self.check_own_folders(msg)?;
        let io = |source| ManageError::Io {
            path: self.lock.clone(),
            source,
        };
        let file = self.file.as_mut().expect("held until saved");
        file.write_all(writer::write(msg).as_bytes()).map_err(io)?;
        file.sync_all().map_err(io)?;
        // The mode the config has, so a save never opens up a file its
        // owner closed; 0600 for a new one, since it names exports, clients
        // and grants.
        crate::platform::set_saved_permissions(&self.lock, &self.path).map_err(io)?;
        std::fs::rename(&self.lock, &self.path).map_err(io)?;
        // Renamed away: nothing to remove on drop.
        self.file = None;
        Ok(())
    }
}

impl ConfigLock {
    /// The first export of `msg` that breaks the own-folders rule and
    /// did not, at the same path, in the file as loaded.
    fn check_own_folders(&self, msg: &pb::Config) -> Result<(), ManageError> {
        let before: Vec<(String, PathBuf)> = self
            .loaded
            .as_ref()
            .and_then(|m| Config::from_message(m, &self.path).ok())
            .map(|c| {
                own_folders::breaking(&c, &self.path)
                    .into_iter()
                    .map(|(name, path, _)| (name, path))
                    .collect()
            })
            .unwrap_or_default();
        let after = typed(msg, &self.path)?;
        match own_folders::breaking(&after, &self.path)
            .into_iter()
            .find(|(name, path, _)| !before.iter().any(|(n, p)| n == name && p == path))
        {
            Some((_, _, err)) => Err(err),
            None => Ok(()),
        }
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = std::fs::remove_file(&self.lock);
        }
    }
}

/// How a command-line "who" argument is understood.
#[derive(Debug, Clone)]
pub enum ClientSpec {
    Name(String),
    Id {
        id: EndpointId,
        comment: Option<String>,
    },
}

impl ClientSpec {
    /// `who` as a client name of `clients`, a public key (a line or a
    /// `.pub` file) or an EndpointId. A name that only `servers` has is
    /// refused: grants name clients.
    pub fn parse(
        who: &str,
        clients: &Clients,
        servers: &Servers,
    ) -> Result<ClientSpec, ManageError> {
        Self::parse_with(who, clients, servers, true)
    }

    /// As [`ClientSpec::parse`], without reading a file: for a `who` sent by
    /// a remote client, which names nothing on this machine's disk.
    pub fn parse_text(
        who: &str,
        clients: &Clients,
        servers: &Servers,
    ) -> Result<ClientSpec, ManageError> {
        Self::parse_with(who, clients, servers, false)
    }

    /// The `who` of `grant remove`: text that names no known client (a name
    /// no longer in the clients table, or a server's) still matches grant
    /// entries literally, so `parsed` failing for that reason is the text
    /// itself.
    pub fn or_literal(
        who: &str,
        parsed: Result<ClientSpec, ManageError>,
    ) -> Result<ClientSpec, ManageError> {
        match parsed {
            Err(ManageError::Config(ConfigError::BadClient(_)) | ManageError::NotAClient(_)) => {
                Ok(ClientSpec::Name(who.to_string()))
            }
            other => other,
        }
    }

    fn parse_with(
        who: &str,
        clients: &Clients,
        servers: &Servers,
        files: bool,
    ) -> Result<ClientSpec, ManageError> {
        if who == "all" || who == "*" {
            return Err(ManageError::NoOpenAccess);
        }
        if clients.get(who).is_some() {
            return Ok(ClientSpec::Name(who.to_string()));
        }
        if servers.get(who).is_some() {
            return Err(ManageError::NotAClient(who.to_string()));
        }
        let bad = || ManageError::Config(ConfigError::BadClient(who.to_string()));
        if files {
            if let Ok(text) = std::fs::read_to_string(who) {
                if let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
                    if let Ok(pk) = ssh_key::PublicKey::from_openssh(line) {
                        return Self::from_key(&pk)?.ok_or_else(bad);
                    }
                }
            }
        }
        if who.starts_with("ssh-") {
            let pk = ssh_key::PublicKey::from_openssh(who).map_err(|_| bad())?;
            return Self::from_key(&pk)?.ok_or_else(bad);
        }
        if let Ok(id) = parse_endpoint_id(who) {
            return Ok(ClientSpec::Id { id, comment: None });
        }
        Err(bad())
    }

    /// `None` when the key is not Ed25519; an error when its comment is
    /// not one line of printable text.
    fn from_key(pk: &ssh_key::PublicKey) -> Result<Option<ClientSpec>, ManageError> {
        // A comment is bytes. One from a pasted line is always UTF-8, since
        // the line was text; the error is there in case a key ever reaches
        // this from somewhere else.
        let comment = pk
            .comment()
            .as_str()
            .map_err(|_| ManageError::BadComment(pk.comment().to_string()))?;
        check_comment(comment)?;
        let Some(id) = endpoint_id_of_public_key(pk) else {
            return Ok(None);
        };
        let comment = if comment.is_empty() {
            None
        } else {
            Some(comment.to_string())
        };
        Ok(Some(ClientSpec::Id { id, comment }))
    }

    /// What a save writes for this client: the name, also for an id that
    /// `clients` has a name for; else the id in hex.
    pub fn written(&self, clients: &Clients) -> String {
        match self {
            ClientSpec::Id { id, .. } => clients
                .name_of(id)
                .map_or_else(|| id.to_string(), str::to_string),
            ClientSpec::Name(a) => a.clone(),
        }
    }

    /// The text stored in a config entry: the name, or the id in hex.
    pub fn entry(&self) -> String {
        match self {
            ClientSpec::Name(a) => a.clone(),
            ClientSpec::Id { id, .. } => id.to_string(),
        }
    }
}
