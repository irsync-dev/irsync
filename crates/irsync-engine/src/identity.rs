//! Endpoint identities: the Ed25519 secret key an endpoint holds, kept in
//! an OpenSSH key file, and the `EndpointId` (its public key) others know
//! it by.

use iroh::{EndpointId, SecretKey};
use ssh_key::getrandom::SysRng;
use ssh_key::rand_core::UnwrapErr;
use ssh_key::{Algorithm, LineEnding, PrivateKey};
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{}: {source}", path.display())]
    File {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("SSH key error: {0}")]
    Ssh(#[from] ssh_key::Error),
    #[error("private key is encrypted; a passphrase is required")]
    PassphraseRequired,
    #[error(
        "private key {0} is encrypted and no passphrase is available: set IRSYNC_PASSPHRASE, \
         use --passphrase-file, or run from a terminal"
    )]
    NoPassphraseSource(PathBuf),
    #[error("{0}")]
    TooOpen(String),
    #[error("passphrase file {0} is empty")]
    EmptyPassphraseFile(PathBuf),
    #[error(
        "no key at {0}, and a key generated here would not be encrypted; run \
         `irsync id add --passphrase-file PATH` first (`irsync id add daemon --passphrase-file PATH` for the daemon's key)"
    )]
    NoKeyWithPassphraseFile(PathBuf),
    #[error("refusing to encrypt a key with an empty passphrase")]
    EmptyPassphrase,
    #[error("wrong passphrase for {0}")]
    BadPassphrase(PathBuf),
    #[error("only Ed25519 keys can be used as irsync identities")]
    NotEd25519,
    #[error("refusing to overwrite existing file {0}")]
    AlreadyExists(PathBuf),
    #[error("invalid endpoint id: {0}")]
    BadEndpointId(String),
    #[error(
        "no place for the key: the system names no home or app data folder; name the client key with --identity or `identity` under [defaults], the daemon's with `identity` under [daemon]"
    )]
    NoKeyPlace,
}

/// Refuses the empty path: the default client key when the system gives no
/// folder to keep it in (see `config::paths::identity`), so that a key is
/// never read from or written to the current directory instead.
fn check_key_path(path: &Path) -> Result<(), IdentityError> {
    if path.as_os_str().is_empty() {
        return Err(IdentityError::NoKeyPlace);
    }
    Ok(())
}

fn secret_of(key: &PrivateKey) -> Result<SecretKey, IdentityError> {
    let kp = key.key_data().ed25519().ok_or(IdentityError::NotEd25519)?;
    Ok(SecretKey::from_bytes(&kp.private.to_bytes()))
}

/// Whether the file's mode lets its group or everyone read or write it.
/// Whoever reads an unencrypted key file is that identity.
pub fn open_to_others(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| crate::platform::key_file_open_to_others(&m))
}

/// Load an OpenSSH Ed25519 private key as an iroh secret key.
pub fn load_secret_key(path: &Path, passphrase: Option<&str>) -> Result<SecretKey, IdentityError> {
    let mut key = PrivateKey::read_openssh_file(path)?;
    if !key.is_encrypted() && open_to_others(path) {
        tracing::warn!(
            "private key {} can be read by other users; run: chmod 600 {}",
            path.display(),
            path.display()
        );
    }
    if key.is_encrypted() {
        let pass = passphrase.ok_or(IdentityError::PassphraseRequired)?;
        key = key.decrypt(pass)?;
    }
    secret_of(&key)
}

