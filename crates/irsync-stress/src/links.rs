//! The kind of each symlink in the copy. On Windows a symlink is a file
//! link or a directory link, and the protocol does not carry which: irsync
//! makes a link of the kind its target has when the link is made (a file
//! link when the target is not there yet), looks again at the end of the
//! session, and fixes a link of the wrong kind on each later run
//! ("Windows" in `book/src/reference/limitations.md`).
//!
//! So after a sync every link must be a directory link exactly when its
//! target is a directory, read as irsync reads it, with one exception: a
//! link whose target changed kind during that sync may be left as it was,
//! for the next sync to fix. [`Before::survey`] records, before a sync,
//! what that needs; [`wrong_kinds`] checks after it.
//!
//! On Unix links have no kind: the survey records nothing and the check
//! finds nothing.

use std::path::Path;

use anyhow::Result;

/// What the copy held before a sync: its directories, and what each
/// link's target was.
#[derive(Debug, Default)]
pub struct Before {
    #[cfg(windows)]
    dirs: std::collections::BTreeSet<Vec<u8>>,
    /// Each link's target, and whether it named a directory then.
    #[cfg(windows)]
    links: std::collections::BTreeMap<Vec<u8>, (Vec<u8>, bool)>,
}

impl Before {
    /// Records the copy under `root` before a sync.
    #[cfg(windows)]
    pub fn survey(root: &Path) -> Result<Before> {
        use crate::snapshot::{walk_meta, EntryKind};
        let mut before = Before::default();
        for (rel, m) in walk_meta(root)? {
            match (m.kind, m.target) {
                (EntryKind::Dir, _) => {
                    before.dirs.insert(rel);
                }
                (EntryKind::Symlink, Some(target)) => {
                    let is_dir = windows::target_is_dir(root, &rel, &target);
                    before.links.insert(rel, (target, is_dir));
                }
                _ => {}
            }
        }
        Ok(before)
    }

    /// Records nothing: links have no kind here.
    #[cfg(unix)]
    pub fn survey(_root: &Path) -> Result<Before> {
        Ok(Before::default())
    }

    /// Whether `target`, of the link at `rel`, named a directory before
    /// the sync: as the survey found it for a link that was there with that
    /// target, else whether it named a directory of the copy then. `None`
    /// when the survey cannot tell (a new link to a path outside the copy,
    /// which a quiet sync does not change): such a link is held to its kind.
    #[cfg(windows)]
    fn target_was_dir(&self, root: &Path, rel: &[u8], target: &[u8]) -> Option<bool> {
        if let Some((t, is_dir)) = self.links.get(rel) {
            if t == target {
                return Some(*is_dir);
            }
        }
        let inside = windows::resolve(root, rel, target)?
            .strip_prefix(crate::sys::exact(root))
            .ok()?
            .components()
            .map(|c| crate::sys::os_bytes(c.as_os_str()))
            .collect::<Vec<_>>()
            .join(&b'/');
        Some(self.dirs.contains(&inside))
    }
}

/// The links under `root` of the wrong kind, each as one line naming the
/// link, its target and both kinds; empty when all are right. A link whose
/// target changed kind since `before` is not counted.
#[cfg(windows)]
pub fn wrong_kinds(root: &Path, before: &Before) -> Result<Vec<String>> {
    use crate::snapshot::{walk_meta, EntryKind};
    let mut wrong = Vec::new();
    for (rel, m) in walk_meta(root)? {
        let (EntryKind::Symlink, Some(target)) = (m.kind, m.target) else {
            continue;
        };
        let want_dir = windows::target_is_dir(root, &rel, &target);
        let is_dir_link = windows::is_dir_link(&crate::sys::rel_path(root, &rel))?;
        if is_dir_link == want_dir {
            continue;
        }
        if before
            .target_was_dir(root, &rel, &target)
            .is_some_and(|was_dir| was_dir != want_dir)
        {
            // Its target changed kind during the sync: the next one fixes it.
            continue;
        }
        let kind = |dir: bool| if dir { "directory" } else { "file" };
        wrong.push(format!(
            "{}: a {} link to {}, whose target is {}",
            String::from_utf8_lossy(&rel),
            kind(is_dir_link),
            String::from_utf8_lossy(&target),
            if want_dir {
                "a directory"
            } else {
                "not a directory"
            },
        ));
    }
    Ok(wrong)
}

