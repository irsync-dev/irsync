//! What a remote `PATH` means on the daemon: an export name, a path under
//! the daemon's home, or an absolute path, in that order, then the export
//! that contains it.

use crate::authz::{Access, Permissions};
use irsync_engine::config::exports::Export;
use irsync_engine::fs::paths::RelPath;
use irsync_engine::location::is_drive_path;
use irsync_engine::path_parts::{parts_of, split_path, Start};
use irsync_engine::platform::{bytes_to_os, Platform};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveError {
    /// A `..` component or a NUL byte.
    BadPath,
}

/// The export a resolved path falls in, and where below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved<'a> {
    pub name: &'a str,
    pub export: &'a Export,
    /// The remainder below the export's path.
    pub rel: RelPath,
    /// The client's access to the export; `read_only` is not applied here.
    pub access: Access,
}

/// The components of `path`, a path as a peer typed it, with `.` and empty
/// ones dropped; `..` and NUL are errors, and on Windows so is a `:` in a
/// component (a drive or a stream there, never a directory's name). The
/// first value says where the path starts.
fn components(path: &[u8], platform: Platform) -> Result<(Start, Vec<&[u8]>), ResolveError> {
    if path.contains(&0) {
        return Err(ResolveError::BadPath);
    }
    let (start, parts) = split_path(path, platform);
    // The name rule of `fs::names` (on Unix it refuses nothing).
    if parts
        .iter()
        .any(|c| *c == b".." || irsync_engine::fs::names::refused(c, platform).is_some())
    {
        return Err(ResolveError::BadPath);
    }
    Ok((start, parts))
}

/// Whether `path`, as a peer typed it, may become an automatic export: on
/// Windows a relative path, one on a plain drive (`C:\...`, also as
/// `\\?\C:\...` or `\\.\C:\...`, which name that same drive) or one rooted
/// on the daemon's current drive (`\x`), never another device
/// (`\\.\PhysicalDrive0\...`, `\\?\GLOBALROOT\...`) or a network share:
/// roots are on a local volume. On Unix every path may, as before.
///
/// A path rooted on the current drive (`\x`, `/x`) is kept: it lies on the
/// drive of the daemon's working directory, so which drive it names
/// depends on where the daemon was started. Where any typed path leads
/// is judged again, on its canonical form ([`auto_export_root_allowed`]).
pub fn auto_export_path_allowed(path: &[u8], platform: Platform) -> bool {
    match (platform, split_path(path, platform).0) {
        (Platform::Unix, _) | (Platform::Windows, Start::Relative | Start::Root) => true,
        (Platform::Windows, Start::Prefix(p)) => is_drive(&p),
    }
}

/// Whether `root`, the canonical path an automatic export would get (the
/// bytes of what `canonicalize` gave), is on a plain local drive: on
/// Windows only `\\?\C:\...` (or `C:\...`), so a link on a local drive
/// that leads to a network share (`\\?\UNC\...`) or a device does not
/// become an export. On Unix every root may, as before.
pub fn auto_export_root_allowed(root: &[u8], platform: Platform) -> bool {
    match (platform, split_path(root, platform).0) {
        (Platform::Unix, _) => true,
        (Platform::Windows, Start::Prefix(p)) => is_drive(&p),
        (Platform::Windows, Start::Relative | Start::Root) => false,
    }
}

/// The refusal of an `export add` path that is neither absolute nor under
/// `~`.
pub const REMOTE_NOT_ABSOLUTE: &str = "the path must be absolute or start with ~";

/// The refusal of a Windows path rooted on no drive (`\srv`).
pub const REMOTE_NO_DRIVE: &str = "the path must start with a drive (such as C:\\srv) or with ~: \
     without one it depends on the server's current drive";

/// The refusal of a network share or a device as an export path.
pub const REMOTE_NOT_LOCAL: &str =
    "the path must be on a local drive, not a network share or a device";

/// Why `raw`, the path of an `export add` a remote administrator sent that
/// is not under `~`, cannot become an export on `platform`; `None` when it
/// may. On Unix it must be absolute (start with `/`), as always. On Windows
/// it must start with a drive and its root (`C:\srv`, `C:/srv`, also
/// `\\?\C:\srv`), the local drives an automatic export may be on: not
/// relative (also not `C:` or `C:srv`, which lean on the drive's current
/// directory), not rooted without a drive (`\srv` would be on the server's
/// current drive), and never a network share or a device (also not the
/// device form of a drive, `\\.\C:\srv`).
pub fn remote_export_path_problem(raw: &str, platform: Platform) -> Option<&'static str> {
    match platform {
        Platform::Unix => (!raw.starts_with('/')).then_some(REMOTE_NOT_ABSOLUTE),
        Platform::Windows if is_drive_path(raw, platform) => {
            (raw.len() < 3).then_some(REMOTE_NOT_ABSOLUTE)
        }
        Platform::Windows => match split_path(raw.as_bytes(), platform).0 {
            Start::Relative => Some(REMOTE_NOT_ABSOLUTE),
            Start::Root => Some(REMOTE_NO_DRIVE),
            Start::Prefix(p) if is_drive(&p) && raw.starts_with(r"\\?\") => None,
            Start::Prefix(_) => Some(REMOTE_NOT_LOCAL),
        },
    }
}