/// The passphrase in a `--passphrase-file`: its first line, without the
/// line ending (LF or CR+LF), nothing else trimmed. An empty file or an
/// empty first line gives `""`. Unlocking and generating both read it here.
///
/// A file that other users can read or change, or that another user owns,
/// is refused (`TooOpen`) unless `allow_open`: whoever reads it can unlock
/// the key.
pub fn read_passphrase_file(path: &Path, allow_open: bool) -> Result<String, IdentityError> {
    let (text, problem) =
        crate::fs::private::read_with_problem(path).map_err(|source| IdentityError::File {
            path: path.to_path_buf(),
            source,
        })?;
    if let Some(problem) = problem.filter(|_| !allow_open) {
        return Err(IdentityError::TooOpen(crate::fs::private::refusal(
            path,
            &format!("(the passphrase file) {problem}"),
        )));
    }
    Ok(text.lines().next().unwrap_or("").to_string())
}

/// Where the passphrase for an encrypted identity may come from, in order:
/// a file, the environment, then an interactive prompt.
#[derive(Debug, Clone, Default)]
pub struct PassphraseSource {
    /// `--passphrase-file`: the first line of this file.
    pub file: Option<PathBuf>,
    /// `IRSYNC_PASSPHRASE`.
    pub env: Option<String>,
    /// Prompt (without echo) on the terminal; only when stdin is a tty.
    pub prompt: bool,
    /// `unsafe_config_allowed` from the config: use a key file or a
    /// passphrase file even when it is open to other users.
    pub allow_open: bool,
}

impl PassphraseSource {
    /// `--passphrase-file`, `IRSYNC_PASSPHRASE`, and a prompt if stdin is a terminal.
    /// `allow_open` is the config's `unsafe_config_allowed`.
    pub fn from_env(file: Option<PathBuf>, allow_open: bool) -> PassphraseSource {
        use std::io::IsTerminal;
        PassphraseSource {
            allow_open,
            file,
            env: std::env::var("IRSYNC_PASSPHRASE").ok(),
            prompt: std::io::stdin().is_terminal(),
        }
    }

    fn passphrase(&self, key: &Path) -> Result<String, IdentityError> {
        if let Some(f) = &self.file {
            return read_passphrase_file(f, self.allow_open);
        }
        if let Some(p) = &self.env {
            return Ok(p.clone());
        }
        if self.prompt {
            return Ok(rpassword::prompt_password(format!(
                "Enter passphrase for {}: ",
                key.display()
            ))?);
        }
        Err(IdentityError::NoPassphraseSource(key.to_path_buf()))
    }
}

/// Refuses (`TooOpen`) a key file that other users can read or change, or
/// that another user owns, unless `allow_open`. A file that cannot be
/// looked at passes: the read that follows reports it.
pub fn refuse_open_key(path: &Path, allow_open: bool) -> Result<(), IdentityError> {
    if allow_open {
        return Ok(());
    }
    match std::fs::metadata(path)
        .ok()
        .and_then(|m| crate::fs::private::open_file_problem(&m))
    {
        Some(problem) => Err(IdentityError::TooOpen(crate::fs::private::refusal(
            path,
            &format!("(a private key) {problem}"),
        ))),
        None => Ok(()),
    }
}

/// Loads an identity, asking `src` for a passphrase only if the key is
/// encrypted. A key file that other users can read or change, or that
/// another user owns, is refused (`TooOpen`) unless `src.allow_open`.
pub fn load_identity_interactive(
    path: &Path,
    src: &PassphraseSource,
) -> Result<SecretKey, IdentityError> {
    check_key_path(path)?;
    refuse_open_key(path, src.allow_open)?;
    match load_secret_key(path, None) {
        Err(IdentityError::PassphraseRequired) => {}
        r => return r,
    }
    let pass = src.passphrase(path)?;
    match load_secret_key(path, Some(&pass)) {
        Err(IdentityError::Ssh(ssh_key::Error::Crypto)) => {
            Err(IdentityError::BadPassphrase(path.to_path_buf()))
        }
        r => r,
    }
}

