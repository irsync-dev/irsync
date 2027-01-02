//! The Unix implementation: `nix`, `libc` and `std::os::unix`.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use nix::fcntl::{openat, readlinkat, renameat, AtFlags, OFlag, AT_FDCWD};
#[cfg(target_os = "linux")]
use nix::fcntl::{openat2, OpenHow, ResolveFlag};
use nix::libc;
use nix::sys::stat::{fchmodat, fstatat, mkdirat, utimensat, FchmodatFlags, FileStat, Mode};
use nix::sys::stat::{SFlag, UtimensatFlags};
use nix::sys::time::TimeSpec;
use nix::unistd::{fchownat, linkat, symlinkat, unlinkat, Gid, Uid, UnlinkatFlags};

use super::{Cause, Create, Kind, LinkKind, Open, Stat};

pub mod clone;

// ---------------------------------------------------------------------------
// Errors: what an error number means.

/// What `e` means, from its raw error number. An error without one is
/// [`Cause::NotSupported`] if its kind says unsupported (a link on a
/// volume that holds none), else [`Cause::Other`]: as on Windows.
pub fn cause(e: &io::Error) -> Cause {
    let Some(n) = e.raw_os_error() else {
        return if e.kind() == io::ErrorKind::Unsupported {
            Cause::NotSupported
        } else {
            Cause::Other
        };
    };
    // Comparisons, not a `match`: some of these numbers are equal on some
    // systems (`ENOTSUP` and `EOPNOTSUPP` on Linux and FreeBSD), which a
    // `match` would report as an unreachable pattern.
    let is = |codes: &[i32]| codes.contains(&n);
    // An `O_NOFOLLOW` open of a symlink fails with `ELOOP`, except on
    // FreeBSD, which says `EMLINK`.
    if n == libc::ELOOP || (cfg!(target_os = "freebsd") && n == libc::EMLINK) {
        Cause::LinkRefused
    } else if n == libc::ENOENT {
        Cause::NotThere
    } else if n == libc::EEXIST {
        Cause::AlreadyThere
    } else if n == libc::ENOTDIR {
        Cause::NotADirectory
    } else if n == libc::EISDIR {
        Cause::IsADirectory
    } else if n == libc::ENOTEMPTY {
        Cause::NotEmpty
    } else if n == libc::EXDEV {
        Cause::CrossDevice
    } else if is(&[libc::EMFILE, libc::ENFILE]) {
        Cause::OutOfHandles
    } else if is(&[libc::EOPNOTSUPP, libc::ENOTSUP, libc::ENOSYS]) {
        Cause::NotSupported
    } else {
        Cause::Other
    }
}

/// Whether `e` is a momentary shortage worth waiting out that no [`Cause`]
/// names: no resources for a non-blocking call (`EAGAIN`), no memory, no
/// buffer space.
pub fn is_transient_extra(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EAGAIN | libc::ENOMEM | libc::ENOBUFS)
    )
}

fn errno_of(e: nix::Error) -> io::Error {
    io::Error::from_raw_os_error(e as i32)
}

/// What a volume without links (FAT32, exFAT) answers for one:
/// [`Cause::NotSupported`], in the words Windows uses. `what` is
/// `symlinks` or `hard links`.
fn no_links(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("this volume cannot hold {what} (exFAT and FAT32 have none)"),
    )
}

/// The error for a link that `dir` refused with `e`: [`no_links`] when
/// `e` is what the FAT drivers say for one (`EPERM` on Linux, "not
/// supported" elsewhere) and `dir` lies on such a volume, else `e` itself.
fn link_error(dir: &OwnedFd, what: &str, e: nix::Error) -> io::Error {
    let refused = [nix::Error::EPERM, nix::Error::ENOTSUP, nix::Error::ENOSYS];
    if refused.contains(&e) && fat_volume(dir).is_some() {
        no_links(what)
    } else {
        errno_of(e)
    }
}

/// The error a write gets on a full disk (`ENOSPC`), for a test that
/// makes one fail as if it had.
pub fn no_space_error() -> io::Error {
    io::Error::from_raw_os_error(libc::ENOSPC)
}

// ---------------------------------------------------------------------------
// Names: stored bytes and the names the system takes.

/// The stored bytes of a name.
pub fn os_to_bytes(name: &OsStr) -> Vec<u8> {
    name.as_bytes().to_vec()
}

/// The name that stored bytes stand for. Never fails on Unix: any bytes
/// are a name.
pub fn bytes_to_os(bytes: &[u8]) -> io::Result<OsString> {
    Ok(OsString::from_vec(bytes.to_vec()))
}

/// A path the local user typed or wrote in the config, as this system
/// means it, to keep and open from then on: on Unix the path as it is
/// (every name means what it says; nothing changes at any caller). See the
/// Windows version for what it does there.
pub fn local_path(path: &Path) -> std::path::PathBuf {
    path.to_path_buf()
}

/// `path` as the system opens it: on Unix the path itself (Unix opens
/// every name as it is written). See the Windows version for what it does
/// there.
pub fn native_path(path: &Path) -> io::Result<std::borrow::Cow<'_, Path>> {
    Ok(std::borrow::Cow::Borrowed(path))
}

/// `path` as it is: Unix has no 8.3 short names. See the Windows version.
pub fn long_path_name(path: &Path) -> io::Result<std::path::PathBuf> {
    Ok(path.to_path_buf())
}

/// Whether `e`, from receiving a datagram, says it was larger than the
/// buffer: never on Unix, which cuts such a datagram short instead.
pub fn is_datagram_too_large(_e: &io::Error) -> bool {
    false
}

/// Whether a tree may lie at `root`, and on what kind of volume: on Unix
/// always. What it notes is what the volume cannot keep
/// ([`check_root_dir`]), read from `root`, or from the nearest directory
/// above it that exists when `root` does not yet. A root that cannot be
/// read is taken to keep everything: nothing is refused here. See the
/// Windows version, which refuses a network share and a file system it
/// does not know.
pub fn check_root(root: &Path) -> io::Result<crate::Volume> {
    let Ok(full) = std::path::absolute(root) else {
        return Ok(crate::Volume::default());
    };
    let mut at: &Path = &full;
    loop {
        match Dir::open_root(at) {
            Ok(d) => return check_root_dir(&d, root),
            Err(e) if cause(&e) == Cause::NotThere => match at.parent() {
                Some(p) => at = p,
                None => return Ok(crate::Volume::default()),
            },
            Err(_) => return Ok(crate::Volume::default()),
        }
    }
}

/// [`check_root`] for a root already open as `dir`: on Unix always Ok.
/// FAT and exFAT are known by the file system's type ([`fat_volume`]). On
/// any other volume one stat says whether it keeps whole seconds only
/// ([`crate::keeps_whole_seconds`]); a stat that fails says it does not.
pub fn check_root_dir(dir: &Dir, _shown: &Path) -> io::Result<crate::Volume> {
    if let Some(fat) = fat_volume(&dir.0) {
        return Ok(fat);
    }
    let whole = dir
        .stat_self()
        .is_ok_and(|st| crate::keeps_whole_seconds(&st));
    Ok(crate::Volume {
        times: if whole {
            crate::Times::Seconds
        } else {
            crate::Times::Fine
        },
        rewrites_forms: rewrites_forms(&dir.0),
        ..crate::Volume::default()
    })
}