/// Whether a [`Start::Prefix`] is a drive (`C:`).
fn is_drive(prefix: &[u8]) -> bool {
    prefix.len() == 2 && prefix[1] == b':'
}

/// The directory a path that starts at `start` is below: `/` on Unix; on
/// Windows `\` or the prefix and its root (`C:\`, `\\server\share\`).
/// `None` for a relative path.
fn root_of(start: &Start) -> Option<PathBuf> {
    let sep = Platform::CURRENT.separator();
    let bytes = match start {
        Start::Relative => return None,
        Start::Root => vec![sep],
        Start::Prefix(p) => [&p[..], &[sep]].concat(),
    };
    // Read from a name of this system, or ASCII.
    bytes_to_os(&bytes).ok().map(PathBuf::from)
}

/// `base` with `parts` appended; a part that is not a name of this system
/// is a bad path (never on Unix, where any bytes are a name).
fn join(base: PathBuf, parts: &[&[u8]]) -> Result<PathBuf, ResolveError> {
    let mut p = base;
    for c in parts {
        p.push(bytes_to_os(c).map_err(|_| ResolveError::BadPath)?);
    }
    Ok(p)
}

/// `path` as typed, to an absolute path: an export's directory when the
/// first component names one (that name is returned too), else under
/// `home` when relative (`~` as the first component is `home` too), else
/// as is. `Ok(None)` when the path is relative and there is no home.
pub fn resolve_path<'a>(
    path: &[u8],
    home: Option<&Path>,
    exports: &'a BTreeMap<String, Export>,
) -> Result<Option<(PathBuf, Option<&'a str>)>, ResolveError> {
    resolve_path_where(path, home, exports, |_, _| true)
}

/// [`resolve_path`], where a first component names an export only if
/// `usable` says so; any other name is a directory under `home`.
fn resolve_path_where<'a>(
    path: &[u8],
    home: Option<&Path>,
    exports: &'a BTreeMap<String, Export>,
    usable: impl Fn(&str, &Export) -> bool,
) -> Result<Option<(PathBuf, Option<&'a str>)>, ResolveError> {
    let (start, parts) = components(path, Platform::CURRENT)?;
    if start != Start::Relative {
        let root = root_of(&start).ok_or(ResolveError::BadPath)?;
        return Ok(Some((join(root, &parts)?, None)));
    }
    if let Some(first) = parts.first() {
        if let Some((name, e)) = std::str::from_utf8(first)
            .ok()
            .and_then(|n| exports.get_key_value(n))
            .filter(|(n, e)| usable(n, e))
        {
            return Ok(Some((join(e.path.clone(), &parts[1..])?, Some(name))));
        }
    }
    let Some(home) = home else {
        return Ok(None);
    };
    let rest = match parts.first() {
        Some(&b"~") => &parts[1..],
        _ => &parts[..],
    };
    Ok(Some((join(home.to_path_buf(), rest)?, None)))
}

/// The export containing `abs` among those the client may use: the longest
/// path wins; between equal paths `prefer` (the export a short name named)
/// wins, then the one with the best effective access (`read_only`
/// applied). Exports the client has no grant for do not take part: a grant
/// on an outer export reaches everything below it, and the reply for a
/// path never depends on where ungranted exports sit. `None` when no
/// export the client may use contains `abs`.
pub fn containing<'a>(
    abs: &Path,
    exports: &'a BTreeMap<String, Export>,
    grants: &Permissions,
    prefer: Option<&str>,
) -> Option<Resolved<'a>> {
    let target = parts_of(abs);
    let rank = |a: Access, e: &Export| match a {
        Access::ReadWrite if !e.read_only => 2,
        _ => 1,
    };
    // (path length, named by the client, effective access), then the export.
    type Candidate<'a> = ((usize, bool, u8), &'a str, &'a Export, Access);
    let mut best: Option<Candidate<'a>> = None;
    for (name, export) in exports {
        let Some(access) = grants.access_to(name, export) else {
            continue;
        };
        let prefix = parts_of(&export.path);
        if prefix.len() > target.len() || prefix != target[..prefix.len()] {
            continue;
        }
        let key = (
            prefix.len(),
            prefer == Some(name.as_str()),
            rank(access, export),
        );
        if best.is_none_or(|(k, ..)| key > k) {
            best = Some((key, name, export, access));
        }
    }
    let ((len, ..), name, export, access) = best?;
    let rel = RelPath::new(&target[len..].join(&b'/')).expect("components are valid names");
    Some(Resolved {
        name,
        export,
        rel,
        access,
    })
}