/// Create `path` holding `contents` with `mode`, only if nothing is there:
/// an existing file is never replaced (`AlreadyExists`). The content is
/// written to a temporary file in the same directory first, so `path`
/// never appears half-written.
pub fn write_new(path: &Path, contents: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut tmp =
        crate::platform::set_temp_file_mode(tempfile::Builder::new().prefix(".irsync-new"), mode)
            .tempfile_in(dir)?;
    tmp.write_all(contents)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

/// Generate a new Ed25519 key, writing `path` (mode 0600) and `path.pub`.
/// Refuses (`AlreadyExists`) when either file exists; the private key is
/// created atomically and never written over a key that appeared meanwhile.
pub fn generate_openssh(path: &Path, comment: &str) -> Result<SecretKey, IdentityError> {
    generate_openssh_with(path, comment, None)
}

/// Like [`generate_openssh`]; with `Some(passphrase)` the private key file is
/// encrypted with it. The `.pub` file and the returned secret are the same
/// either way.
pub fn generate_openssh_with(
    path: &Path,
    comment: &str,
    passphrase: Option<&str>,
) -> Result<SecretKey, IdentityError> {
    check_key_path(path)?;
    // An empty passphrase would look like protection and give none.
    if passphrase == Some("") {
        return Err(IdentityError::EmptyPassphrase);
    }
    let mut pub_path = path.as_os_str().to_owned();
    pub_path.push(".pub");
    let pub_path = PathBuf::from(pub_path);
    for p in [path, pub_path.as_path()] {
        if p.symlink_metadata().is_ok() {
            return Err(IdentityError::AlreadyExists(p.to_path_buf()));
        }
    }
    // The system's random source. It panics if the system has none to
    // give, as the `OsRng` of older versions did.
    let mut rng = UnwrapErr(SysRng);
    let mut key = PrivateKey::random(&mut rng, Algorithm::Ed25519)?;
    key.set_comment(comment);
    let text = match passphrase {
        Some(p) => key.encrypt(&mut rng, p)?.to_openssh(LineEnding::LF)?,
        None => key.to_openssh(LineEnding::LF)?,
    };
    match write_new(path, text.as_bytes(), 0o600) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(IdentityError::AlreadyExists(path.to_path_buf()))
        }
        Err(source) => {
            return Err(IdentityError::File {
                path: path.to_path_buf(),
                source,
            })
        }
    }
    let line = format!("{}\n", key.public_key().to_openssh()?);
    match write_new(&pub_path, line.as_bytes(), 0o644) {
        // Another process wrote it first: the private key is what counts.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(source) => {
            return Err(IdentityError::File {
                path: pub_path,
                source,
            })
        }
        Ok(()) => {}
    }
    secret_of(&key)
}

/// Puts a copy of the private key at `src` at `path` (mode 0600), with
/// its public key line (`comment` on it) beside it as `.pub`, replacing
/// what is there: `irsync id set`. The key is loaded first (asking `pass`
/// when it is encrypted), so a file that is not an Ed25519 key changes
/// nothing. The copy keeps the file's bytes, and with them its encryption.
pub fn install_key(
    src: &Path,
    path: &Path,
    comment: &str,
    pass: &PassphraseSource,
) -> Result<SecretKey, IdentityError> {
    check_key_path(path)?;
    let secret = load_identity_interactive(src, pass)?;
    let bytes = std::fs::read(src).map_err(|source| IdentityError::File {
        path: src.to_path_buf(),
        source,
    })?;
    let file_err = |p: &Path| {
        let p = p.to_path_buf();
        move |source| IdentityError::File { path: p, source }
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        crate::fs::private::create_dir_all(parent).map_err(file_err(parent))?;
    }
    let mut pub_path = path.as_os_str().to_owned();
    pub_path.push(".pub");
    let pub_path = PathBuf::from(pub_path);
    // Written beside the old key, then moved over it: `path` never holds
    // half a key, and a key that was open to others is not kept open.
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let replace = || -> std::io::Result<()> {
        use std::io::Write;
        let mut tmp = crate::platform::set_temp_file_mode(
            tempfile::Builder::new().prefix(".irsync-set"),
            0o600,
        )
        .tempfile_in(dir)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    };
    replace().map_err(file_err(path))?;
    let line = format!("{}\n", public_key_line(&secret, comment));
    std::fs::write(&pub_path, line).map_err(file_err(&pub_path))?;
    Ok(secret)
}