/// See [`crate::Volume::rewrites_forms`]. On macOS only APFS is known to
/// keep each name as it was made; a network share may do either.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn rewrites_forms(fd: &OwnedFd) -> bool {
    nix::sys::statfs::fstatfs(fd).is_ok_and(|fs| fs.filesystem_type_name() != "apfs")
}

/// Other systems list a name as it was made.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn rewrites_forms(_: &OwnedFd) -> bool {
    false
}

/// What to note about the volume `fd` lies on when it is FAT or exFAT,
/// mounted by the kernel's own driver; `None` for any other, and when the
/// system does not say. The drivers round times down, where Windows rounds
/// them up, and Linux's exFAT driver uses the field for 10 ms steps that
/// Windows leaves alone (#892).
#[cfg(target_os = "linux")]
fn fat_volume(fd: &OwnedFd) -> Option<crate::Volume> {
    use nix::sys::statfs::{fstatfs, FsType, MSDOS_SUPER_MAGIC};
    /// `EXFAT_SUPER_MAGIC` in `linux/magic.h`, which libc does not name.
    const EXFAT_SUPER_MAGIC: FsType = FsType(0x2011_BAB0);
    let kind = fstatfs(fd).ok()?.filesystem_type();
    if kind == MSDOS_SUPER_MAGIC {
        Some(crate::Volume::fat(crate::Times::FatDown))
    } else if kind == EXFAT_SUPER_MAGIC {
        Some(crate::Volume::fat(crate::Times::FatHundredths))
    } else {
        None
    }
}

/// See the Linux version. macOS calls the file systems `msdos` and
/// `exfat`, FreeBSD `msdosfs`.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
fn fat_volume(fd: &OwnedFd) -> Option<crate::Volume> {
    let fs = nix::sys::statfs::fstatfs(fd).ok()?;
    let times = match fs.filesystem_type_name() {
        "msdos" | "msdosfs" => crate::Times::FatDown,
        "exfat" => crate::Times::FatHundredths,
        _ => return None,
    };
    Some(crate::Volume {
        side_files: cfg!(not(target_os = "freebsd")),
        rewrites_forms: rewrites_forms(fd),
        ..crate::Volume::fat(times)
    })
}

/// No other system's names for them are known.
#[cfg(not(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd"
)))]
fn fat_volume(_: &OwnedFd) -> Option<crate::Volume> {
    None
}

/// The names the system keeps for itself at the top of a volume: on Unix
/// none.
pub const BUILTIN_EXCLUDES: &[&str] = &[];

/// Whether `name` at the top of a volume is one the system keeps there for
/// itself, which a walk leaves out: on Unix no name is.
pub fn is_builtin_exclude(_name: &[u8]) -> bool {
    false
}

/// Whether `path`, which a listing gave as a directory, is one a walk
/// must not go down into because it is a link of a kind irsync does not
/// copy: on Unix no directory is, so never (nothing is looked up).
pub fn is_foreign_dir(_path: &Path) -> bool {
    false
}

/// Whether the directory `root` is the top of a volume, where
/// [`is_builtin_exclude`] applies: on Unix it never applies, so never
/// (nothing is looked up).
pub fn is_volume_top(_root: &Path) -> bool {
    false
}

/// `name` if it is one component: not empty, `.` or `..`, and without `/`
/// or NUL. Checked before any call, so no operation of [`Dir`] can reach
/// past the directory it holds.
fn one_name(name: &[u8]) -> io::Result<&[u8]> {
    if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') || name.contains(&0)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "not a single file name: {:?}",
                String::from_utf8_lossy(name)
            ),
        ));
    }
    Ok(name)
}

