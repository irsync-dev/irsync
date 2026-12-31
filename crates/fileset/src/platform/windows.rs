//! The Windows implementation: `std::os::windows`, `winapi-util`,
//! `windows-sys` and `cpu-time`.
//!
//! Nothing here follows a reparse point of any kind: metadata is read from a
//! handle opened on the reparse point itself, and a file opened for hashing
//! that turns out to be one is refused.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, ERROR_LOCK_VIOLATION, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FileAttributeTagInfo, FileBasicInfo, FileIdInfo, FindClose, FindFirstFileW,
    GetFileInformationByHandleEx, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_READ_ATTRIBUTES,
    WIN32_FIND_DATAW,
};
use windows_sys::Win32::System::Ioctl::FSCTL_GET_REPARSE_POINT;
use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_SYMLINK;
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::{Stat, Xattrs};
use crate::model::{Kind, Timespec};
use crate::wtf8;

/// A fixed-size information class and the struct `GetFileInformationByHandleEx`
/// fills for it. Private to this file, so sealed: implemented only below, for
/// structs of integer fields.
trait InfoClass: Copy + Default {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS;
}

impl InfoClass for FILE_BASIC_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileBasicInfo;
}

impl InfoClass for FILE_ATTRIBUTE_TAG_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileAttributeTagInfo;
}

impl InfoClass for FILE_ID_INFO {
    const CLASS: FILE_INFO_BY_HANDLE_CLASS = FileIdInfo;
}

/// Reads one fixed-size information class of an open file.
fn file_info<T: InfoClass>(file: &File) -> io::Result<T> {
    let mut buf = T::default();
    let size = u32::try_from(std::mem::size_of::<T>()).expect("an information class fits in u32");
    // SAFETY: the handle is that of `file`, which stays open for the borrow,
    // so it is valid for the whole call. The buffer is `buf`, a `T` built by
    // `Default`, every field zero, and the size the call is given is
    // `size_of::<T>()`, so it writes at most that many bytes, all inside
    // `buf`. `T` is one of the three types `InfoClass` is implemented for (it
    // is sealed): FILE_BASIC_INFO with FileBasicInfo, FILE_ATTRIBUTE_TAG_INFO
    // with FileAttributeTagInfo, FILE_ID_INFO with FileIdInfo, each the
    // struct its class fills. All are `#[repr(C)]` structs of integer
    // fields and byte arrays, valid for any bit pattern, so
    // whatever the call writes leaves `buf` a valid `T`.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            T::CLASS,
            (&mut buf as *mut T).cast(),
            size,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(buf)
}

/// A 128-bit file id as the 64 bits of [`Stat`]'s `ino`. NTFS fills
/// only the low half, which is its 64-bit file index and stays as it is.
/// ReFS uses both (the directory's number and the file's number in it),
/// and its own 64-bit index packs the two into fewer bits, so two files
/// may share one. Here the high half is mixed over all 64 bits first (the
/// finalizer of MurmurHash3, which maps 0 to 0 and no two values to the
/// same one): two ids that differ get the same result about once in 2^64
/// pairs. irsync folds the id the same way.
fn fold_file_id(id: [u8; 16]) -> u64 {
    let id = u128::from_le_bytes(id);
    let (low, mut high) = (id as u64, (id >> 64) as u64);
    high ^= high >> 33;
    high = high.wrapping_mul(0xff51_afd7_ed55_8ccd);
    high ^= high >> 33;
    high = high.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    high ^= high >> 33;
    low ^ high
}

/// Which file the open `file` is, for `ino`: its 128-bit id, folded
/// ([`fold_file_id`]). FAT32 and exFAT lack that class
/// (`ERROR_INVALID_PARAMETER`): there the 64-bit `index` is all there is.
fn file_id(file: &File, index: u64) -> io::Result<u64> {
    match file_info::<FILE_ID_INFO>(file) {
        Ok(id) => Ok(fold_file_id(id.FileId.Identifier)),
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => Ok(index),
        Err(e) => Err(e),
    }
}

