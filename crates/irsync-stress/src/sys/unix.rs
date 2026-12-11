//! Unix: signals, modes, owners, xattrs, fifos and device nodes.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus};

use anyhow::{bail, Context, Result};
use nix::fcntl::AT_FDCWD;
use nix::sys::signal::{kill, Signal};
use nix::sys::stat::{mknod, utimensat, Mode, SFlag, UtimensatFlags};
use nix::sys::time::TimeSpec;
use nix::unistd::{mkfifo, Pid};

/// Gives `cmd` its own home, so irsync reads no config of whoever runs the
/// harness, and with `state` its own state directory.
pub fn private_profile<'a>(
    cmd: &'a mut Command,
    home: &Path,
    state: Option<&Path>,
) -> &'a mut Command {
    cmd.env("HOME", home).env_remove("XDG_CONFIG_HOME");
    if let Some(s) = state {
        cmd.env("XDG_STATE_HOME", s);
    }
    cmd
}

/// The size the system gives a symlink holding `target`: its length.
pub fn symlink_size(target: &[u8]) -> u64 {
    target.len() as u64
}

/// `path` as it is: every Unix path names entries exactly.
pub fn exact(path: &Path) -> std::path::PathBuf {
    path.to_path_buf()
}

/// `path` made absolute, with every symlink resolved.
pub fn canonical(path: &Path) -> io::Result<std::path::PathBuf> {
    fs::canonicalize(path)
}

/// Asks the child `pid` to stop as Ctrl-C would: SIGINT.
pub fn interrupt(pid: u32) -> io::Result<()> {
    kill(Pid::from_raw(pid as i32), Signal::SIGINT).map_err(io::Error::from)
}

/// Whether the process `pid` is still running (or a zombie not yet
/// reaped): signal 0 finds it.
pub fn running(pid: u32) -> bool {
    !matches!(
        kill(Pid::from_raw(pid as i32), None),
        Err(nix::errno::Errno::ESRCH)
    )
}

/// Asks the background filegen `pid` to finish its step and stop: SIGTERM.
pub fn terminate(pid: u32) -> io::Result<()> {
    kill(Pid::from_raw(pid as i32), Signal::SIGTERM).map_err(io::Error::from)
}

/// Whether `status` is the death of a child by SIGTERM.
pub fn killed_by_terminate(status: &ExitStatus) -> bool {
    status.signal() == Some(libc::SIGTERM)
}

/// The exit code of a filegen stopped by `terminate`: 128 plus SIGTERM's
/// number.
pub const FILEGEN_STOPPED: i32 = 143;

/// Opens new files for their owner only.
pub fn owner_only(o: &mut OpenOptions) -> &mut OpenOptions {
    o.mode(0o600)
}

/// Whether `m` is a file this user could run: a regular file with an
/// execute bit.
pub fn is_executable(m: &fs::Metadata) -> bool {
    m.is_file() && m.permissions().mode() & 0o111 != 0
}

/// Whether `e` says a path's parent is not a directory.
pub fn is_not_a_dir(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENOTDIR)
}

/// Whether `e` says a name or path is too long.
pub fn is_name_too_long(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENAMETOOLONG)
}

/// Reads exactly `buf.len()` bytes of `f` at `offset`, leaving its cursor.
pub fn read_exact_at(f: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    f.read_exact_at(buf, offset)
}

/// The owner and group of `path`, not following a symlink.
pub fn owner(path: &Path) -> io::Result<(u32, u32)> {
    fs::symlink_metadata(path).map(|m| (m.uid(), m.gid()))
}

/// The permission bits of `m`.
pub fn mode(m: &fs::Metadata) -> u32 {
    m.mode() & 0o7777
}

/// Sets the permission bits of `path` to `mode`.
pub fn set_mode(path: &Path, mode: u32) -> Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .with_context(|| format!("chmod {}", path.display()))
}

/// Gives the directory `path` owner rwx for now, so the copy can fill it.
pub fn make_dir_writable(path: &Path) -> Result<()> {
    set_mode(path, 0o700)
}

/// Sets `to`'s access and modification times to `m`'s, to the
/// nanosecond, not following a symlink.
pub fn copy_times(to: &Path, m: &fs::Metadata) -> Result<()> {
    utimensat(
        AT_FDCWD,
        to,
        &TimeSpec::new(m.atime(), m.atime_nsec()),
        &TimeSpec::new(m.mtime(), m.mtime_nsec()),
        UtimensatFlags::NoFollowSymlink,
    )
    .with_context(|| format!("setting times of {}", to.display()))
}

/// As root, gives `to` `m`'s owner; before any chmod, since a chown
/// clears set-id bits. Others cannot, and keep their own.
pub fn copy_owner(to: &Path, m: &fs::Metadata) -> Result<()> {
    if !nix::unistd::geteuid().is_root() {
        return Ok(());
    }
    std::os::unix::fs::lchown(to, Some(m.uid()), Some(m.gid()))
        .with_context(|| format!("chown {}", to.display()))
}

/// Copies the `user.*` extended attributes of `from` to `to`.
pub fn copy_xattrs(from: &Path, to: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let names = match xattr::list(from) {
        Ok(n) => n,
        // The filesystem has no xattrs, so there is nothing to carry.
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("listing xattrs of {}", from.display())),
    };
    for name in names {
        if !name.as_bytes().starts_with(b"user.") {
            continue;
        }
        if let Some(v) = xattr::get(from, &name)
            .with_context(|| format!("reading xattr of {}", from.display()))?
        {
            xattr::set(to, &name, &v)
                .with_context(|| format!("setting xattr on {}", to.display()))?;
        }
    }
    Ok(())
}

/// Makes `to` a symlink with `from`'s target, and gives it `from`'s owner.
pub fn copy_symlink(from: &Path, to: &Path, m: &fs::Metadata) -> Result<()> {
    let target = fs::read_link(from).with_context(|| format!("readlink {}", from.display()))?;
    std::os::unix::fs::symlink(&target, to).with_context(|| format!("symlink {}", to.display()))?;
    copy_owner(to, m)
}

/// Copies an entry that is neither a file, a directory nor a symlink: a
/// fifo, or as root a device node, with its owner and mode. Anything else
/// (a socket, a device node when not root) is an error.
pub fn copy_special(from: &Path, to: &Path, m: &fs::Metadata) -> Result<()> {
    let ft = m.file_type();
    if ft.is_fifo() {
        mkfifo(to, Mode::from_bits_truncate(0o600))
            .with_context(|| format!("mkfifo {}", to.display()))?;
        copy_owner(to, m)?;
        return set_mode(to, mode(m));
    }
    if (ft.is_block_device() || ft.is_char_device()) && nix::unistd::geteuid().is_root() {
        let sflag = if ft.is_block_device() {
            SFlag::S_IFBLK
        } else {
            SFlag::S_IFCHR
        };
        mknod(
            to,
            sflag,
            Mode::from_bits_truncate(mode(m) as _),
            m.rdev() as _,
        )
        .with_context(|| format!("mknod {}", to.display()))?;
        return copy_owner(to, m);
    }
    bail!(
        "cannot copy {}: a device node or socket (device nodes need root)",
        from.display()
    )
}