/// A name as the path the `*at` calls take.
fn as_path(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn name_cstring(name: &Path) -> io::Result<std::ffi::CString> {
    std::ffi::CString::new(name.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in a file name"))
}

// ---------------------------------------------------------------------------
// `Dir`: a directory held open, and files opened by path.

/// A directory held open. Every operation takes one name (stored bytes,
/// one component) and never follows a link.
#[derive(Debug)]
pub struct Dir(OwnedFd);

/// How a directory is opened: read-only, as a directory, not inherited.
fn dir_flags() -> OFlag {
    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC
}

/// The flags of an [`Open`]; always `O_NOFOLLOW | O_CLOEXEC`.
fn open_flags(how: Open) -> OFlag {
    let mut flags = match (how.read, how.write) {
        (_, false) => OFlag::O_RDONLY,
        (false, true) => OFlag::O_WRONLY,
        (true, true) => OFlag::O_RDWR,
    };
    match how.create {
        Create::No => {}
        Create::IfMissing => flags |= OFlag::O_CREAT,
        Create::New => flags |= OFlag::O_CREAT | OFlag::O_EXCL,
    }
    if how.truncate {
        flags |= OFlag::O_TRUNC;
    }
    if how.nonblock {
        flags |= OFlag::O_NONBLOCK;
    }
    flags | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC
}

impl Dir {
    /// Opens `path` by name. Links in `path` are followed: the caller trusts it.
    pub fn open_root(path: &Path) -> io::Result<Dir> {
        openat(AT_FDCWD, path, dir_flags(), Mode::empty())
            .map(Dir)
            .map_err(errno_of)
    }

    /// Opens `path` by name, like [`Dir::open_root`], but a link as its
    /// final name is refused ([`Cause::LinkRefused`]); anything else that
    /// is not a directory is [`Cause::NotADirectory`]. Links before it are
    /// followed: the caller trusts them.
    // `st_mode` is narrower on macOS.
    #[allow(clippy::unnecessary_cast)]
    pub fn open_root_nofollow(path: &Path) -> io::Result<Dir> {
        match openat(
            AT_FDCWD,
            path,
            dir_flags() | OFlag::O_NOFOLLOW,
            Mode::empty(),
        ) {
            Ok(fd) => Ok(Dir(fd)),
            // As in `open_dir`: Linux says not a directory for a link.
            Err(nix::Error::ENOTDIR) => {
                match fstatat(AT_FDCWD, path, AtFlags::AT_SYMLINK_NOFOLLOW) {
                    Ok(st) if kind_of_mode(st.st_mode as u32) == Kind::Symlink => {
                        Err(io::Error::from_raw_os_error(libc::ELOOP))
                    }
                    _ => Err(errno_of(nix::Error::ENOTDIR)),
                }
            }
            Err(e) => Err(errno_of(e)),
        }
    }

    /// Opens the directory `name`. A link there is [`Cause::LinkRefused`],
    /// anything else that is not a directory [`Cause::NotADirectory`].
    // `st_mode` is narrower on macOS.
    #[allow(clippy::unnecessary_cast)]
    pub fn open_dir(&self, name: &[u8]) -> io::Result<Dir> {
        let name = one_name(name)?;
        match openat(
            &self.0,
            name,
            dir_flags() | OFlag::O_NOFOLLOW,
            Mode::empty(),
        ) {
            Ok(fd) => Ok(Dir(fd)),
            // Linux checks `O_DIRECTORY` before `O_NOFOLLOW`, so a link
            // there fails as not a directory. Only then is the name looked
            // at, to say which it was.
            Err(nix::Error::ENOTDIR) => {
                match fstatat(&self.0, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
                    Ok(st) if kind_of_mode(st.st_mode as u32) == Kind::Symlink => {
                        Err(io::Error::from_raw_os_error(libc::ELOOP))
                    }
                    _ => Err(errno_of(nix::Error::ENOTDIR)),
                }
            }
            Err(e) => Err(errno_of(e)),
        }
    }

    /// Opens the directory `rel` (several components, no leading slash)
    /// below this one in a single `openat2`, which refuses any symlink on
    /// the way, the last component included, and anything that leads out
    /// of this directory. A symlink or a way out is [`Cause::LinkRefused`];
    /// a missing component is [`Cause::NotThere`], a file where a directory
    /// should be [`Cause::NotADirectory`], as with [`Dir::open_dir`].
    ///
    /// `None` when the system has no `openat2` (or a filter refuses it):
    /// the answer is remembered, and the caller walks component by
    /// component instead. Also `None`, for this path only, when `rel` is
    /// longer than one call takes (`PATH_MAX`): the walk has no limit on
    /// the whole path, and reports a single name that is too long itself.
    #[cfg(target_os = "linux")]
    pub fn open_beneath(&self, rel: &[u8]) -> Option<io::Result<Dir>> {
        use std::sync::atomic::{AtomicU8, Ordering};
        const UNKNOWN: u8 = 0;
        const YES: u8 = 1;
        const NO: u8 = 2;
        static AVAILABLE: AtomicU8 = AtomicU8::new(UNKNOWN);

        if AVAILABLE.load(Ordering::Relaxed) == NO {
            return None;
        }
        let how = OpenHow::new().flags(dir_flags()).resolve(
            ResolveFlag::RESOLVE_BENEATH
                | ResolveFlag::RESOLVE_NO_SYMLINKS
                | ResolveFlag::RESOLVE_NO_MAGICLINKS,
        );
        match openat2(&self.0, OsStr::from_bytes(rel), how) {
            Ok(fd) => {
                AVAILABLE.store(YES, Ordering::Relaxed);
                Some(Ok(Dir(fd)))
            }
            Err(nix::Error::ENOSYS | nix::Error::EPERM) => {
                if AVAILABLE.swap(NO, Ordering::Relaxed) != NO {
                    tracing::debug!(
                        "openat2 is not available: walking paths component by component"
                    );
                }
                None
            }
            Err(nix::Error::ENAMETOOLONG) => None,
            // A way out of the directory (`..`, an absolute link) is a refusal.
            Err(nix::Error::EXDEV) => Some(Err(io::Error::from_raw_os_error(libc::ELOOP))),
            Err(e) => Some(Err(errno_of(e))),
        }
    }

    /// Opens the directory `rel` (several components, no leading slash)
    /// below this one in a single `openat` with `O_NOFOLLOW_ANY`, which
    /// refuses a symlink anywhere on the way, the last component included.
    /// The only other ways out of this directory, a leading `/` and a
    /// `..` component, are refused before the call. Errors are those of
    /// the Linux version above.
    ///
    /// `None` on a macOS older than 11, which may not know the flag and
    /// follow a link: the caller walks component by component instead.
    /// Also `None` when `rel` is longer than one call takes (`PATH_MAX`),
    /// as on Linux.
    #[cfg(target_os = "macos")]
    pub fn open_beneath(&self, rel: &[u8]) -> Option<io::Result<Dir>> {
        if !knows_nofollow_any() {
            return None;
        }
        if rel.starts_with(b"/") || rel.split(|&b| b == b'/').any(|c| c == b"..") {
            return Some(Err(io::Error::from_raw_os_error(libc::ELOOP)));
        }
        let flags = dir_flags() | OFlag::from_bits_retain(libc::O_NOFOLLOW_ANY);
        match openat(&self.0, OsStr::from_bytes(rel), flags, Mode::empty()) {
            Ok(fd) => Some(Ok(Dir(fd))),
            Err(nix::Error::ENAMETOOLONG) => None,
            Err(e) => Some(Err(errno_of(e))),
        }
    }

    /// No single call does this here: always `None`, and the caller walks
    /// component by component (see [`super::opens_beneath_in_one_call`]).
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn open_beneath(&self, _rel: &[u8]) -> Option<io::Result<Dir>> {
        None
    }

    /// Makes the directory `name` with `mode` (less the umask).
    pub fn create_dir(&self, name: &[u8], mode: u32) -> io::Result<()> {
        let name = one_name(name)?;
        mkdirat(&self.0, name, Mode::from_bits_truncate(mode as _)).map_err(errno_of)
    }

    /// Opens the file `name` as `how` says. A link there is
    /// [`Cause::LinkRefused`]. A directory is [`Cause::IsADirectory`] when
    /// `how` writes or creates. A read-only open of a directory works on
    /// Unix, where Windows refuses it: the `File` is the directory, and the
    /// first read from it is what fails, with [`Cause::IsADirectory`]. A
    /// caller that must have a regular file checks with [`fstat`].
    pub fn open_file(&self, name: &[u8], how: Open) -> io::Result<File> {
        let name = one_name(name)?;
        openat(
            &self.0,
            name,
            open_flags(how),
            Mode::from_bits_truncate(how.mode as _),
        )
        .map(File::from)
        .map_err(errno_of)
    }

    /// What is at `name`; a link is described, not followed.
    pub fn stat(&self, name: &[u8]) -> io::Result<Stat> {
        let name = one_name(name)?;
        fstatat(&self.0, name, AtFlags::AT_SYMLINK_NOFOLLOW)
            .map(|st| stat_of(&st))
            .map_err(errno_of)
    }

    /// The directory itself.
    pub fn stat_self(&self) -> io::Result<Stat> {
        nix::sys::stat::fstat(&self.0)
            .map(|st| stat_of(&st))
            .map_err(errno_of)
    }

    /// Whether a name made in this directory is looked up ignoring case,
    /// as far as this system can tell; `None` when it cannot. macOS says
    /// so per volume (`_PC_CASE_SENSITIVE`). On Linux it is a flag of the
    /// directory (`chattr +F`), read only on the file systems that have
    /// it (ext4, f2fs, tmpfs); btrfs always keeps case apart, FAT32 and
    /// exFAT never do. Any other file system is `None`: CIFS and others can
    /// ignore case for the whole mount, which no flag shows.
    pub fn ignores_case(&self) -> Option<bool> {
        ignores_case(&self.0)
    }

    /// Which names this directory takes for one, as far as this system can
    /// tell (what it cannot tell counts as kept apart). macOS takes the
    /// Unicode forms of a name for one on every volume; so does Linux in a
    /// directory whose flag says it ignores case.
    pub fn folding(&self) -> crate::Folding {
        let case = self.ignores_case() == Some(true);
        crate::Folding {
            case,
            forms: cfg!(any(target_os = "macos", target_os = "ios"))
                || (case && fat_volume(&self.0).is_none()),
        }
    }

    /// The target of the link `name`, as stored.
    pub fn read_link(&self, name: &[u8]) -> io::Result<Vec<u8>> {
        let name = one_name(name)?;
        readlinkat(&self.0, name)
            .map(OsString::into_vec)
            .map_err(errno_of)
    }

    /// The names in the directory, without `.` and `..`, in no order.
    pub fn list(&self) -> io::Result<Vec<Vec<u8>>> {
        let mut names = Vec::new();
        self.list_while(|n| {
            names.push(n.to_vec());
            true
        })?;
        Ok(names)
    }

    /// Calls `f` with each name in the directory (without `.` and `..`),
    /// in the order the directory gives them, and stops reading as soon as
    /// `f` returns false. A failed read ends the listing with its error.
    pub fn list_while(&self, mut f: impl FnMut(&[u8]) -> bool) -> io::Result<()> {
        // A second descriptor of the same open directory: reading moves
        // the position both share, and the iterator rewinds it when done.
        let mut dir = nix::dir::Dir::from_fd(self.0.try_clone()?).map_err(errno_of)?;
        for entry in dir.iter() {
            let entry = entry.map_err(errno_of)?;
            let n = entry.file_name().to_bytes();
            if n == b"." || n == b".." {
                continue;
            }
            if !f(n) {
                break;
            }
        }
        Ok(())
    }

    /// Removes `name`, which is not a directory (a link is removed, not
    /// followed). A directory is [`Cause::IsADirectory`].
    pub fn remove_file(&self, name: &[u8]) -> io::Result<()> {
        let name = one_name(name)?;
        unlinkat(&self.0, name, UnlinkatFlags::NoRemoveDir).map_err(|e| {
            // Linux says `EISDIR` for a directory; macOS and FreeBSD say
            // `EPERM`, as POSIX has it. Only then is the name looked at.
            if e == nix::Error::EPERM && self.is_dir(name) {
                errno_of(nix::Error::EISDIR)
            } else {
                errno_of(e)
            }
        })
    }

    /// Whether `name` is a directory right now (a link is not followed).
    // `st_mode` is narrower on macOS.
    #[allow(clippy::unnecessary_cast)]
    fn is_dir(&self, name: &[u8]) -> bool {
        fstatat(&self.0, name, AtFlags::AT_SYMLINK_NOFOLLOW)
            .is_ok_and(|st| kind_of_mode(st.st_mode as u32) == Kind::Dir)
    }

    /// Removes the empty directory `name`.
    pub fn remove_dir(&self, name: &[u8]) -> io::Result<()> {
        let name = one_name(name)?;
        unlinkat(&self.0, name, UnlinkatFlags::RemoveDir).map_err(errno_of)
    }

    /// Replaces what is at `to_name`, as `rename` does.
    pub fn rename(&self, name: &[u8], to: &Dir, to_name: &[u8]) -> io::Result<()> {
        let (name, to_name) = (one_name(name)?, one_name(to_name)?);
        renameat(&self.0, name, &to.0, to_name).map_err(errno_of)
    }

    /// Makes `name` a second name of the file `from_name` in `from`. A
    /// link at `from_name` is linked itself, never followed. A directory
    /// there is [`Cause::IsADirectory`]; on a volume without hard links
    /// (FAT32, exFAT) the error is [`Cause::NotSupported`].
    pub fn hard_link(&self, name: &[u8], from: &Dir, from_name: &[u8]) -> io::Result<()> {
        let (name, from_name) = (one_name(name)?, one_name(from_name)?);
        linkat(&from.0, from_name, &self.0, name, AtFlags::empty()).map_err(|e| {
            // Every Unix says `EPERM` for a directory, as it does for
            // much else. Only then is the name looked at.
            if e == nix::Error::EPERM && from.is_dir(from_name) {
                errno_of(nix::Error::EISDIR)
            } else {
                link_error(&self.0, "hard links", e)
            }
        })
    }

    /// Makes `name` a symlink to `target`. Unix links have no kind. On a
    /// volume without symlinks (FAT32, exFAT) the error is
    /// [`Cause::NotSupported`].
    pub fn symlink(&self, name: &[u8], target: &[u8], _kind: LinkKind) -> io::Result<()> {
        let name = one_name(name)?;
        symlinkat(target, &self.0, name).map_err(|e| link_error(&self.0, "symlinks", e))
    }

    /// The kind the symlink `name` was made as: always [`LinkKind::File`],
    /// as Unix links have no kind. Anything that is not a symlink is an
    /// error.
    pub fn link_kind(&self, name: &[u8]) -> io::Result<LinkKind> {
        match self.stat(name)?.kind {
            Kind::Symlink => Ok(LinkKind::File),
            _ => Err(io::Error::other("not a symlink")),
        }
    }

    /// Sets the modification time of `name`, a link's own, never its
    /// target's; the access time is set to the same.
    pub fn set_mtime(&self, name: &[u8], mtime: (i64, u32)) -> io::Result<()> {
        let name = one_name(name)?;
        set_mtime_at(self.0.as_fd(), as_path(name), mtime)
    }

    /// `chmod` of `name` that never changes the target of a symlink
    /// swapped in at `name`. Where the system cannot do that in one call
    /// (an older Linux without `/proc`), the name is checked first, then
    /// changed.
    pub fn set_mode(&self, name: &[u8], mode: u32) -> io::Result<()> {
        let name = one_name(name)?;
        set_mode_at(self.0.as_fd(), as_path(name), mode)
    }

    /// Sets the owner and the group of `name` (a link's own); `None`
    /// leaves one as it is.
    pub fn set_owner(&self, name: &[u8], uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
        let name = one_name(name)?;
        set_owner_at(self.0.as_fd(), as_path(name), uid, gid)
    }

    /// Makes the FIFO `name` with `mode` (less the umask).
    pub fn make_fifo(&self, name: &[u8], mode: u32) -> io::Result<()> {
        let name = one_name(name)?;
        make_fifo_at(self.0.as_fd(), as_path(name), mode)
    }

    /// Makes the device node (or socket, or FIFO) `name` of `kind`, with
    /// `mode` (less the umask) and device number `rdev`.
    pub fn make_device(&self, name: &[u8], kind: Kind, mode: u32, rdev: u64) -> io::Result<()> {
        if kind == Kind::Fifo {
            // mkfifo, not mknod: FreeBSD's mknod makes device nodes only.
            return self.make_fifo(name, mode);
        }
        let fmt = device_format(kind)?;
        let name = one_name(name)?;
        make_node_at(self.0.as_fd(), as_path(name), fmt, mode, rdev)
    }
}

/// Opens the file at `path` for reading. A link as the final name is
/// refused ([`Cause::LinkRefused`]); links before it are followed: the
/// caller trusts them. A FIFO there cannot block the open. A directory
/// opens on Unix, where Windows refuses it ([`Cause::IsADirectory`]), as
/// with a read-only [`Dir::open_file`]: the first read is what fails.
pub fn open_read_nofollow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
}

/// Makes `link` a symlink to `target`, both paths the caller trusts. Unix
/// links have no kind.
pub fn symlink_path(target: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

// ---------------------------------------------------------------------------
// Stat and positional I/O.

/// The kind of an `st_mode`.
fn kind_of_mode(mode: u32) -> Kind {
    let fmt = SFlag::from_bits_truncate(mode as _) & SFlag::S_IFMT;
    if fmt == SFlag::S_IFREG {
        Kind::File
    } else if fmt == SFlag::S_IFDIR {
        Kind::Dir
    } else if fmt == SFlag::S_IFLNK {
        Kind::Symlink
    } else if fmt == SFlag::S_IFIFO {
        Kind::Fifo
    } else if fmt == SFlag::S_IFCHR {
        Kind::CharDev
    } else if fmt == SFlag::S_IFBLK {
        Kind::BlockDev
    } else if fmt == SFlag::S_IFSOCK {
        Kind::Socket
    } else {
        Kind::Other
    }
}

// The `stat` field types differ by platform; some casts are no-ops here.
#[allow(clippy::unnecessary_cast)]
fn stat_of(st: &FileStat) -> Stat {
    let kind = kind_of_mode(st.st_mode as u32);
    Stat {
        kind,
        mode: st.st_mode as u32 & 0o7777,
        uid: st.st_uid,
        gid: st.st_gid,
        size: st.st_size as u64,
        nlink: st.st_nlink as u64,
        ino: st.st_ino as u64,
        dev: st.st_dev as u64,
        rdev: st.st_rdev as u64,
        mtime: (st.st_mtime as i64, st.st_mtime_nsec as u32),
        ctime: (st.st_ctime as i64, st.st_ctime_nsec as u32),
        // As `fs::meta` has always computed it.
        sparse: kind == Kind::File && (st.st_blocks as i64) * 512 < st.st_size as i64,
    }
}

/// What the open `file` is.
pub fn fstat(file: &File) -> io::Result<Stat> {
    nix::sys::stat::fstat(file)
        .map(|st| stat_of(&st))
        .map_err(errno_of)
}

/// What is at `path`; a final link is described, not followed. Links
/// before it are followed: the caller trusts them.
pub fn lstat(path: &Path) -> io::Result<Stat> {
    nix::sys::stat::lstat(path)
        .map(|st| stat_of(&st))
        .map_err(errno_of)
}

/// [`Stat`] of what `m` describes, field for field as [`stat_of`] reads
/// a `stat` (`MetadataExt` gives the same `stat` fields).
// `MetadataExt` gives every field as the widest type; the nanoseconds are
// below a second, so they fit.
fn stat_of_metadata(m: &std::fs::Metadata) -> Stat {
    use std::os::unix::fs::MetadataExt;
    let kind = kind_of_mode(m.mode());
    Stat {
        kind,
        mode: m.mode() & 0o7777,
        uid: m.uid(),
        gid: m.gid(),
        size: m.size(),
        nlink: m.nlink(),
        ino: m.ino(),
        dev: m.dev(),
        rdev: m.rdev(),
        mtime: (m.mtime(), m.mtime_nsec() as u32),
        ctime: (m.ctime(), m.ctime_nsec() as u32),
        // As `stat_of` computes it.
        sparse: kind == Kind::File && (m.blocks() as i64) * 512 < m.size() as i64,
    }
}

/// What the open `file` is, read as the standard library reads it
/// (`file.metadata()`: `statx` on Linux, `fstat` elsewhere).
pub fn file_metadata(file: &File) -> io::Result<Stat> {
    file.metadata().map(|m| stat_of_metadata(&m))
}

/// What is at `path`, a final link described, not followed, read as the
/// standard library reads it (`std::fs::symlink_metadata`: `statx` on
/// Linux, `lstat` elsewhere). Links before it are followed: the caller
/// trusts them.
pub fn symlink_metadata(path: &Path) -> io::Result<Stat> {
    std::fs::symlink_metadata(path).map(|m| stat_of_metadata(&m))
}

/// Takes the exclusive lock on the open `file`, without waiting:
/// [`File::try_lock`] (`flock(LOCK_EX | LOCK_NB)`), an advisory lock that
/// leaves the content readable and writable through other descriptors.
pub fn try_lock_file(file: &File) -> Result<(), std::fs::TryLockError> {
    file.try_lock()
}

/// Releases the lock [`try_lock_file`] took on `file`: [`File::unlock`].
pub fn unlock_file(file: &File) -> io::Result<()> {
    file.unlock()
}

/// Which file `m` describes: its device and inode numbers.
pub fn file_id(m: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino())
}

/// The modification time of the file `m` describes, `(seconds,
/// nanoseconds)`, as [`Stat::mtime`] gives it.
pub fn mtime_of(m: &std::fs::Metadata) -> (i64, u32) {
    use std::os::unix::fs::MetadataExt;
    // Below a second, so it fits, as in `stat_of`.
    (m.mtime(), m.mtime_nsec() as u32)
}

/// The owner and group (`(uid, gid)`) of the file `m` describes.
pub fn owner_of(m: &std::fs::Metadata) -> (u32, u32) {
    use std::os::unix::fs::MetadataExt;
    (m.uid(), m.gid())
}

/// The mode of the file `m` describes, as `st_mode` holds it (the kind
/// bits included).
pub fn mode_of(m: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode()
}

/// How many names (hard links) the file `m` describes has.
pub fn nlink_of(m: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.nlink()
}

/// Reads at `offset` without moving the file's position.
pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, offset)
}