/// Finds nothing: links have no kind here.
#[cfg(unix)]
pub fn wrong_kinds(_root: &Path, _before: &Before) -> Result<Vec<String>> {
    Ok(Vec::new())
}

/// Runs `wrong_kinds` and writes what it found to `report`, one line each;
/// writes no file when it found nothing.
pub fn check(root: &Path, before: &Before, report: &Path) -> Result<Vec<String>> {
    use anyhow::Context as _;
    let wrong = wrong_kinds(root, before)?;
    if !wrong.is_empty() {
        let mut text = wrong.join("\n");
        text.push('\n');
        std::fs::write(report, text).with_context(|| format!("writing {}", report.display()))?;
    }
    Ok(wrong)
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::fs::FileTypeExt;
    use std::path::{Component, Path, PathBuf};

    /// Where `target`, the target of the link at `rel` under `root`,
    /// leads, read as irsync reads it (`link_kind` in the receiver's
    /// planner, with `/` as `\`): a relative target from the link's
    /// directory, its `..` taking the name before it away; one rooted
    /// without a drive (`\x`) on the drive of `root`; an absolute one as it
    /// is, also in the long form (`\\?\C:\…`). `None` for a target irsync
    /// never looks at: one relative to a drive's current directory (`C:x`),
    /// a network or device path (`\\server`, `//x`, `\\?\UNC\…`, `\\.\…`,
    /// `\??\…`; `link_target_refused` in irsync), and one that is no name
    /// here.
    pub fn resolve(root: &Path, rel: &[u8], target: &[u8]) -> Option<PathBuf> {
        let target: Vec<u8> = target
            .iter()
            .map(|&b| if b == b'/' { b'\\' } else { b })
            .collect();
        let long_drive = target.len() >= 7
            && target.starts_with(b"\\\\?\\")
            && target[4].is_ascii_alphabetic()
            && target[5] == b':'
            && target[6] == b'\\';
        if (target.starts_with(b"\\\\") && !long_drive) || target.starts_with(b"\\??\\") {
            return None;
        }
        let target = ::filegen::platform::bytes_to_os(&target).ok()?;
        let target = Path::new(&target);
        let link = crate::sys::rel_path(root, rel);
        let mut named = link.parent()?.to_path_buf();
        match target.components().next() {
            Some(Component::Prefix(_)) if !target.has_root() => return None,
            Some(Component::Prefix(_)) => named = target.to_path_buf(),
            Some(Component::RootDir) => {
                let root = crate::sys::exact(root);
                let drive = root.components().next()?;
                named = Path::new(drive.as_os_str()).join(target);
            }
            _ => {
                for c in target.components() {
                    match c {
                        Component::ParentDir => {
                            named.pop();
                        }
                        Component::Normal(n) => named.push(n),
                        _ => {}
                    }
                }
            }
        }
        Some(crate::sys::exact(&named))
    }

    /// Whether the link's target is a directory now, following links on
    /// the way, as irsync looks; false for one it never looks at.
    pub fn target_is_dir(root: &Path, rel: &[u8], target: &[u8]) -> bool {
        resolve(root, rel, target).is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.is_dir()))
    }

    /// Whether the symlink at `path` is a directory link.
    pub fn is_dir_link(path: &Path) -> io::Result<bool> {
        Ok(std::fs::symlink_metadata(path)?
            .file_type()
            .is_symlink_dir())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs;
    use std::os::windows::fs::{symlink_dir, symlink_file};
    use std::path::Path;

    use super::*;

    /// Makes the links `make` asks for, or says why it cannot: `None` (with
    /// a `skipping:` line) where the user may not make symlinks, unless `CI`
    /// is set, where that fails the test.
    fn links(test: &str, make: impl FnOnce() -> std::io::Result<()>) -> Option<()> {
        match make() {
            Ok(()) => Some(()),
            Err(e) if std::env::var_os("CI").is_none() => {
                eprintln!("skipping: the symlinks of {test}: {e}");
                None
            }
            Err(e) => panic!("cannot make a symlink in CI: {e}"),
        }
    }

    fn wrong(root: &Path, before: &Before) -> Vec<String> {
        let mut w = wrong_kinds(root, before).unwrap();
        w.sort();
        w
    }

    #[test]
    fn each_link_must_have_its_targets_kind() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::create_dir_all(r.join("d")).unwrap();
        fs::create_dir_all(r.join("sub")).unwrap();
        fs::write(r.join("f"), b"x").unwrap();
        // `exact` gives the long form (`\\?\C:\…`), which a target keeps
        // when read back only past 260 characters.
        let long = crate::sys::exact(&r.join("deep").join("d".repeat(250)));
        fs::create_dir_all(&long).unwrap();
        let long = long.display().to_string();
        assert!(long.starts_with(r"\\?\") && long.len() > 260, "{long}");
        let Some(()) = links("each_link_must_have_its_targets_kind", || {
            symlink_dir("d", r.join("ld"))?;
            symlink_file("f", r.join("lf"))?;
            symlink_file("missing", r.join("lm"))?;
            // `..` takes the name before it away.
            symlink_dir("..\\d", r.join("sub").join("up"))?;
            // Never looked at: a file link, whatever is there.
            symlink_file("C:d", r.join("drive_relative"))?;
            symlink_file("\\\\server\\share", r.join("network"))?;
            symlink_file("\\\\?\\UNC\\server\\share", r.join("long_network"))?;
            // Absolute, to a directory.
            symlink_dir(crate::sys::exact(&r.join("d")), r.join("abs"))?;
            // Absolute and long, so it reads back in the long form.
            symlink_dir(&long, r.join("long_abs"))?;
            symlink_file(&long, r.join("long_abs_as_file"))?;
            // The wrong kinds.
            symlink_file("d", r.join("file_to_dir"))?;
            symlink_dir("f", r.join("dir_to_file"))
        }) else {
            return;
        };
        let before = Before::survey(r).unwrap();
        assert_eq!(
            wrong(r, &before),
            [
                "dir_to_file: a directory link to f, whose target is not a directory",
                "file_to_dir: a file link to d, whose target is a directory",
                format!("long_abs_as_file: a file link to {long}, whose target is a directory")
                    .as_str(),
            ]
        );
    }

    #[test]
    fn a_link_whose_target_changed_kind_waits_for_the_next_sync() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::write(r.join("t"), b"x").unwrap();
        fs::create_dir_all(r.join("was_dir")).unwrap();
        let Some(()) = links(
            "a_link_whose_target_changed_kind_waits_for_the_next_sync",
            || {
                symlink_file("t", r.join("old"))?;
                symlink_dir("was_dir", r.join("old_dir"))
            },
        ) else {
            return;
        };
        let before = Before::survey(r).unwrap();
        // The sync: `t` becomes a directory, `was_dir` a file, and a new
        // file link to the new directory appears, which irsync made before
        // the directory came.
        fs::remove_file(r.join("t")).unwrap();
        fs::create_dir(r.join("t")).unwrap();
        fs::remove_dir(r.join("was_dir")).unwrap();
        fs::write(r.join("was_dir"), b"x").unwrap();
        symlink_file("t", r.join("new")).unwrap();
        assert_eq!(wrong(r, &before), Vec::<String>::new());
        // The next sync changes nothing: now each must be right.
        let next = Before::survey(r).unwrap();
        assert_eq!(
            wrong(r, &next),
            [
                "new: a file link to t, whose target is a directory",
                "old: a file link to t, whose target is a directory",
                "old_dir: a directory link to was_dir, whose target is not a directory",
            ]
        );
    }

    #[test]
    fn check_writes_a_report_only_when_a_link_is_wrong() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("copy");
        fs::create_dir_all(r.join("d")).unwrap();
        let report = t.path().join("links.txt");
        let Some(()) = links("check_writes_a_report_only_when_a_link_is_wrong", || {
            symlink_dir("d", r.join("ok"))
        }) else {
            return;
        };
        let before = Before::survey(&r).unwrap();
        assert!(check(&r, &before, &report).unwrap().is_empty());
        assert!(!report.exists());
        symlink_file("d", r.join("bad")).unwrap();
        assert_eq!(check(&r, &before, &report).unwrap().len(), 1);
        assert_eq!(
            fs::read_to_string(&report).unwrap(),
            "bad: a file link to d, whose target is a directory\n"
        );
    }
}
