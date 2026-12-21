//! The web admin's one password: stored as an argon2 hash in a file
//! next to the web admin's key, readable only by its account, never in
//! `irsync.toml` (which every admin may read).

use std::path::{Path, PathBuf};

use anyhow::Context;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Argon2, PasswordHash};

pub use irsync_web_api::{password_problem as problem, MAX_PASSWORD_BYTES as MAX_BYTES};

/// The hash file for the web admin whose key is `identity`.
pub fn path_for(identity: &Path) -> PathBuf {
    identity.with_file_name("web_admin_password")
}

/// The hash of `password`, with a fresh salt, as the file holds it.
pub fn hash(password: &str) -> anyhow::Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("hashing the password: {e}"))
}

/// Whether `password` is the one hashed in `stored`. A hash that does
/// not parse matches nothing.
pub fn verify(stored: &str, password: &str) -> bool {
    if password.len() > MAX_BYTES {
        return false;
    }
    PasswordHash::new(stored.trim()).ok().is_some_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

/// The hash in `path`, or `None` when there is no file: no password is
/// set yet.
pub fn read(path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(Some(s.trim().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Writes `hash` to `path`, readable only by this account.
pub fn write(path: &Path, hash: &str) -> anyhow::Result<()> {
    irsync_engine::fs::private::write(path, format!("{hash}\n"))
        .with_context(|| format!("writing {}", path.display()))
}

// The tests sit in a file of their own so that CodeQL skips them: their
// sample passwords are not secrets (codeql.yml).
#[cfg(test)]
mod tests;