/// Writes at `offset` without moving the file's position.
pub fn write_at(file: &File, buf: &[u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(file, buf, offset)
}

/// Fills `buf` from `offset` without moving the file's position; a file
/// that ends first is an `UnexpectedEof` error.
pub fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

/// Writes all of `buf` at `offset` without moving the file's position.
pub fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
}

// ---------------------------------------------------------------------------
// Metadata setters by name: a name in a directory held open, or a path
// (`AT_FDCWD`).

/// [`Dir::set_mtime`] of `name` in `dir`, or of a path (`AT_FDCWD`).
fn set_mtime_at(dir: BorrowedFd<'_>, name: &Path, mtime: (i64, u32)) -> io::Result<()> {
    let t = TimeSpec::new(mtime.0 as _, mtime.1 as _);
    utimensat(dir, name, &t, &t, UtimensatFlags::NoFollowSymlink).map_err(errno_of)
}

/// [`Dir::set_mode`] of `name` in `dir`, or of a path (`AT_FDCWD`).
// `st_mode` is narrower on macOS.
#[allow(clippy::unnecessary_cast)]
fn set_mode_at(dir: BorrowedFd<'_>, name: &Path, mode: u32) -> io::Result<()> {
    let mode = Mode::from_bits_truncate(mode as _);
    match fchmodat(dir, name, mode, FchmodatFlags::NoFollowSymlink) {
        Ok(()) => Ok(()),
        Err(nix::Error::EOPNOTSUPP | nix::Error::ENOSYS | nix::Error::EINVAL) => {
            let st = fstatat(dir, name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(errno_of)?;
            if kind_of_mode(st.st_mode as u32) == Kind::Symlink {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("refusing to follow symlink {}", name.display()),
                ));
            }
            fchmodat(dir, name, mode, FchmodatFlags::FollowSymlink).map_err(errno_of)
        }
        Err(e) => Err(errno_of(e)),
    }
}

