//! Windows: no signals, permission bits, owners, xattrs or special files.
//! A stop is a kill until the harness sends Ctrl-Break (#551).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::{FileExt, FileTypeExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, ExitStatus};

use anyhow::{bail, Context, Result};
use windows_sys::Win32::Foundation::{
    ERROR_DIRECTORY, ERROR_FILENAME_EXCED_RANGE, ERROR_PATH_NOT_FOUND,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_ATTRIBUTES,
};

/// Gives `cmd` its own profile folders, so irsync reads no config and
/// writes no state of whoever runs the harness: Windows programs find them
/// through `APPDATA` and `LOCALAPPDATA`, not `HOME` (which is set too, for
/// the programs that read it). `state` is the local one when given.
pub fn private_profile<'a>(
    cmd: &'a mut Command,
    home: &Path,
    state: Option<&Path>,
) -> &'a mut Command {
    let local = state.map_or_else(|| home.join("AppData").join("Local"), Path::to_path_buf);
    cmd.env("HOME", home)
        .env("APPDATA", home.join("AppData").join("Roaming"))
        .env("LOCALAPPDATA", local)
}

/// The size the system gives a symlink: always 0 here, as filegen and
/// fileset record it.
pub fn symlink_size(_target: &[u8]) -> u64 {
    0
}

/// `path` in the extended form (`\\?\C:\...`, `\\?\UNC\...`), where
/// Windows takes each name as it is: without it, a name that ends in a dot
/// or a space (which filegen makes on purpose) loses them, and names
/// another entry or none. A relative path is made absolute first; a path
/// already in that form, or one that cannot be made absolute, is kept.
pub fn exact(path: &Path) -> std::path::PathBuf {
    use std::path::{Component, Prefix};
    let Ok(abs) = std::path::absolute(path) else {
        return path.to_path_buf();
    };
    let mut out = std::ffi::OsString::new();
    let mut rest = abs.components();
    match rest.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(_) => {
                out.push(r"\\?\");
                out.push(p.as_os_str());
            }
            Prefix::UNC(server, share) => {
                out.push(r"\\?\UNC\");
                out.push(server);
                out.push(r"\");
                out.push(share);
            }
            _ => return abs,
        },
        _ => return abs,
    }
    let mut p = std::path::PathBuf::from(out);
    p.push(r"\");
    for c in rest {
        if let Component::Normal(n) = c {
            p.push(n);
        }
    }
    p
}

/// `path` made absolute, without the extended form (`\\?\`) that
/// `fs::canonicalize` gives: a batch file there will not start, and the
/// paths in `run.toml` read as the user typed them.
pub fn canonical(path: &Path) -> io::Result<std::path::PathBuf> {
    fs::metadata(path)?;
    std::path::absolute(path)
}

/// No console event is sent yet (#551): the caller kills the child.
pub fn interrupt(_pid: u32) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// No console event is sent yet (#551): the caller kills the child.
pub fn terminate(_pid: u32) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// There are no signals on Windows.
pub fn killed_by_terminate(_status: &ExitStatus) -> bool {
    false
}

/// Files get the access of their folder; irsync checks no mode here.
pub fn owner_only(o: &mut OpenOptions) -> &mut OpenOptions {
    o
}

/// Whether `m` is a file the system could run. Windows goes by the name,
/// which the caller gives with its `.exe`.
pub fn is_executable(m: &fs::Metadata) -> bool {
    m.is_file()
}

/// Whether `e` says a path's parent is not a directory: Windows says the
/// path was not found, or that a name is not a directory.
pub fn is_not_a_dir(e: &io::Error) -> bool {
    e.raw_os_error()
        .is_some_and(|c| c == ERROR_PATH_NOT_FOUND as i32 || c == ERROR_DIRECTORY as i32)
}

/// Whether `e` says a name or path is too long.
pub fn is_name_too_long(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_FILENAME_EXCED_RANGE as i32)
}

/// Reads exactly `buf.len()` bytes of `f` at `offset`. `seek_read` moves
/// the cursor, which no caller uses.
pub fn read_exact_at(f: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match f.seek_read(buf, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// There are no uids or gids: the harness never runs as root here.
pub fn owner(_path: &Path) -> io::Result<(u32, u32)> {
    Ok((0, 0))
}

/// There are no permission bits; 0, as filegen and fileset record.
pub fn mode(_m: &fs::Metadata) -> u32 {
    0
}

/// There are no permission bits to set.
pub fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

/// A new directory is writable already.
pub fn make_dir_writable(_path: &Path) -> Result<()> {
    Ok(())
}

/// Sets `to`'s access and modification times to `m`'s (in steps of
/// 100 ns), on the entry itself, a symlink or a directory too.
pub fn copy_times(to: &Path, m: &fs::Metadata) -> Result<()> {
    let times = fs::FileTimes::new()
        .set_accessed(
            m.accessed()
                .with_context(|| format!("atime of {}", to.display()))?,
        )
        .set_modified(
            m.modified()
                .with_context(|| format!("mtime of {}", to.display()))?,
        );
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(to)
        .and_then(|f| f.set_times(times))
        .with_context(|| format!("setting times of {}", to.display()))
}

/// There are no owners to copy.
pub fn copy_owner(_to: &Path, _m: &fs::Metadata) -> Result<()> {
    Ok(())
}

/// There are no extended attributes to copy (irsync carries none).
pub fn copy_xattrs(_from: &Path, _to: &Path) -> Result<()> {
    Ok(())
}

/// Makes `to` a symlink with `from`'s target and kind (file or directory
/// link). Needs the right to make symlinks.
pub fn copy_symlink(from: &Path, to: &Path, m: &fs::Metadata) -> Result<()> {
    let target = fs::read_link(from).with_context(|| format!("readlink {}", from.display()))?;
    if m.file_type().is_symlink_dir() {
        std::os::windows::fs::symlink_dir(&target, to)
    } else {
        std::os::windows::fs::symlink_file(&target, to)
    }
    .with_context(|| format!("symlink {}", to.display()))
}

/// A junction or another reparse point that is not a symlink: irsync skips
/// these, and the harness does not copy them.
pub fn copy_special(from: &Path, _to: &Path, _m: &fs::Metadata) -> Result<()> {
    bail!(
        "cannot copy {}: a reparse point that is not a symlink",
        from.display()
    )
}