/// Loads the identity at `path`, generating it (with its parent directories)
/// when the file does not exist. The flag is `true` when it was generated
/// now. An existing key that cannot be read or unlocked is an error and is
/// never replaced; a key another process creates first is loaded.
pub fn load_or_generate(
    path: &Path,
    src: &PassphraseSource,
    comment: &str,
) -> Result<(SecretKey, bool), IdentityError> {
    check_key_path(path)?;
    if path.symlink_metadata().is_ok() {
        return Ok((load_identity_interactive(path, src)?, false));
    }
    refuse_to_generate_with_passphrase_file(path, src)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|source| IdentityError::File {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    match generate_openssh(path, comment) {
        Err(IdentityError::AlreadyExists(p)) if p == path => {
            Ok((load_identity_interactive(path, src)?, false))
        }
        r => Ok((r?, true)),
    }
}

/// With `--passphrase-file` given and nothing at `path`, the key would have
/// to be generated, unencrypted: refuse (`NoKeyWithPassphraseFile`).
/// [`load_or_generate`] checks this, and so do commands that must refuse
/// before they write anything else (the daemon's lock, a new export).
pub fn refuse_to_generate_with_passphrase_file(
    path: &Path,
    src: &PassphraseSource,
) -> Result<(), IdentityError> {
    check_key_path(path)?;
    if src.file.is_some() && path.symlink_metadata().is_err() {
        return Err(IdentityError::NoKeyWithPassphraseFile(path.to_path_buf()));
    }
    Ok(())
}

/// Where a client identity came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    /// The key at the named (or default) path existed and was loaded.
    Loaded(PathBuf),
    /// No irsync key yet: the user's own ssh key was loaded (never written).
    Ssh(PathBuf),
    /// Nothing served: a key was generated at the path.
    Generated(PathBuf),
}

impl KeySource {
    pub fn path(&self) -> &Path {
        match self {
            KeySource::Loaded(p) | KeySource::Ssh(p) | KeySource::Generated(p) => p,
        }
    }
}

/// The file [`load_client_identity`] reads or creates: `ssh` when there is
/// nothing at `path` and the ssh key exists, else `path`.
pub fn client_key_path<'a>(path: &'a Path, ssh: Option<&'a Path>) -> &'a Path {
    if path.symlink_metadata().is_err() {
        if let Some(ssh) = ssh.filter(|s| s.symlink_metadata().is_ok()) {
            return ssh;
        }
    }
    path
}

/// Resolves the client identity the way ssh picks a key: the key at `path`
/// when it exists; else `ssh` (`~/.ssh/id_ed25519`) when it exists, loaded
/// as it is; else a new key generated at `path`. `ssh` is `None` when the
/// user named a path (`--identity`, or `identity` in the config): that path
/// is then the whole answer.
pub fn load_client_identity(
    path: &Path,
    ssh: Option<&Path>,
    src: &PassphraseSource,
    comment: &str,
) -> Result<(SecretKey, KeySource), IdentityError> {
    let key = client_key_path(path, ssh);
    if key != path {
        let secret = load_identity_interactive(key, src)?;
        return Ok((secret, KeySource::Ssh(key.to_path_buf())));
    }
    let (secret, generated) = load_or_generate(path, src, comment)?;
    let source = if generated {
        KeySource::Generated(path.to_path_buf())
    } else {
        KeySource::Loaded(path.to_path_buf())
    };
    Ok((secret, source))
}

/// The iroh endpoint id for an SSH public key, if it is Ed25519.
pub fn endpoint_id_of_public_key(pk: &ssh_key::PublicKey) -> Option<EndpointId> {
    let ed = pk.key_data().ed25519()?;
    EndpointId::from_bytes(&ed.0).ok()
}