/// [`Dir::set_owner`] of `name` in `dir`, or of a path (`AT_FDCWD`).
fn set_owner_at(
    dir: BorrowedFd<'_>,
    name: &Path,
    uid: Option<u32>,
    gid: Option<u32>,
) -> io::Result<()> {
    fchownat(
        dir,
        name,
        uid.map(Uid::from_raw),
        gid.map(Gid::from_raw),
        AtFlags::AT_SYMLINK_NOFOLLOW,
    )
    .map_err(errno_of)
}

/// The `st_mode` kind bits [`make_node_at`] gives `mknod` for `kind`: a
/// device or a socket, nothing else.
fn device_format(kind: Kind) -> io::Result<SFlag> {
    match kind {
        Kind::CharDev => Ok(SFlag::S_IFCHR),
        Kind::BlockDev => Ok(SFlag::S_IFBLK),
        Kind::Socket => Ok(SFlag::S_IFSOCK),
        _ => Err(not_special()),
    }
}

/// [`Dir::make_fifo`] of `name` in `dir`, or of a path (`AT_FDCWD`).
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn make_fifo_at(dir: BorrowedFd<'_>, name: &Path, mode: u32) -> io::Result<()> {
    nix::unistd::mkfifoat(dir, name, Mode::from_bits_truncate(mode as _)).map_err(errno_of)
}

