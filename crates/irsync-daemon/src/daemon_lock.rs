//! A lock file in the state dir that a running daemon holds, so a second
//! daemon refuses to start and `irsync ssh-setup` can tell which copy of
//! irsync (by exe path and version) is running.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use irsync_engine::build_info::LONG_VERSION;

const LOCK_NAME: &str = "daemon.lock";

/// Who holds the lock, as the holder wrote it. `pid` 0 means the record
/// could not be read: held, owner unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockInfo {
    pub pid: u32,
    pub exe: PathBuf,
    pub version: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error(
        "another irsync daemon (pid {}, {}) is already running for {}",
        .info.pid,
        .info.exe.display(),
        .state_dir.display()
    )]
    Held { info: LockInfo, state_dir: PathBuf },
    #[error("daemon lock {}: {source}", .path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(transparent)]
    NoPlace(#[from] irsync_engine::config::paths::NoPlace),
}

/// The held lock; released when dropped (or when the process exits).
#[derive(Debug)]
pub struct DaemonLock {
    _file: File,
}

fn parse(text: &str) -> LockInfo {
    let mut info = LockInfo {
        pid: 0,
        exe: PathBuf::new(),
        version: String::new(),
    };
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("pid=") {
            info.pid = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("exe=") {
            info.exe = PathBuf::from(v);
        } else if let Some(v) = line.strip_prefix("version=") {
            info.version = v.to_string();
        }
    }
    info
}

fn read_info(file: &mut File) -> LockInfo {
    let mut text = String::new();
    let _ = file.rewind();
    let _ = file.read_to_string(&mut text);
    parse(&text)
}

/// Takes the daemon lock in `state_dir` and records this process in it.
pub(crate) fn acquire(state_dir: &Path) -> Result<DaemonLock, LockError> {
    let state_dir = irsync_engine::config::paths::require_state_dir(state_dir)?;
    let path = state_dir.join(LOCK_NAME);
    let io = |source| LockError::Io {
        path: path.clone(),
        source,
    };
    irsync_engine::fs::private::create_dir_all(state_dir).map_err(io)?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(io)?;
    // A concurrent `probe` holds the lock for a moment, so a busy lock is
    // retried for about a second before it counts as another daemon.
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match irsync_engine::platform::try_lock_file(&file) {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(LockError::Held {
                    info: read_info(&mut file),
                    state_dir: state_dir.to_path_buf(),
                });
            }
            Err(TryLockError::Error(e)) => return Err(io(e)),
        }
    }
    let exe = std::env::current_exe().map_err(io)?;
    let record = format!(
        "pid={}\nexe={}\nversion={}\n",
        std::process::id(),
        exe.display(),
        *LONG_VERSION
    );
    file.set_len(0).map_err(io)?;
    file.rewind().map_err(io)?;
    file.write_all(record.as_bytes()).map_err(io)?;
    Ok(DaemonLock { _file: file })
}

/// What the lock in a state folder says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockState {
    NotHeld,
    Held(LockInfo),
    /// The lock could not be checked; the text says why.
    Unknown(String),
}

/// Like [`probe`], but tells a lock that is free from one that could not be
/// checked. It takes the lock for a moment to test it and writes nothing.
pub fn check(state_dir: &Path) -> LockState {
    // No state folder: no daemon can hold a lock there.
    let Ok(state_dir) = irsync_engine::config::paths::require_state_dir(state_dir) else {
        return LockState::NotHeld;
    };
    let mut file = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(state_dir.join(LOCK_NAME))
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LockState::NotHeld,
        Err(e) => return LockState::Unknown(e.to_string()),
    };
    match irsync_engine::platform::try_lock_file(&file) {
        Ok(()) => {
            let _ = irsync_engine::platform::unlock_file(&file);
            LockState::NotHeld
        }
        Err(TryLockError::WouldBlock) => LockState::Held(read_info(&mut file)),
        Err(TryLockError::Error(e)) => LockState::Unknown(e.to_string()),
    }
}

/// `Some` when a live daemon holds the lock in `state_dir`. If the holder's
/// record is empty or unparseable (it is being written), the result is
/// `LockInfo { pid: 0, .. }`: held, owner unknown.
pub fn probe(state_dir: &Path) -> Option<LockInfo> {
    match check(state_dir) {
        LockState::Held(info) => Some(info),
        _ => None,
    }
}

/// Empties the record a stopped daemon left in the lock file of
/// `state_dir`, and leaves a lock that is held alone. A new daemon takes
/// the lock a moment before it writes its own record, and until then
/// [`probe`] would report the old one as the holder. Call it before
/// starting a daemon whose pid is not known.
pub fn clear_stopped(state_dir: &Path) -> std::io::Result<()> {
    // No state folder, or no file: no record either.
    let Ok(state_dir) = irsync_engine::config::paths::require_state_dir(state_dir) else {
        return Ok(());
    };
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(state_dir.join(LOCK_NAME))
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    match irsync_engine::platform::try_lock_file(&file) {
        Ok(()) => {
            let cleared = file.set_len(0);
            let _ = irsync_engine::platform::unlock_file(&file);
            cleared
        }
        Err(TryLockError::WouldBlock) => Ok(()),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use irsync_engine::config::paths::NoPlace;

    /// No state folder: the empty state directory is refused.
    #[test]
    fn acquire_refuses_no_state_place() {
        assert!(matches!(
            acquire(Path::new("")).map(|_| ()),
            Err(LockError::NoPlace(NoPlace::State))
        ));
    }

    /// The record of a stopped daemon goes; that of a running one stays.
    #[test]
    fn clear_stopped_empties_only_a_free_lock() {
        let dir = tempfile::tempdir().unwrap();
        clear_stopped(dir.path()).unwrap();
        assert!(!dir.path().join(LOCK_NAME).exists());
        let lock = acquire(dir.path()).unwrap();
        clear_stopped(dir.path()).unwrap();
        assert_eq!(probe(dir.path()).unwrap().pid, std::process::id());
        drop(lock);
        let len = || std::fs::metadata(dir.path().join(LOCK_NAME)).unwrap().len();
        assert_ne!(len(), 0);
        clear_stopped(dir.path()).unwrap();
        assert_eq!(len(), 0);
        assert_eq!(check(dir.path()), LockState::NotHeld);
    }

    #[test]
    fn check_tells_held_from_unknown() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(check(dir.path()), LockState::NotHeld);
        let lock = acquire(dir.path()).unwrap();
        match check(dir.path()) {
            LockState::Held(info) => assert_eq!(info.pid, std::process::id()),
            other => panic!("{other:?}"),
        }
        drop(lock);
        let f = dir.path().join(LOCK_NAME);
        irsync_engine::platform::set_mode_path_following(&f, 0o000).unwrap();
        if std::fs::File::open(&f).is_ok() {
            // Running as root, or on a system without modes: nothing stops us.
            return;
        }
        assert!(matches!(check(dir.path()), LockState::Unknown(_)));
    }
}