/// The OpenSSH public key line (`ssh-ed25519 AAAA... comment`) for `secret`,
/// derived from the key itself rather than any `.pub` file.
pub fn public_key_line(secret: &SecretKey, comment: &str) -> String {
    let data = ssh_key::public::KeyData::Ed25519(ssh_key::public::Ed25519PublicKey(
        *secret.public().as_bytes(),
    ));
    ssh_key::PublicKey::new(data, comment)
        .to_openssh()
        .expect("an Ed25519 public key encodes")
}

/// The public half of a key file, read without unlocking it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicIdentity {
    pub id: EndpointId,
    /// The OpenSSH public key line, as [`public_key_line`] makes it.
    pub line: String,
    /// Whether the private key is passphrase-protected.
    pub encrypted: bool,
}

/// Read the public half of the OpenSSH Ed25519 key at `path`. It never
/// decrypts, asks for a passphrase or warns about the file's mode.
pub fn read_public(path: &Path, comment: &str) -> Result<PublicIdentity, IdentityError> {
    let key = PrivateKey::read_openssh_file(path)?;
    let id = endpoint_id_of_public_key(key.public_key()).ok_or(IdentityError::NotEd25519)?;
    let data = ssh_key::public::KeyData::Ed25519(ssh_key::public::Ed25519PublicKey(*id.as_bytes()));
    let line = ssh_key::PublicKey::new(data, comment).to_openssh()?;
    Ok(PublicIdentity {
        id,
        line,
        encrypted: key.is_encrypted(),
    })
}

/// Parse an endpoint id in any format iroh prints (hex) or z-base-32.
pub fn parse_endpoint_id(s: &str) -> Result<EndpointId, IdentityError> {
    let s = s.trim();
    EndpointId::from_str(s)
        .or_else(|_| EndpointId::from_z32(s))
        .map_err(|_| IdentityError::BadEndpointId(s.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The empty path (no folder for the default client key) is refused by
    /// every call that would read or write a key, before it touches a file.
    #[test]
    fn no_place_for_the_key_is_refused() {
        let empty = Path::new("");
        let src = PassphraseSource::default();
        assert!(matches!(
            load_or_generate(empty, &src, "x"),
            Err(IdentityError::NoKeyPlace)
        ));
        assert!(matches!(
            load_client_identity(empty, None, &src, "x"),
            Err(IdentityError::NoKeyPlace)
        ));
        assert!(matches!(
            generate_openssh(empty, "x"),
            Err(IdentityError::NoKeyPlace)
        ));
        assert!(matches!(
            load_identity_interactive(empty, &src),
            Err(IdentityError::NoKeyPlace)
        ));
        let with_file = PassphraseSource {
            file: Some(PathBuf::from("pw")),
            ..PassphraseSource::default()
        };
        assert!(matches!(
            refuse_to_generate_with_passphrase_file(empty, &with_file),
            Err(IdentityError::NoKeyPlace)
        ));
        let message = IdentityError::NoKeyPlace.to_string();
        assert!(message.contains("--identity"), "{message}");
        // The daemon's key has no default without a config folder either.
        assert!(message.contains("[daemon]"), "{message}");
    }

    #[test]
    fn read_public_matches_public_key_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k");
        let secret = generate_openssh(&path, "irsync").unwrap();
        let p = read_public(&path, "irsync").unwrap();
        assert_eq!(p.line, public_key_line(&secret, "irsync"));
        assert_eq!(p.id, secret.public());
        assert!(!p.encrypted);
    }

    #[test]
    fn read_public_of_encrypted_key_needs_no_passphrase() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k");
        let secret = generate_openssh_with(&path, "irsync", Some("pw")).unwrap();
        let p = read_public(&path, "irsync").unwrap();
        assert!(p.encrypted);
        assert_eq!(p.id, secret.public());
    }
}