/// [`Dir::make_fifo`] of `name` in `dir`, or of a path (`AT_FDCWD`). The
/// library irsync uses for system calls leaves `mkfifoat` out on macOS,
/// so it is called directly.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn make_fifo_at(dir: BorrowedFd<'_>, name: &Path, mode: u32) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let c = name_cstring(name)?;
    // SAFETY: `c` is a valid NUL-terminated string and `dir` an open
    // descriptor (or `AT_FDCWD`) for the length of the call.
    let r = unsafe { libc::mkfifoat(dir.as_raw_fd(), c.as_ptr(), (mode & 0o7777) as libc::mode_t) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// `mknod` of `name` in `dir` (or of a path, `AT_FDCWD`) as `fmt`, with
/// `mode` (less the umask) and device number `rdev`.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn make_node_at(
    dir: BorrowedFd<'_>,
    name: &Path,
    fmt: SFlag,
    mode: u32,
    rdev: u64,
) -> io::Result<()> {
    let perm = Mode::from_bits_truncate(mode as _);
    nix::sys::stat::mknodat(dir, name, fmt, perm, rdev as _).map_err(errno_of)
}

/// `mknod` of `name` in `dir` (or of a path, `AT_FDCWD`) as `fmt`, with
/// `mode` (less the umask) and device number `rdev`. The library irsync
/// uses for system calls leaves `mknodat` out on macOS, so it is called
/// directly.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn make_node_at(
    dir: BorrowedFd<'_>,
    name: &Path,
    fmt: SFlag,
    mode: u32,
    rdev: u64,
) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let c = name_cstring(name)?;
    let perm = (mode & 0o7777) as libc::mode_t;
    // SAFETY: `c` is a valid NUL-terminated string and `dir` an open
    // descriptor (or `AT_FDCWD`) for the length of the call.
    let r = unsafe { libc::mknodat(dir.as_raw_fd(), c.as_ptr(), fmt.bits() | perm, rdev as _) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn not_special() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a special file kind")
}

// ---------------------------------------------------------------------------
// Metadata setters by open file.

/// Sets the modification time of the open `file`; the access time is set
/// to the same.
pub fn set_mtime_file(file: &File, mtime: (i64, u32)) -> io::Result<()> {
    let t = TimeSpec::new(mtime.0 as _, mtime.1 as _);
    nix::sys::stat::futimens(file, &t, &t).map_err(errno_of)
}

/// Sets the permission bits of the open `file`.
pub fn set_mode_file(file: &File, mode: u32) -> io::Result<()> {
    nix::sys::stat::fchmod(file, Mode::from_bits_truncate(mode as _)).map_err(errno_of)
}

/// Sets the owner and the group of the open `file`; `None` leaves one as
/// it is.
pub fn set_owner_file(file: &File, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
    nix::unistd::fchown(file, uid.map(Uid::from_raw), gid.map(Gid::from_raw)).map_err(errno_of)
}

/// Sets the permission bits of the open `file` as the standard library
/// does (`fchmod`).
pub fn set_permissions_file(file: &File, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(std::fs::Permissions::from_mode(mode))
}

/// Adds owner read and write to the permissions of the open `file`, as
/// its metadata gives them.
pub fn make_owner_writable(file: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = file.metadata()?.permissions().mode();
    file.set_permissions(std::fs::Permissions::from_mode(mode | 0o600))
}

// ---------------------------------------------------------------------------
// Metadata setters by path.

/// [`Dir::set_mtime`] of a path the caller trusts; a final link's own
/// time is set.
pub fn set_mtime_path(path: &Path, mtime: (i64, u32)) -> io::Result<()> {
    set_mtime_at(AT_FDCWD, path, mtime)
}

/// [`Dir::set_mode`] of a path the caller trusts; a final link is never
/// followed.
pub fn set_mode_path(path: &Path, mode: u32) -> io::Result<()> {
    set_mode_at(AT_FDCWD, path, mode)
}

/// [`Dir::set_owner`] of a path the caller trusts; a final link's own
/// owner is set.
pub fn set_owner_path(path: &Path, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
    set_owner_at(AT_FDCWD, path, uid, gid)
}

/// [`Dir::make_device`] at a path the caller trusts.
pub fn make_device_path(path: &Path, kind: Kind, mode: u32, rdev: u64) -> io::Result<()> {
    if kind == Kind::Fifo {
        // mkfifo, not mknod: FreeBSD's mknod makes device nodes only.
        return make_fifo_at(AT_FDCWD, path, mode);
    }
    let fmt = device_format(kind)?;
    make_node_at(AT_FDCWD, path, fmt, mode, rdev)
}

