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
/// `GET`, logged in: [`ServerReply`].
pub const SERVER: &str = "/api/server";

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

/// The daemon the web admin manages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerReply {
    /// The daemon's id, as `irsync id` prints it.
    pub daemon_id: String,
    /// Its exports' names.
    pub exports: Vec<String>,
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
    fn a_password_needs_twelve_characters_counted_as_characters() {
        assert!(password_problem("elevenchars").is_some());
        assert!(password_problem("twelve chars").is_none());
        // Twelve characters, more bytes.
        assert!(password_problem("ääääääääääää").is_none());
        assert!(password_problem(&"x".repeat(1025)).is_some());
    }
}