/// A FILETIME (100 ns steps since 1601) as a Unix time.
fn filetime_to_timespec(ft: i64) -> Timespec {
    Timespec {
        sec: ft.div_euclid(10_000_000) - 11_644_473_600,
        nsec: (ft.rem_euclid(10_000_000) * 100) as u32,
    }
}

/// The kind of an object from its attributes and, for a reparse point, its
/// tag. The reparse test comes first: a junction has the directory attribute.
fn kind_of(attributes: u32, reparse_tag: Option<u32>) -> Kind {
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        if reparse_tag == Some(IO_REPARSE_TAG_SYMLINK) {
            Kind::Symlink
        } else {
            Kind::Other
        }
    } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        Kind::Dir
    } else {
        Kind::File
    }
}

/// Opens `abs` to read its metadata: the object itself, a reparse point
/// included, and a directory too.
fn open_for_metadata(abs: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(abs)
}

/// Whether the last component of `abs` is spelled on disk exactly as given.
/// NTFS finds a name whatever its case, so a lookup of `README` succeeds
/// where only `Readme` exists; the directory entry tells them apart.
pub fn name_matches_on_disk(abs: &Path) -> io::Result<bool> {
    let Some(want) = abs.file_name() else {
        return Ok(true);
    };
    let wide: Vec<u16> = abs.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut data = std::mem::MaybeUninit::<WIN32_FIND_DATAW>::zeroed();
    // SAFETY: `wide` is NUL-terminated and outlives the call, and `data` points to
    // writable memory the size of a WIN32_FIND_DATAW.
    let h = unsafe { FindFirstFileW(wide.as_ptr(), data.as_mut_ptr()) };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `h` is the search handle FindFirstFileW just returned, closed once here.
    unsafe { FindClose(h) };
    // SAFETY: FindFirstFileW succeeded, so it filled `data` (which started zeroed).
    let data = unsafe { data.assume_init() };
    let name = &data.cFileName;
    let len = name.iter().position(|&u| u == 0).unwrap_or(name.len());
    Ok(name[..len].iter().copied().eq(want.encode_wide()))
}

/// Reads the metadata of `abs` without following a reparse point.
pub fn lstat(abs: &Path) -> io::Result<Stat> {
    let file = open_for_metadata(abs)?;
    let info = winapi_util::file::information(&file)?;
    let basic: FILE_BASIC_INFO = file_info(&file)?;
    // The attributes are a DWORD; winapi-util widens them.
    let attributes = info.file_attributes() as u32;
    let reparse_tag = if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        let tag: FILE_ATTRIBUTE_TAG_INFO = file_info(&file)?;
        Some(tag.ReparseTag)
    } else {
        None
    };
    let kind = kind_of(attributes, reparse_tag);
    Ok(Stat {
        kind,
        mode: 0,
        uid: 0,
        gid: 0,
        size: if kind == Kind::Dir {
            0
        } else {
            info.file_size()
        },
        nlink: info.number_of_links(),
        ino: file_id(&file, info.file_index())?,
        dev: info.volume_serial_number(),
        rdev: 0,
        mtime: filetime_to_timespec(basic.LastWriteTime),
        ctime: filetime_to_timespec(basic.ChangeTime),
    })
}

/// The target of the symlink `abs`, as the bytes it holds.
/// The target of the symlink at `abs` as it was given: the print name of its
/// reparse buffer (see [`super::reparse`]), which is what irsync writes and
/// compares. `std::fs::read_link` gives the substitute name, which differs
/// for a target such as `/x`.
pub fn read_link(abs: &Path) -> io::Result<Vec<u8>> {
    let file = open_for_metadata(abs)?;
    // MAXIMUM_REPARSE_DATA_BUFFER_SIZE: no reparse buffer is larger.
    let mut buf = vec![0u8; 16 * 1024];
    let mut returned = 0u32;
    // SAFETY: the handle is open for the call's duration; no input buffer is
    // passed; `buf` is writable for the length given, and `returned` is a
    // valid u32. The call is synchronous (no OVERLAPPED).
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle() as HANDLE,
            FSCTL_GET_REPARSE_POINT,
            std::ptr::null(),
            0,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    buf.truncate(returned as usize);
    Ok(wtf8::encode(&super::reparse::link_target(&buf)?))
}