/// Sets the permission bits of `path` as the standard library does
/// (`chmod`): a link at `path` is FOLLOWED, unlike [`set_mode_path`].
pub fn set_mode_path_following(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

// ---------------------------------------------------------------------------
// Process identity, user and group names.

/// The process's umask. It can only be read by setting it: for the moment
/// between the two calls, files other threads create are private, never
/// more open.
pub fn umask() -> u32 {
    let old = nix::sys::stat::umask(Mode::from_bits_truncate(0o077));
    nix::sys::stat::umask(old);
    old.bits() as u32
}

/// The size of this kernel's memory pages in bytes. It allocates nothing:
/// the allocator of the musl builds asks before its first allocation.
#[cfg(target_env = "musl")]
pub fn page_size() -> usize {
    match nix::unistd::sysconf(nix::unistd::SysconfVar::PAGE_SIZE) {
        Ok(Some(size)) => size as usize,
        // Never on Linux. The largest stands for "unknown": the allocator
        // then takes musl's, which works with any page size.
        _ => usize::MAX,
    }
}

/// The effective user id of this process.
pub fn euid() -> u32 {
    nix::unistd::geteuid().as_raw()
}

/// The effective group id of this process.
pub fn egid() -> u32 {
    nix::unistd::getegid().as_raw()
}

/// Whether this process runs as root.
pub fn is_root() -> bool {
    nix::unistd::geteuid().is_root()
}

/// The supplementary groups of this process, empty if they can't be read.
/// Calls libc directly because nix leaves `getgroups` out on Apple targets.
pub fn supplementary_groups() -> Vec<u32> {
    #[cfg(not(target_os = "macos"))]
    use libc::getgroups;
    use libc::{c_int, gid_t};
    // The plain macOS getgroups stops at 16 groups; this variant returns
    // all of them.
    #[cfg(target_os = "macos")]
    extern "C" {
        #[link_name = "getgroups$DARWIN_EXTSN"]
        fn getgroups(size: c_int, list: *mut gid_t) -> c_int;
    }
    // SAFETY: with a size of 0, getgroups writes nothing and only returns
    // the number of groups, so a null buffer is allowed.
    let n = unsafe { getgroups(0, std::ptr::null_mut()) };
    if n <= 0 {
        return Vec::new();
    }
    // gid_t is u32 on Linux and macOS alike.
    let mut buf: Vec<gid_t> = vec![0; n as usize];
    // SAFETY: `buf` holds `n` writable gid_t slots and getgroups writes at
    // most the size it is given. If the groups grew since the first call,
    // it fails with EINVAL and writes nothing; the result is then empty.
    let n = unsafe { getgroups(n as c_int, buf.as_mut_ptr()) };
    buf.truncate(n.max(0) as usize);
    buf
}

/// The groups this process is a member of: the supplementary ones, then
/// the effective one.
pub fn groups() -> Vec<u32> {
    let mut groups = supplementary_groups();
    groups.push(egid());
    groups
}

/// The name of the user `uid`, if it has one.
pub fn user_name(uid: u32) -> Option<String> {
    nix::unistd::User::from_uid(Uid::from_raw(uid))
        .ok()
        .flatten()
        .map(|u| u.name)
}

/// The name of the group `gid`, if it has one.
pub fn group_name(gid: u32) -> Option<String> {
    nix::unistd::Group::from_gid(Gid::from_raw(gid))
        .ok()
        .flatten()
        .map(|g| g.name)
}

/// The id of the user called `name`, if there is one.
pub fn user_id(name: &str) -> Option<u32> {
    nix::unistd::User::from_name(name)
        .ok()
        .flatten()
        .map(|u| u.uid.as_raw())
}

/// The id of the group called `name`, if there is one.
pub fn group_id(name: &str) -> Option<u32> {
    nix::unistd::Group::from_name(name)
        .ok()
        .flatten()
        .map(|g| g.gid.as_raw())
}

// ---------------------------------------------------------------------------
// Default locations.

/// The home directory: `HOME` from `env` when set and not empty, else the
/// password database (through `dirs::home_dir`, which reads `HOME` itself
/// first: given the process's own environment, as irsync always does, it
/// then finds it unset too). Exactly what `dirs::home_dir()` gives, but
/// only an absolute path: a relative `HOME` would put irsync's files under
/// the current directory, so it counts as no home.
pub fn home_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<std::path::PathBuf> {
    env("HOME")
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(dirs::home_dir)
        .filter(|h| h.is_absolute())
}

/// `$XDG_CONFIG_HOME/irsync/irsync.toml` when that is an absolute path,
/// else `~/.config/irsync/irsync.toml`; `$XDG_STATE_HOME/irsync` likewise,
/// else `~/.local/state/irsync` (on every Unix: `dirs` honours the
/// variables only on Linux); the client identity `id_ed25519` beside the config. Without a home,
/// only what an XDG variable names: never a folder under the current
/// directory.
pub fn default_locations(env: &dyn Fn(&str) -> Option<OsString>) -> super::Locations {
    locations_with_home(env, home_dir(env))
}

/// [`default_locations`] with `home` as the home directory.
fn locations_with_home(
    env: &dyn Fn(&str) -> Option<OsString>,
    home: Option<std::path::PathBuf>,
) -> super::Locations {
    // An XDG variable counts only as an absolute path, as the spec says.
    let xdg = |name: &str| {
        env(name)
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let state = xdg("XDG_STATE_HOME")
        .or_else(|| home.as_ref().map(|h| h.join(".local/state")))
        .map(|s| s.join("irsync"));
    let config = xdg("XDG_CONFIG_HOME")
        .or_else(|| home.as_ref().map(|h| h.join(".config")))
        .map(|c| c.join("irsync"));
    super::Locations {
        config: config.as_ref().map(|c| c.join("irsync.toml")),
        state,
        identity: config.map(|c| c.join("id_ed25519")),
    }
}

// ---------------------------------------------------------------------------
// Time.

/// `secs` since the epoch as local time, `YYYY-MM-DD HH:MM:SS`; `@secs`
/// when the system cannot convert it.
pub fn local_time(secs: i64) -> String {
    // `time_t`, inferred: naming the alias is deprecated on musl.
    let t = secs as _;
    // SAFETY: `tm` is a plain C struct of integers (and, on some systems, a
    // pointer to the zone name, which may be null), so all zero bytes is a
    // valid value.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers come from references to locals that outlive
    // the call. localtime_r reads `t` and returns its result only through
    // `tm`, not in a static buffer as localtime does. It also reads TZ and
    // updates libc's own time-zone state, which libc guards with a lock;
    // nothing in irsync changes the environment while it runs.
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if !ok {
        return format!("@{secs}");
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

// ---------------------------------------------------------------------------
// Private files (`private.rs`); limits, process usage, the host name and
// signals (`process.rs`); a daemon started in the background
// (`daemonize.rs`).

mod nets;
pub use nets::*;

mod private;
pub use private::*;

mod process;
pub use process::*;

mod udp;
pub use udp::*;

pub mod daemonize;

pub mod service;

// ---------------------------------------------------------------------------
// Test helpers.

/// Helpers for tests, in this crate and in `tests/`: what a test needs
/// from the system goes through here.
#[doc(hidden)]
pub mod testutil;

/// See [`Dir::ignores_case`].
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn ignores_case(fd: &OwnedFd) -> Option<bool> {
    use std::os::fd::AsRawFd;
    // SAFETY: `fd` is an open descriptor borrowed for the call, and
    // fpathconf only reads it and returns a number.
    match unsafe { libc::fpathconf(fd.as_raw_fd(), libc::_PC_CASE_SENSITIVE) } {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}

/// See [`Dir::ignores_case`].
#[cfg(target_os = "linux")]
fn ignores_case(fd: &OwnedFd) -> Option<bool> {
    use nix::sys::statfs::{
        fstatfs, BTRFS_SUPER_MAGIC, EXT4_SUPER_MAGIC, F2FS_SUPER_MAGIC, TMPFS_MAGIC,
    };
    use std::os::fd::AsRawFd;
    /// `FS_CASEFOLD_FL` in `linux/fs.h`, which libc does not name.
    const FS_CASEFOLD_FL: libc::c_int = 0x4000_0000;
    let kind = fstatfs(fd).ok()?.filesystem_type();
    if kind == BTRFS_SUPER_MAGIC {
        return Some(false);
    }
    if fat_volume(fd).is_some() {
        return Some(true);
    }
    if ![EXT4_SUPER_MAGIC, F2FS_SUPER_MAGIC, TMPFS_MAGIC].contains(&kind) {
        return None;
    }
    let mut flags: libc::c_int = 0;
    // SAFETY: `fd` is an open descriptor borrowed for the call, and
    // FS_IOC_GETFLAGS writes one int, the inode's flags, to `flags`, a
    // local that outlives the call.
    let r = unsafe { libc::ioctl(fd.as_raw_fd(), libc::FS_IOC_GETFLAGS, &mut flags) };
    (r == 0).then_some(flags & FS_CASEFOLD_FL != 0)
}

/// See [`Dir::ignores_case`].
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux")))]
fn ignores_case(_: &OwnedFd) -> Option<bool> {
    None
}

/// Whether the kernel knows `O_NOFOLLOW_ANY`: macOS 11 (Darwin 20) and
/// later. An older one may ignore the flag and follow a symlink.
#[cfg(target_os = "macos")]
fn knows_nofollow_any() -> bool {
    use std::sync::OnceLock;
    static KNOWS: OnceLock<bool> = OnceLock::new();
    *KNOWS.get_or_init(|| {
        nix::sys::utsname::uname()
            .ok()
            .and_then(|u| {
                let release = u.release().to_str()?.to_owned();
                release.split('.').next()?.parse::<u32>().ok()
            })
            .is_some_and(|major| major >= 20)
    })
}

#[cfg(test)]
mod tests {
    /// Without a home and without XDG variables there is no default
    /// location at all, never one under the current directory; an XDG
    /// variable alone still names its own folder.
    /// A relative `HOME` is no home: it would put the files under the
    /// current directory.
    #[test]
    fn relative_home_is_no_home() {
        let relative = |k: &str| (k == "HOME").then(|| "foo".into());
        let home = super::home_dir(&relative);
        assert!(home.as_ref().is_none_or(|h| h.is_absolute()), "{home:?}");
    }

    #[test]
    fn no_home_names_no_locations() {
        let none = |_: &str| -> Option<std::ffi::OsString> { None };
        let l = super::locations_with_home(&none, None);
        assert_eq!(l.config, None);
        assert_eq!(l.state, None);
        assert_eq!(l.identity, None);
        let config_only = |k: &str| (k == "XDG_CONFIG_HOME").then(|| "/c".into());
        let l = super::locations_with_home(&config_only, None);
        assert_eq!(
            l.config,
            Some(std::path::PathBuf::from("/c/irsync/irsync.toml"))
        );
        assert_eq!(
            l.identity,
            Some(std::path::PathBuf::from("/c/irsync/id_ed25519"))
        );
        assert_eq!(l.state, None);
        let state_only = |k: &str| (k == "XDG_STATE_HOME").then(|| "/s".into());
        let l = super::locations_with_home(&state_only, None);
        assert_eq!(l.state, Some(std::path::PathBuf::from("/s/irsync")));
        assert_eq!(l.config, None);
    }

    use super::*;

    #[test]
    fn causes_from_error_numbers() {
        let freebsd = cfg!(target_os = "freebsd");
        let cases = [
            (libc::ELOOP, Cause::LinkRefused),
            (
                libc::EMLINK,
                if freebsd {
                    Cause::LinkRefused
                } else {
                    Cause::Other
                },
            ),
            (libc::ENOENT, Cause::NotThere),
            (libc::EEXIST, Cause::AlreadyThere),
            (libc::ENOTDIR, Cause::NotADirectory),
            (libc::EISDIR, Cause::IsADirectory),
            (libc::ENOTEMPTY, Cause::NotEmpty),
            (libc::EXDEV, Cause::CrossDevice),
            (libc::EMFILE, Cause::OutOfHandles),
            (libc::ENFILE, Cause::OutOfHandles),
            (libc::EOPNOTSUPP, Cause::NotSupported),
            (libc::ENOTSUP, Cause::NotSupported),
            (libc::ENOSYS, Cause::NotSupported),
            (libc::EACCES, Cause::Other),
            (libc::EAGAIN, Cause::Other),
            (libc::ENOSPC, Cause::Other),
        ];
        for (n, want) in cases {
            assert_eq!(cause(&io::Error::from_raw_os_error(n)), want, "{n}");
        }
        assert_eq!(cause(&io::Error::other("x")), Cause::Other);
    }

    /// The answer for a volume without links, for a run with no FAT volume
    /// to ask: it reads as not supported, in the words Windows uses. On real
    /// volumes: `dir_tests/fat.rs`.
    #[test]
    fn a_volume_without_links_says_not_supported() {
        for what in ["symlinks", "hard links"] {
            let e = no_links(what);
            assert_eq!(cause(&e), Cause::NotSupported);
            assert_eq!(
                e.to_string(),
                format!("this volume cannot hold {what} (exFAT and FAT32 have none)")
            );
        }
        // A volume that is not FAT keeps the error it gave.
        let t = tempfile::tempdir().unwrap();
        let d = Dir::open_root(t.path()).unwrap();
        if fat_volume(&d.0).is_none() {
            let e = link_error(&d.0, "symlinks", nix::Error::EPERM);
            assert_eq!(e.raw_os_error(), Some(libc::EPERM));
        }
    }

    #[test]
    fn extra_transient_errors_are_the_shortages_no_cause_names() {
        for n in [libc::EAGAIN, libc::ENOMEM, libc::ENOBUFS] {
            assert!(is_transient_extra(&io::Error::from_raw_os_error(n)), "{n}");
        }
        for n in [libc::EMFILE, libc::ENFILE, libc::EACCES, libc::ENOSPC] {
            assert!(!is_transient_extra(&io::Error::from_raw_os_error(n)), "{n}");
        }
        assert!(!is_transient_extra(&io::Error::other("x")));
    }

    /// `mode_of_kind` (platform-neutral, part of the wire format) gives
    /// this system's own `S_IF*` bits.
    // `mode_t` is narrower on macOS and FreeBSD.
    #[allow(clippy::unnecessary_cast)]
    #[test]
    fn kind_bits_are_the_systems_own() {
        let cases = [
            (Kind::File, libc::S_IFREG),
            (Kind::Dir, libc::S_IFDIR),
            (Kind::Symlink, libc::S_IFLNK),
            (Kind::Fifo, libc::S_IFIFO),
            (Kind::CharDev, libc::S_IFCHR),
            (Kind::BlockDev, libc::S_IFBLK),
            (Kind::Socket, libc::S_IFSOCK),
        ];
        for (kind, bits) in cases {
            assert_eq!(crate::mode_of_kind(kind), bits as u32, "{kind:?}");
            assert_eq!(kind_of_mode(bits as u32), kind, "{kind:?}");
        }
        assert_eq!(crate::mode_of_kind(Kind::Other), 0);
    }

    #[test]
    fn names_and_bytes_round_trip() {
        for b in [&b"plain"[..], b"caf\xe9", b"\xff\xfe", b""] {
            let os = bytes_to_os(b).unwrap();
            assert_eq!(os_to_bytes(&os), b);
        }
    }
}