/// Both steps for the daemon: `Err(BadPath)`, or `Ok(None)` when the path
/// cannot be resolved or lies outside every export the client may use.
///
/// A first component stands for an export only when the client has a grant
/// for that export. The name of any other export is read as a directory
/// under the home, as if the export were not there, also when the client
/// may use that export's directory through another export: what a path
/// means to a client never depends on exports it has no grant for.
pub fn resolve<'a>(
    path: &[u8],
    home: Option<&Path>,
    exports: &'a BTreeMap<String, Export>,
    grants: &Permissions,
) -> Result<Option<Resolved<'a>>, ResolveError> {
    let usable = |name: &str, e: &Export| grants.access_to(name, e).is_some();
    Ok(resolve_path_where(path, home, exports, usable)?
        .and_then(|(abs, named)| containing(&abs, exports, grants, named)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_request_path_is_absolute_by_its_drive_and_refuses_a_colon_in_a_name() {
        let w = Platform::Windows;
        let (start, parts) = components(br"C:\Users\d\T", w).unwrap();
        assert_eq!(start, Start::Prefix(b"C:".to_vec()));
        assert_eq!(parts, [&b"Users"[..], b"d", b"T"]);
        assert_eq!(components(b"m/T", w).unwrap().0, Start::Relative);
        assert_eq!(components(b"/srv", w).unwrap().0, Start::Root);
        for bad in [&b"C:x"[..], b"m/D:/x", b"m/f:stream", br"m\..\x"] {
            assert_eq!(components(bad, w), Err(ResolveError::BadPath), "{bad:?}");
        }
        // On Unix a colon is a name's.
        assert_eq!(
            components(b"m/D:/x", Platform::Unix).unwrap().1,
            [&b"m"[..], b"D:", b"x"]
        );
    }

    #[test]
    fn an_automatic_export_on_windows_is_on_a_plain_drive() {
        let w = Platform::Windows;
        for ok in [
            &br"C:\x"[..],
            b"c:/x",
            br"\\?\C:\x",
            b"rel/x",
            b"",
            br"\x",
            b"/",
        ] {
            assert!(auto_export_path_allowed(ok, w), "{ok:?}");
        }
        for bad in [
            &br"\\.\PhysicalDrive0"[..],
            br"\\?\GLOBALROOT\Device\x",
            br"\\server\share\x",
            br"\\?\UNC\server\share\x",
        ] {
            assert!(!auto_export_path_allowed(bad, w), "{bad:?}");
        }
        for any in [&b"/x"[..], br"\\server\share", b"rel"] {
            assert!(auto_export_path_allowed(any, Platform::Unix), "{any:?}");
        }
    }

    #[test]
    fn an_automatic_exports_canonical_root_is_on_a_plain_drive_on_windows() {
        let w = Platform::Windows;
        for ok in [&br"\\?\C:\x"[..], br"\\?\d:\x\y", br"C:\x"] {
            assert!(auto_export_root_allowed(ok, w), "{ok:?}");
        }
        for bad in [
            &br"\\?\UNC\server\share\x"[..],
            br"\\server\share\x",
            br"\\?\GLOBALROOT\Device\x",
            br"\\.\PhysicalDrive0",
            br"\x",
            b"rel",
        ] {
            assert!(!auto_export_root_allowed(bad, w), "{bad:?}");
        }
        for any in [&b"/x"[..], br"\\?\UNC\s\h", b"rel"] {
            assert!(auto_export_root_allowed(any, Platform::Unix), "{any:?}");
        }
    }

    /// The root a request path is joined below, on this system.
    #[test]
    fn a_request_path_joins_below_its_root() {
        let ex = BTreeMap::new();
        let abs = |p: &[u8]| resolve_path(p, None, &ex).unwrap().unwrap().0;
        if Platform::CURRENT == Platform::Windows {
            assert_eq!(abs(br"C:\a\b").as_os_str(), std::ffi::OsStr::new(r"C:\a\b"));
            assert_eq!(abs(b"c:/a/b").as_os_str(), std::ffi::OsStr::new(r"C:\a\b"));
            assert_eq!(abs(b"/a/b").as_os_str(), std::ffi::OsStr::new(r"\a\b"));
            assert_eq!(
                abs(br"\\srv\share\a").as_os_str(),
                std::ffi::OsStr::new(r"\\srv\share\a")
            );
        } else {
            assert_eq!(abs(b"/a//b/").as_os_str(), std::ffi::OsStr::new("/a/b"));
        }
    }
}
