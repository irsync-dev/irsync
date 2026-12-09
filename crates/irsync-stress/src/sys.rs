//! The harness's calls that differ between Unix and Windows: stopping a
//! child, owners and modes, special files, and the errors that name a
//! missing directory. One implementation exists per build; the rest of the
//! crate calls these and names no platform API, except where a whole module
//! or test is Unix-only. File metadata and names go through
//! `filegen::platform`, so the harness reads a tree exactly as filegen does.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

use std::path::{Path, PathBuf};

/// The path below `root` of the stored, `/`-separated relative path `rel`,
/// one component at a time, below `root` in the form that takes each name
/// exactly (see [`exact`]). The harness's stored
/// paths come from its own walk or from filegen's, so they decode; a part
/// that does not (bytes that are not WTF-8 on Windows) is kept as lossy
/// text, which names no entry the walk found.
pub fn rel_path(root: &Path, rel: &[u8]) -> PathBuf {
    let mut p = exact(root);
    for part in rel.split(|&b| b == b'/') {
        match ::filegen::platform::bytes_to_os(part) {
            Ok(name) => p.push(name),
            Err(_) => p.push(String::from_utf8_lossy(part).as_ref()),
        }
    }
    p
}

/// The stored bytes of a name or path: its raw bytes on Unix, WTF-8 on
/// Windows.
pub fn os_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    ::filegen::platform::os_to_bytes(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_path_joins_each_component() {
        let root = exact(&std::env::temp_dir());
        assert_eq!(
            rel_path(&root, b"a/b/c"),
            root.join("a").join("b").join("c")
        );
        assert_eq!(rel_path(&root, b"x"), root.join("x"));
    }

    /// A name that ends in a dot or a space is a name of its own on Windows
    /// only in the extended form; the harness reaches it by `rel_path`.
    #[test]
    fn rel_path_reaches_names_that_end_in_a_dot_or_space() {
        let t = tempfile::tempdir().unwrap();
        for name in ["dot.", "space "] {
            let p = rel_path(t.path(), name.as_bytes());
            std::fs::write(&p, name).unwrap();
            assert_eq!(std::fs::read_to_string(&p).unwrap(), name);
        }
        let mut names: Vec<_> = std::fs::read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["dot.", "space "]);
    }

    #[test]
    #[cfg(windows)]
    fn exact_writes_the_extended_form() {
        assert_eq!(exact(Path::new(r"C:\a\b")), Path::new(r"\\?\C:\a\b"));
        assert_eq!(
            exact(Path::new(r"\\srv\share\x")),
            Path::new(r"\\?\UNC\srv\share\x")
        );
        assert_eq!(exact(Path::new(r"\\?\C:\a")), Path::new(r"\\?\C:\a"));
    }
}
