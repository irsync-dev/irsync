//! The calls the web admin's page makes to the web admin, as JSON over
//! HTTP. The server (`irsync-web`) and the page (`web/irsync-web-app`)
//! both use these types, so the two cannot drift apart.
//!
//! Every change is a `POST` with `Content-Type: application/json`. A
//! refusal answers with an HTTP error status and an [`ErrorReply`].

use serde::{Deserialize, Serialize};

/// `GET`: [`StateReply`].
pub const STATE: &str = "/api/state";
/// `POST` [`SetupRequest`]: [`StateReply`], and a session cookie.
pub const SETUP: &str = "/api/setup";
/// `POST` [`LoginRequest`]: [`StateReply`], and a session cookie.
pub const LOGIN: &str = "/api/login";
/// `POST` `{}`: [`StateReply`], and the cookie cleared.
pub const LOGOUT: &str = "/api/logout";
/// `GET`, logged in: [`ViewReply`].
pub const VIEW: &str = "/api/view";
/// `POST` [`BrowseRequest`]: [`BrowseReply`], the folder picker.
pub const BROWSE: &str = "/api/browse";
/// `POST` [`FolderAdd`]: [`Done`].
pub const FOLDER_ADD: &str = "/api/folder/add";
/// `POST` [`FolderSet`]: [`Done`].
pub const FOLDER_SET: &str = "/api/folder/set";
/// `POST` [`Rename`]: [`Done`].
pub const FOLDER_RENAME: &str = "/api/folder/rename";
/// `POST` [`Named`]: [`Done`].
pub const FOLDER_REMOVE: &str = "/api/folder/remove";
/// `POST` [`AccessSet`]: [`Done`]. Who may use a folder.
pub const FOLDER_ACCESS: &str = "/api/folder/access";
/// `POST` [`DeviceSet`]: [`Done`]. A device's server-wide rights.
pub const DEVICE_SET: &str = "/api/device/set";
/// `POST` [`Rename`]: [`Done`].
pub const DEVICE_RENAME: &str = "/api/device/rename";
/// `POST` [`Named`]: [`Done`].
pub const DEVICE_REMOVE: &str = "/api/device/remove";
/// `GET`: [`InvitesReply`], the open invites.
pub const INVITES: &str = "/api/invites";
/// `POST` [`InviteRequest`]: [`InviteMade`].
pub const INVITE_CREATE: &str = "/api/invite/create";
/// `POST` [`Numbered`]: [`Done`].
pub const INVITE_CANCEL: &str = "/api/invite/cancel";
/// `GET`: [`IndexingReply`].
pub const INDEXING: &str = "/api/indexing";
/// `POST` [`Named`] (the folder): [`IndexRunInfo`], as the run started.
/// The run goes on in the daemon; [`INDEXING`] says how it stands.
pub const INDEX_START: &str = "/api/index/start";

/// The shortest password the web admin takes, in characters.
pub const MIN_PASSWORD_CHARS: usize = 12;
/// The longest, in bytes: hashing is slow on purpose, and must stay so
/// for one try, not for a megabyte of it.
pub const MAX_PASSWORD_BYTES: usize = 1024;

/// What the page should show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// No password yet: the one-time code and a new password.
    Setup,
    /// A password is set and this browser is not logged in.
    Login,
    /// Logged in.
    In,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateReply {
    pub state: Stage,
}

/// The first visit: the code the web admin printed, and a new password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupRequest {
    pub code: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginRequest {
    pub password: String,
}

/// Read-only or read-write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Ro,
    Rw,
}

/// The daemon the web admin manages: its folders and the devices it knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewReply {
    /// The daemon's id, as `irsync id` prints it.
    pub daemon_id: String,
    /// Whether `[daemon] allow_all_paths` lets a device with the
    /// `all_paths` right reach any path.
    pub allow_all_paths: bool,
    /// The exports, in file order.
    pub folders: Vec<Folder>,
    /// The clients, in file order.
    pub devices: Vec<Device>,
}

/// An export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    /// With `~` expanded.
    pub path: String,
    pub read_only: bool,
    pub index_at_start: bool,
    /// Who may change it, and who may only read it: client names, or ids
    /// of clients the file does not name.
    pub rw: Vec<String>,
    pub ro: Vec<String>,
}

/// A client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    /// Its id, as `irsync id` prints it.
    pub id: String,
    pub rights: Rights,
    /// The web admin's own key: removing it, or taking its `admin` right,
    /// would lock this page out, so the web admin refuses both.
    pub this_web_admin: bool,
}

