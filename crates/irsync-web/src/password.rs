//! The web admin's one password: stored as an argon2 hash in a file
//! next to the web admin's key, readable only by its account, never in
//! `irsync.toml` (which every admin may read).

use std::path::{Path, PathBuf};

use anyhow::Context;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Argon2, PasswordHash};

/// The shortest password the page takes, in characters.
pub const MIN_CHARS: usize = 12;

/// The longest, in bytes: hashing is slow on purpose, and must stay so
/// for one try, not for a megabyte of it.
pub const MAX_BYTES: usize = 1024;

/// The hash file for the web admin whose key is `identity`.
pub fn path_for(identity: &Path) -> PathBuf {
    identity.with_file_name("web_admin_password")
}

/// Why `password` cannot be the new password, if it cannot.
pub fn problem(password: &str) -> Option<String> {
    if password.chars().count() < MIN_CHARS {
        return Some(format!(
            "the password needs at least {MIN_CHARS} characters"
        ));
    }
    if password.len() > MAX_BYTES {
        return Some(format!("the password may have at most {MAX_BYTES} bytes"));
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_verifies_its_password_only() {
        let h = hash("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"), "{h}");
        assert!(verify(&h, "correct horse battery"));
        assert!(!verify(&h, "correct horse battery "));
        assert!(!verify("not a hash", "correct horse battery"));
        assert_ne!(h, hash("correct horse battery").unwrap(), "salted");
    }

    #[test]
    fn short_and_huge_passwords_are_refused() {
        assert!(problem("eleven char").is_some());
        assert!(problem("twelve chars").is_none());
        assert!(problem("äöüäöüäöüäöü").is_none(), "characters, not bytes");
        assert!(problem(&"x".repeat(MAX_BYTES + 1)).is_some());
    }

    #[test]
    fn the_file_sits_beside_the_key_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let p = path_for(&dir.path().join("web_admin_ed25519"));
        assert_eq!(p, dir.path().join("web_admin_password"));
        assert_eq!(read(&p).unwrap(), None);
        write(&p, "$argon2id$x").unwrap();
        assert_eq!(read(&p).unwrap().as_deref(), Some("$argon2id$x"));
    }
}