/// Extended attributes are not recorded on Windows.
pub fn read_xattrs(_abs: &Path) -> (Xattrs, Option<io::Error>) {
    (Vec::new(), None)
}

/// Whether `md`, read without following a final link, is that of a reparse
/// point of any kind.
pub fn is_link(md: &std::fs::Metadata) -> bool {
    md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Opens `abs` read-only. A reparse point there is not followed: it is an
/// error.
pub fn open_nofollow(abs: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(abs)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// The stored bytes of a name: WTF-8.
pub fn os_to_bytes(name: &OsStr) -> Vec<u8> {
    wtf8::encode(&name.encode_wide().collect::<Vec<u16>>())
}

/// The name that stored bytes stand for. Bytes that are not WTF-8 are an
/// error.
pub fn bytes_to_os(bytes: &[u8]) -> io::Result<OsString> {
    let units = wtf8::decode(bytes).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("not a stored name: bad bytes at offset {}", e.at),
        )
    })?;
    Ok(OsString::from_wide(&units))
}

/// The path below `root` of the stored, `/`-separated relative path `rel`.
/// Each component must name exactly one entry: a stored name that Windows
/// would read as a drive, a root, `.`, `..` or more than one component is an
/// error, and so is one NTFS cannot hold (see [`ntfs_refuses`]).
///
/// The components are collected first and joined to `root` in one step. A
/// canonical root is a verbatim path (`\\?\C:\…`), and `PathBuf::push` on one
/// of those reads the whole path again and rebuilds it, so a push for each
/// component took time with the square of the depth: 30 ms for one path 2000
/// levels deep, where this takes a fraction of one.
pub fn rel_to_path(root: &Path, rel: &[u8]) -> io::Result<PathBuf> {
    let mut below = PathBuf::new();
    for part in rel.split(|&b| b == b'/') {
        if ntfs_refuses(part) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a stored path component",
            ));
        }
        let name = bytes_to_os(part)?;
        let mut components = Path::new(&name).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(n)), None) if n == name.as_os_str() => below.push(&name),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "not a stored path component",
                ))
            }
        }
    }
    Ok(root.join(below))
}

/// Whether the stored name `part` holds a character NTFS refuses in a
/// name: one of `< > : " | ? *` or one below U+0020. (`:` would name an
/// alternate data stream.) In WTF-8 every byte below 0x80 is such a
/// character itself, never part of a longer one.
fn ntfs_refuses(part: &[u8]) -> bool {
    part.iter()
        .any(|&b| b < 0x20 || matches!(b, b'<' | b'>' | b':' | b'"' | b'|' | b'?' | b'*'))
}

/// The stored bytes of the relative path `rel`: its components, joined with
/// `/`.
pub fn path_to_rel(rel: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, c) in rel.components().enumerate() {
        if i > 0 {
            out.push(b'/');
        }
        out.extend(os_to_bytes(c.as_os_str()));
    }
    out
}

/// Names Windows keeps at the top of an NTFS volume: `System Volume
/// Information` cannot be read, and `$RECYCLE.BIN` holds every user's
/// deleted files. The walk neither records nor descends them.
///
/// irsync has a list of its own (`BUILTIN_EXCLUDES` in `irsync-platform`),
/// and `tests/system_folder_lists.rs` of the `irsync` crate fails when the
/// two differ: change both together.
pub const BUILTIN_EXCLUDES: &[&str] = &["$RECYCLE.BIN", "System Volume Information"];

/// Whether the name `name` is one of the [`BUILTIN_EXCLUDES`], ignoring
/// ASCII case: NTFS names are case-insensitive, and Windows writes these
/// in more than one case.
pub fn is_builtin_exclude(name: &[u8]) -> bool {
    BUILTIN_EXCLUDES
        .iter()
        .any(|n| n.as_bytes().eq_ignore_ascii_case(name))
}