/// A client's server-wide rights; `None` for a right it does not have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rights {
    /// Change (`rw`) or read (`ro`) the server's settings remotely.
    pub admin: Option<Access>,
    /// Use every export.
    pub all_exports: Option<Access>,
    /// Use any path, when the daemon allows it.
    pub all_paths: Option<Access>,
}

/// A change was made: what `irsync` would print for it, one line each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    pub said: Vec<String>,
}

/// Something named by its name: a folder or a device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rename {
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Numbered {
    pub number: u64,
}

/// The folders inside `path`; an empty `path` asks for the roots only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowseRequest {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowseReply {
    /// Where browsing may start (`[daemon] browse_roots`).
    pub roots: Vec<String>,
    /// The folder looked into, `~` expanded; empty for the roots only.
    pub path: String,
    /// The folders directly inside it, sorted.
    pub names: Vec<String>,
    /// There were more than `names` holds.
    pub more: bool,
}

/// Share a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderAdd {
    /// Absolute, or under `~`.
    pub path: String,
    /// Empty: the daemon names it after the folder.
    pub name: String,
    pub read_only: bool,
    pub index_at_start: bool,
}

/// A folder's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSet {
    pub name: String,
    pub read_only: bool,
    pub index_at_start: bool,
}

/// What `device` may do with `folder`; `None` takes its access away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessSet {
    pub folder: String,
    pub device: String,
    pub access: Option<Access>,
}

/// A device's server-wide rights, all three at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSet {
    pub name: String,
    pub rights: Rights,
}

/// A folder an invite gives, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteGrant {
    pub folder: String,
    pub access: Access,
}

/// Make an invite for a new device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteRequest {
    /// At least one.
    pub grants: Vec<InviteGrant>,
    /// How long the code works, in seconds.
    pub lifetime_secs: u32,
}

/// An open invite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteInfo {
    pub number: u64,
    pub grants: Vec<InviteGrant>,
    /// Who made it, as the audit log names it.
    pub created_by: String,
    /// Unix seconds.
    pub created_at: u64,
    pub expires_at: u64,
}

/// A new invite and its code. The code is shown only here: the daemon
/// keeps only a hash of its secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteMade {
    pub code: String,
    pub invite: InviteInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitesReply {
    pub invites: Vec<InviteInfo>,
}

/// An indexing run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexRunInfo {
    /// The folder's name when the run started.
    pub folder: String,
    pub path: String,
    /// Who started it; empty when `index_at_start` did.
    pub started_by: String,
    /// Unix seconds.
    pub started_at: u64,
    /// Unix seconds; 0 while it runs.
    pub ended_at: u64,
    pub examined: u64,
    pub hashed: u64,
    pub bytes: u64,
    pub failed: u64,
    /// The walk could not list everything.
    pub incomplete: bool,
    /// Why the run failed as a whole; empty when it did not.
    pub error: String,
}

/// The latest run per folder, in path order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexingReply {
    pub runs: Vec<IndexRunInfo>,
}

/// Why a call was refused, in words for the person at the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorReply {
    pub error: String,
}

/// Why `password` cannot be the web admin's password, or `None`.
pub fn password_problem(password: &str) -> Option<String> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Some(format!(
            "the password needs at least {MIN_PASSWORD_CHARS} characters"
        ));
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Some(format!(
            "the password may have at most {MAX_PASSWORD_BYTES} bytes"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stage_is_written_in_lowercase() {
        let s = serde_json::to_string(&StateReply { state: Stage::In }).unwrap();
        assert_eq!(s, r#"{"state":"in"}"#);
        let back: StateReply = serde_json::from_str(r#"{"state":"setup"}"#).unwrap();
        assert_eq!(back.state, Stage::Setup);
    }

    #[test]
    fn access_is_written_in_lowercase_and_none_as_null() {
        let a = AccessSet {
            folder: "photos".to_string(),
            device: "laptop".to_string(),
            access: Some(Access::Ro),
        };
        let s = serde_json::to_string(&a).unwrap();
        assert_eq!(s, r#"{"folder":"photos","device":"laptop","access":"ro"}"#);
        let none: AccessSet =
            serde_json::from_str(r#"{"folder":"p","device":"d","access":null}"#).unwrap();
        assert_eq!(none.access, None);
    }

    #[test]
    fn a_password_needs_twelve_characters_counted_as_characters() {
        assert!(password_problem("elevenchars").is_some());
        assert!(password_problem("twelve chars").is_none());
        // Twelve characters, more bytes.
        assert!(password_problem("ääääääääääää").is_none());
        assert!(password_problem(&"x".repeat(1025)).is_some());
    }
}