/// Whether `e` is a read refused because another handle holds a byte-range
/// lock on what it reads. Such locks are mandatory on Windows.
pub fn is_lock_violation(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32)
}

/// CPU time the calling thread has used so far (user and system), or `None`
/// if the clock cannot be read.
pub fn thread_cpu_time() -> Option<Duration> {
    cpu_time::ThreadTime::try_now()
        .ok()
        .map(|t| t.as_duration())
}

/// Not known on Windows.
pub fn core_split() -> Option<(usize, usize)> {
    None
}

/// Helpers for the tests, here and in `tests/`: what they need of the system
/// beyond the interface above.
#[doc(hidden)]
pub mod testutil {
    use std::fs::{File, FileTimes, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;
    use std::time::SystemTime;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
    };

    /// A directory symlink when `target`, resolved against the link's
    /// directory, is a directory; a file symlink otherwise, a dangling
    /// target included.
    pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
        let resolved = link.parent().unwrap_or(Path::new(".")).join(target);
        if resolved.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }

    /// A file symlink at `link` laid out as irsync makes one: `substitute` is
    /// what Windows follows, `print` the target as given, marked relative
    /// unless `substitute` starts with `\??\`.
    pub fn symlink_as_irsync(link: &Path, substitute: &str, print: &str) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
        use windows_sys::Win32::System::IO::DeviceIoControl;

        let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let flags = if substitute.starts_with("\\??\\") {
            0
        } else {
            1
        };
        let buf = crate::platform::reparse::reparse_buffer(
            crate::platform::reparse::TAG_SYMLINK,
            &units(substitute),
            &units(print),
            flags,
        );
        File::create(link)?;
        let f = OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | super::FILE_FLAG_OPEN_REPARSE_POINT)
            .open(link)?;
        let mut returned = 0u32;
        // SAFETY: the handle is open for the call's duration; `buf` is readable
        // for the length given; no output buffer; `returned` is a valid u32;
        // synchronous (no OVERLAPPED).
        let ok = unsafe {
            DeviceIoControl(
                f.as_raw_handle() as HANDLE,
                FSCTL_SET_REPARSE_POINT,
                buf.as_ptr().cast(),
                buf.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            drop(f);
            let _ = std::fs::remove_file(link);
            return Err(e);
        }
        Ok(())
    }

    /// False when this user may not create symlinks (that needs Developer
    /// Mode, an elevated process or the symlink privilege); panics instead
    /// when the environment variable `CI` is set.
    pub fn symlinks_available(dir: &Path) -> bool {
        // ERROR_PRIVILEGE_NOT_HELD: the one failure that means "not allowed".
        const PRIVILEGE_NOT_HELD: i32 = 1314;
        let probe = dir.join(".fileset-symlink-probe");
        match std::os::windows::fs::symlink_file("target", &probe) {
            Ok(()) => {
                std::fs::remove_file(&probe).unwrap();
                true
            }
            Err(e) if e.raw_os_error() != Some(PRIVILEGE_NOT_HELD) => {
                panic!("symlink probe {}: {e}", probe.display())
            }
            Err(e) => {
                assert!(
                    std::env::var_os("CI").is_none(),
                    "CI is set, but this user may not create symlinks: {e}"
                );
                eprintln!("skipping: this user may not create symlinks here: {e}");
                false
            }
        }
    }

    /// A file or directory held open with no sharing until this is dropped.
    pub struct Unreadable {
        _file: File,
    }

    /// Holds `path` open with no sharing until the result is dropped: a file
    /// cannot be opened to read, a directory cannot be listed, and either can
    /// still be stat'ed. `None` when it can still be read anyway.
    pub fn make_unreadable(path: &Path) -> Option<Unreadable> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(0)
            // Needed to open a directory; no effect on a file.
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap();
        let readable = if path.is_dir() {
            std::fs::read_dir(path).is_ok()
        } else {
            File::open(path).is_ok()
        };
        if readable {
            return None;
        }
        Some(Unreadable { _file: file })
    }

    /// Sets the mtime of a file or directory the caller owns, without
    /// needing write access to its content.
    pub fn set_mtime(path: &Path, t: SystemTime) {
        OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(t))
            .unwrap();
    }

    /// There are no FIFOs on Windows.
    pub fn mkfifo(_path: &Path) -> bool {
        false
    }

    /// An entry that denies this user reading `path`, removed again when
    /// this is dropped.
    pub struct ReadDenied {
        path: std::path::PathBuf,
        user: String,
    }

    impl Drop for ReadDenied {
        fn drop(&mut self) {
            let _ = std::process::Command::new("icacls")
                .arg(&self.path)
                .arg("/remove:d")
                .arg(&self.user)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }

    /// Denies the current user (`USERNAME`) read access to `path`, its
    /// attributes included, with `icacls`, until the result is dropped.
    /// `R` holds read-attributes already: `(R,RA)` makes the same entry. An
    /// elevated process may still stat `path` (see the test that uses it).
    /// `None`, saying so on stderr, when `icacls` cannot do it here; panics
    /// instead when the environment variable `CI` is set.
    pub fn deny_read(path: &Path) -> Option<ReadDenied> {
        let skip = |why: String| {
            assert!(std::env::var_os("CI").is_none(), "CI is set, but {why}");
            eprintln!("skipping: {why}");
            None
        };
        let Some(user) = std::env::var_os("USERNAME").and_then(|u| u.into_string().ok()) else {
            return skip("USERNAME is not set".into());
        };
        let out = std::process::Command::new("icacls")
            .arg(path)
            .arg("/deny")
            .arg(format!("{user}:(R)"))
            .output();
        match out {
            Ok(o) if o.status.success() => Some(ReadDenied {
                path: path.to_path_buf(),
                user,
            }),
            Ok(o) => skip(format!(
                "icacls /deny failed: {}",
                String::from_utf8_lossy(&o.stdout).trim()
            )),
            Err(e) => skip(format!("cannot run icacls: {e}")),
        }
    }

    /// Creates a junction at `link` that points to the directory `target`.
    #[cfg(windows)]
    pub fn junction(target: &Path, link: &Path) {
        let status = std::process::Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(
            status.success(),
            "mklink /J {} {} failed",
            link.display(),
            target.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_link_gives_the_target_as_irsync_wrote_it() {
        let d = tempfile::tempdir().unwrap();
        if !testutil::symlinks_available(d.path()) {
            return;
        }
        let l = d.path().join("l");
        if let Err(e) = testutil::symlink_as_irsync(&l, "\\nowhere\\x", "/nowhere/x") {
            assert!(
                std::env::var_os("CI").is_none(),
                "cannot make the link: {e}"
            );
            return;
        }
        assert_eq!(read_link(&l).unwrap(), b"/nowhere/x");
        let r = d.path().join("r");
        testutil::symlink(Path::new("a\\b"), &r).unwrap();
        assert_eq!(read_link(&r).unwrap(), b"a\\b");
    }

    #[test]
    fn name_matches_on_disk_sees_case() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("Readme"), "x").unwrap();
        std::fs::create_dir(d.path().join("Docs")).unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        assert!(name_matches_on_disk(&root.join("Readme")).unwrap());
        assert!(!name_matches_on_disk(&root.join("README")).unwrap());
        assert!(name_matches_on_disk(&root.join("Docs")).unwrap());
        assert!(!name_matches_on_disk(&root.join("docs")).unwrap());
        assert_eq!(
            name_matches_on_disk(&root.join("gone")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn filetime_conversion() {
        assert_eq!(
            filetime_to_timespec(116_444_736_000_000_000),
            Timespec { sec: 0, nsec: 0 }
        );
        assert_eq!(
            filetime_to_timespec(116_444_736_000_000_001),
            Timespec { sec: 0, nsec: 100 }
        );
        assert_eq!(
            filetime_to_timespec(0),
            Timespec {
                sec: -11_644_473_600,
                nsec: 0
            }
        );
    }

    #[test]
    fn names_round_trip_through_the_os() {
        let cases: [&[u16]; 3] = [&[0x61], &[0xD800], &[0x61, 0xDFFF, 0x62]];
        for units in cases {
            let bytes = os_to_bytes(&OsString::from_wide(units));
            let back: Vec<u16> = bytes_to_os(&bytes).unwrap().encode_wide().collect();
            assert_eq!(back, units, "{bytes:02X?}");
        }
    }

    #[test]
    fn invalid_stored_bytes_are_an_error() {
        let err = bytes_to_os(b"a\xFF").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_junction_is_other_and_a_symlink_is_a_symlink() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("t");
        std::fs::create_dir(&target).unwrap();
        let j = d.path().join("j");
        testutil::junction(&target, &j);
        assert_eq!(lstat(&j).unwrap().kind, Kind::Other);
        assert!(is_link(&std::fs::symlink_metadata(&j).unwrap()));
        assert_eq!(lstat(&target).unwrap().kind, Kind::Dir);
        assert_eq!(lstat(&target).unwrap().size, 0);
        if testutil::symlinks_available(d.path()) {
            let s = d.path().join("s");
            testutil::symlink(Path::new("t"), &s).unwrap();
            assert_eq!(lstat(&s).unwrap().kind, Kind::Symlink);
            assert_eq!(read_link(&s).unwrap(), b"t");
        }
    }

    #[test]
    fn open_nofollow_refuses_a_reparse_point() {
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("t");
        std::fs::create_dir(&target).unwrap();
        let j = d.path().join("j");
        testutil::junction(&target, &j);
        assert!(open_nofollow(&j).is_err());
        let f = d.path().join("f");
        std::fs::write(&f, b"x").unwrap();
        assert!(open_nofollow(&f).is_ok());
    }

    #[test]
    fn rel_paths_round_trip() {
        let root = Path::new(r"C:\root");
        let p = rel_to_path(root, b"a/b/c").unwrap();
        assert_eq!(p, Path::new(r"C:\root\a\b\c"));
        assert_eq!(path_to_rel(p.strip_prefix(root).unwrap()), b"a/b/c");
        for bad in [&b"a/../b"[..], b"C:x", b"a/./b", b"a\\b", b"a//b", b"a\xFF"] {
            assert!(rel_to_path(root, bad).is_err(), "{bad:?}");
        }
        // Names NTFS cannot hold: `ab:c` would name a stream of `ab`.
        for bad in [
            &b"ab:c"[..],
            b"d/ab:c",
            b"a<b",
            b"a>b",
            b"a\"b",
            b"a|b",
            b"a?b",
            b"a*b",
            b"a\x01b",
            b"a\x1Fb",
        ] {
            let err = rel_to_path(root, bad).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{bad:?}");
        }
        assert!(rel_to_path(root, b"a b/c.d").is_ok());
    }

    /// A canonical root is in the extended form, where nothing is normalized: the
    /// components are appended as they are, however many there are.
    #[test]
    fn rel_paths_below_an_extended_root_are_appended_as_they_are() {
        let root = Path::new(r"\\?\C:\root");
        assert_eq!(
            rel_to_path(root, b"a/b. /c").unwrap().as_os_str(),
            r"\\?\C:\root\a\b. \c"
        );
        let deep = vec!["d"; 2000];
        assert_eq!(
            rel_to_path(root, deep.join("/").as_bytes())
                .unwrap()
                .as_os_str()
                .to_str()
                .unwrap(),
            format!(r"\\?\C:\root\{}", deep.join("\\"))
        );
    }

    #[test]
    fn builtin_excludes_match_in_any_case() {
        assert_eq!(
            BUILTIN_EXCLUDES,
            &["$RECYCLE.BIN", "System Volume Information"]
        );
        for name in [
            &b"$RECYCLE.BIN"[..],
            b"$Recycle.Bin",
            b"$recycle.bin",
            b"System Volume Information",
            b"SYSTEM VOLUME INFORMATION",
            b"system volume information",
        ] {
            assert!(is_builtin_exclude(name), "{name:?}");
        }
        for name in [
            &b".Trashes"[..],
            b".Spotlight-V100",
            b"$RECYCLE.BIN.old",
            b"$RECYCLE",
            b"System Volume",
            b"",
        ] {
            assert!(!is_builtin_exclude(name), "{name:?}");
        }
    }

    #[test]
    fn file_facts() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        std::fs::write(&f, b"abc").unwrap();
        let st = lstat(&f).unwrap();
        assert_eq!(st.kind, Kind::File);
        assert_eq!(st.size, 3);
        assert_eq!(st.nlink, 1);
        assert_ne!(st.ino, 0);
        assert!(st.mtime.sec > 1_600_000_000);
        assert!(st.ctime.sec > 1_600_000_000);
        std::fs::hard_link(&f, d.path().join("g")).unwrap();
        let st2 = lstat(&f).unwrap();
        assert_eq!(st2.nlink, 2);
        assert_eq!(st2.ino, lstat(&d.path().join("g")).unwrap().ino);
        assert_eq!(st2.dev, lstat(&d.path().join("g")).unwrap().dev);
    }

    #[test]
    fn a_file_id_is_folded_into_64_bits() {
        let id = |high: u64, low: u64| {
            fold_file_id(((u128::from(high) << 64) | u128::from(low)).to_le_bytes())
        };
        // NTFS: only the low half is used, and it stays.
        for low in [0, 1, 0x0005_0000_0002_3974, u64::MAX] {
            assert_eq!(id(0, low), low);
        }
        // ReFS: a directory's number above, a file's number in it below.
        let mut seen = std::collections::HashSet::new();
        for high in (0..200).chain([1 << 20, 1 << 32, u64::MAX]) {
            for low in (0..200).chain([1 << 12, 1 << 44, u64::MAX]) {
                assert!(seen.insert(id(high, low)), "{high:#x} {low:#x}");
            }
        }
    }

    /// Where a volume uses only the low half of the 128-bit id (NTFS), a
    /// file keeps the number it had as its 64-bit index.
    #[test]
    fn the_folded_id_is_the_file_index_where_that_is_all_of_it() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        std::fs::write(&f, b"x").unwrap();
        let file = File::open(&f).unwrap();
        let index = winapi_util::file::information(&file).unwrap().file_index();
        let id: FILE_ID_INFO = file_info(&file).unwrap();
        if id.FileId.Identifier[8..] == [0; 8] {
            assert_eq!(lstat(&f).unwrap().ino, index);
        } else {
            eprintln!("skipping: the temporary directory's volume uses all 128 bits");
        }
    }

    /// On ReFS (`IRSYNC_TEST_REFS`), the first files of two directories,
    /// which it numbers alike, are two files; two names of one are one.
    #[test]
    fn files_on_refs_are_told_apart_by_the_whole_id() {
        let Some(base) = std::env::var_os("IRSYNC_TEST_REFS").filter(|p| !p.is_empty()) else {
            eprintln!("skipping: IRSYNC_TEST_REFS names no directory on a ReFS volume");
            return;
        };
        let d = tempfile::tempdir_in(base).unwrap();
        let mut ids = std::collections::HashSet::new();
        for name in ["p", "q", "r"] {
            let sub = d.path().join(name);
            std::fs::create_dir(&sub).unwrap();
            std::fs::write(sub.join("first"), b"x").unwrap();
            assert!(ids.insert(lstat(&sub.join("first")).unwrap().ino));
            assert!(ids.insert(lstat(&sub).unwrap().ino));
        }
        std::fs::hard_link(d.path().join("p/first"), d.path().join("link")).unwrap();
        assert!(!ids.insert(lstat(&d.path().join("link")).unwrap().ino));
    }
}
