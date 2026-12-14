//! The files the ssh install sends to the server: the program, and the
//! `fileset` program, the man pages and their HTML copies when there are
//! any, packed with the
//! installer script into one plain tar. The server unpacks it with `tar -xf`
//! and runs the script on `files/`, which has the release tarball's layout.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

use super::{installer, release};
use irsync_engine::platform::{symlink_path, Kind};

/// The three man pages, relative to a man directory.
const PAGES: [&str; 3] = ["man1/irsync.1", "man1/fileset.1", "man5/irsync.toml.5"];

/// The HTML copies of the man pages, relative to a `doc` directory.
const DOCS: [&str; 3] = ["irsync.1.html", "fileset.1.html", "irsync.toml.5.html"];

/// What the staged files hold besides `irsync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contents {
    pub fileset: bool,
    pub man: bool,
    pub html: bool,
}

/// The files to install, in the tarball's layout, at `files()`.
#[derive(Debug)]
pub struct Staged {
    /// Holds `files`, a directory or a link to one.
    root: tempfile::TempDir,
    /// Keeps a downloaded release alive while `files` links to it.
    _release: Option<release::Fetched>,
}

impl Staged {
    /// The files of a downloaded release: only the eight known names, each
    /// checked to be a regular file under real directories. A symlink on
    /// any of those paths is an error, never skipped, so a release cannot
    /// make the client send some other file. Anything else in the release
    /// is left out.
    pub fn from_release(fetched: release::Fetched) -> Result<Staged> {
        let root = temp_root()?;
        let files = root.path().join("files");
        std::fs::create_dir(&files).context("cannot make the staging directory")?;
        let base = fetched.dir();
        let top = std::fs::symlink_metadata(base)
            .with_context(|| format!("cannot read {}", base.display()))?;
        if !top.is_dir() {
            bail!("the release holds its top directory as something other than a directory (a symlink?)");
        }
        if !release_member(base, "irsync")? {
            bail!("the release does not hold irsync");
        }
        link(&base.join("irsync"), &files.join("irsync"))?;
        if release_member(base, "fileset")? {
            link(&base.join("fileset"), &files.join("fileset"))?;
        }
        stage_release_set(base, &files, "man", &PAGES)?;
        stage_release_set(base, &files, "doc", &DOCS)?;
        Ok(Staged {
            root,
            _release: Some(fetched),
        })
    }

    /// This machine's files: `exe` as `irsync`; `fileset` beside it if a
    /// regular file; the three man pages from `<exe dir>/man`, else
    /// `<exe dir>/../share/man`, all three or none; their HTML copies from
    /// where `irsync man --html` looks (`local_doc_dirs`), the same way.
    /// Symlinks are followed on purpose: package managers use them, and the
    /// user ran this binary.
    pub fn from_local(exe: &Path) -> Result<Staged> {
        let exe =
            std::path::absolute(exe).with_context(|| format!("cannot find {}", exe.display()))?;
        let exe_dir = exe.parent().context("the program has no directory")?;
        let root = temp_root()?;
        let files = root.path().join("files");
        std::fs::create_dir(&files).context("cannot make the staging directory")?;
        link(&exe, &files.join("irsync"))?;
        let fileset = exe_dir.join("fileset");
        if std::fs::metadata(&fileset).is_ok_and(|m| m.is_file()) {
            link(&fileset, &files.join("fileset"))?;
        }
        let man = [exe_dir.join("man"), exe_dir.join("../share/man")];
        stage_local_set(&man, &files.join("man"), &PAGES)?;
        stage_local_set(&local_doc_dirs(exe_dir), &files.join("doc"), &DOCS)?;
        Ok(Staged {
            root,
            _release: None,
        })
    }

    fn files(&self) -> PathBuf {
        self.root.path().join("files")
    }

    pub fn contents(&self) -> Contents {
        let files = self.files();
        Contents {
            fileset: is_file(&files.join("fileset")),
            man: PAGES.iter().all(|p| is_file(&files.join("man").join(p))),
            html: DOCS.iter().all(|d| is_file(&files.join("doc").join(d))),
        }
    }

    /// A plain tar holding `files/…` (the staged files) and `installer.sh`.
    pub fn pack(&self) -> Result<Packed> {
        let script_dir = tempfile::Builder::new()
            .prefix("irsync-installer.")
            .tempdir()
            .context("cannot make a temporary directory for the installer")?;
        std::fs::write(script_dir.path().join("installer.sh"), installer::script())
            .context("cannot write the installer script")?;
        let out = tempfile::Builder::new()
            .prefix("irsync-payload.")
            .suffix(".tar")
            .tempfile()
            .context("cannot make a temporary file for the files to send")?;
        let mut tar = Command::new("tar");
        // No `._` entries for extended attributes on macOS.
        tar.env("COPYFILE_DISABLE", "1");
        // Extended attributes as records of their own: only where tar writes
        // them (macOS), as older tars refuse the flag.
        if irsync_engine::platform::tar_writes_xattrs() {
            tar.arg("--no-xattrs");
        }
        tar.arg("-chf")
            .arg(out.path())
            .arg("-C")
            .arg(self.root.path())
            .arg("files")
            .arg("-C")
            .arg(script_dir.path())
            .arg("installer.sh");
        let result = tar.output().context("cannot run tar to pack the files")?;
        if !result.status.success() {
            bail!(
                "cannot pack the files to send: tar failed: {}",
                String::from_utf8_lossy(&result.stderr).trim()
            );
        }
        let len = std::fs::metadata(out.path())
            .context("cannot read the packed files")?
            .len();
        Ok(Packed { file: out, len })
    }
}

/// The packed tar, in a temporary file removed on drop.
#[derive(Debug)]
pub struct Packed {
    file: tempfile::NamedTempFile,
    len: u64,
}

impl Packed {
    pub fn path(&self) -> &Path {
        self.file.path()
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Where the HTML copies may be for a program in `exe_dir`: in `doc`
/// beside it, else in `share/doc/irsync` beside its `bin`. The same
/// places, in the same order, as `irsync_man::html_candidates`.
fn local_doc_dirs(exe_dir: &Path) -> Vec<PathBuf> {
    let mut v = vec![exe_dir.join("doc")];
    if let Some(prefix) = exe_dir.parent() {
        v.push(prefix.join("share").join("doc").join("irsync"));
    }
    v
}

/// Stages `dir/<name>` of the release at `base` as `files/dir/<name>`
/// for every name, if the release has all of them; else none.
fn stage_release_set(base: &Path, files: &Path, dir: &str, names: &[&str]) -> Result<()> {
    let mut members = Vec::new();
    for name in names {
        let member = format!("{dir}/{name}");
        if release_member(base, &member)? {
            members.push(member);
        }
    }
    if members.len() == names.len() {
        for member in members {
            let to = files.join(&member);
            std::fs::create_dir_all(to.parent().unwrap())
                .context("cannot make the staging directory")?;
            link(&base.join(&member), &to)?;
        }
    }
    Ok(())
}

/// Stages every name from the first of `dirs` that has all of them, into
/// `to`; none if no directory has them all.
fn stage_local_set(dirs: &[PathBuf], to: &Path, names: &[&str]) -> Result<()> {
    let Some(from) = dirs
        .iter()
        .find(|d| names.iter().all(|n| is_file(&d.join(n))))
    else {
        return Ok(());
    };
    for name in names {
        let dest = to.join(name);
        std::fs::create_dir_all(dest.parent().unwrap())
            .context("cannot make the staging directory")?;
        link(&from.join(name), &dest)?;
    }
    Ok(())
}

fn temp_root() -> Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix("irsync-stage.")
        .tempdir()
        .context("cannot make a temporary directory for the files to send")
}

/// A regular file, or a link to one.
fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// Whether `rel` (like `man/man1/irsync.1`) is in the unpacked release at
/// `base`: `Ok(false)` if something on the way is absent. Errors if the
/// leaf is not a regular file with one link, or a directory on the way is
/// not a real directory (a symlink, say).
fn release_member(base: &Path, rel: &str) -> Result<bool> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut path = base.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        path.push(part);
        let meta = match irsync_engine::platform::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        let ok = if i + 1 == parts.len() {
            meta.kind == Kind::File
        } else {
            meta.kind == Kind::Dir
        };
        if !ok {
            let what = parts[..=i].join("/");
            bail!("the release holds {what} as something other than a regular file or directory (a symlink?)");
        }
        if i + 1 == parts.len() && meta.nlink != 1 {
            bail!("the release holds {rel} as a file with more than one name (a hard link)");
        }
    }
    Ok(true)
}

fn link(from: &Path, to: &Path) -> Result<()> {
    symlink_path(from, to).with_context(|| format!("cannot stage {}", from.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use irsync_engine::platform::mode_of;
    use irsync_engine::platform::set_mode_path_following;

    /// A directory with a small stand-in `irsync` (named `exe_name`).
    fn bin_dir(exe_name: &str) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join(exe_name);
        std::fs::write(&exe, b"fake irsync").unwrap();
        set_mode_path_following(&exe, 0o755).unwrap();
        (d, exe)
    }

    fn put_pages(man: &Path) {
        for p in PAGES {
            let f = man.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b".TH x 1\n").unwrap();
        }
    }

    fn put_docs(doc: &Path) {
        std::fs::create_dir_all(doc).unwrap();
        for d in DOCS {
            std::fs::write(doc.join(d), b"<html>").unwrap();
        }
    }

    /// The names in the packed tar, and the tar unpacked into a directory.
    fn unpack(staged: &Staged) -> (Vec<String>, tempfile::TempDir, Packed) {
        let packed = staged.pack().unwrap();
        let list = Command::new("tar")
            .arg("-tf")
            .arg(packed.path())
            .output()
            .unwrap();
        assert!(list.status.success());
        let mut names: Vec<String> = String::from_utf8(list.stdout)
            .unwrap()
            .lines()
            .map(|l| l.trim_end_matches('/').to_string())
            .collect();
        names.sort();
        let out = tempfile::tempdir().unwrap();
        let st = Command::new("tar")
            .arg("-xf")
            .arg(packed.path())
            .arg("-C")
            .arg(out.path())
            .status()
            .unwrap();
        assert!(st.success());
        (names, out, packed)
    }

    #[test]
    fn local_alone() {
        let (_d, exe) = bin_dir("irsync");
        let s = Staged::from_local(&exe).unwrap();
        assert_eq!(
            s.contents(),
            Contents {
                fileset: false,
                man: false,
                html: false
            }
        );
        let (names, _out, _p) = unpack(&s);
        assert_eq!(names, ["files", "files/irsync", "installer.sh"]);
    }

    #[test]
    fn local_with_fileset() {
        let (d, exe) = bin_dir("irsync");
        std::fs::write(d.path().join("fileset"), b"fake fileset").unwrap();
        let s = Staged::from_local(&exe).unwrap();
        assert_eq!(
            s.contents(),
            Contents {
                fileset: true,
                man: false,
                html: false
            }
        );
        let (names, out, _p) = unpack(&s);
        assert!(names.contains(&"files/fileset".to_string()), "{names:?}");
        assert_eq!(
            std::fs::read(out.path().join("files/fileset")).unwrap(),
            b"fake fileset"
        );
    }

    #[test]
    fn local_pages_beside() {
        let (d, exe) = bin_dir("irsync");
        put_pages(&d.path().join("man"));
        let s = Staged::from_local(&exe).unwrap();
        assert!(s.contents().man);
        let (names, _out, _p) = unpack(&s);
        for p in PAGES {
            assert!(names.contains(&format!("files/man/{p}")), "{names:?}");
        }
    }

    #[test]
    fn local_pages_in_share() {
        let top = tempfile::tempdir().unwrap();
        let bin = top.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let exe = bin.join("irsync");
        std::fs::write(&exe, b"fake irsync").unwrap();
        put_pages(&top.path().join("share/man"));
        let s = Staged::from_local(&exe).unwrap();
        assert!(s.contents().man);
        let (names, _out, _p) = unpack(&s);
        for p in PAGES {
            assert!(names.contains(&format!("files/man/{p}")), "{names:?}");
        }
    }

    #[test]
    fn local_two_pages_is_none() {
        let (d, exe) = bin_dir("irsync");
        let man = d.path().join("man");
        put_pages(&man);
        std::fs::remove_file(man.join(PAGES[2])).unwrap();
        let s = Staged::from_local(&exe).unwrap();
        assert!(!s.contents().man);
        let (names, _out, _p) = unpack(&s);
        assert!(!names.iter().any(|n| n.contains("man")), "{names:?}");
    }

    #[test]
    fn local_html_beside() {
        let (d, exe) = bin_dir("irsync");
        put_docs(&d.path().join("doc"));
        let s = Staged::from_local(&exe).unwrap();
        assert!(s.contents().html);
        assert!(!s.contents().man);
        let (names, _out, _p) = unpack(&s);
        for f in DOCS {
            assert!(names.contains(&format!("files/doc/{f}")), "{names:?}");
        }
    }

    #[test]
    fn local_html_in_share() {
        let top = tempfile::tempdir().unwrap();
        let bin = top.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let exe = bin.join("irsync");
        std::fs::write(&exe, b"fake irsync").unwrap();
        put_docs(&top.path().join("share/doc/irsync"));
        let s = Staged::from_local(&exe).unwrap();
        assert!(s.contents().html);
        let (names, out, _p) = unpack(&s);
        for f in DOCS {
            assert!(names.contains(&format!("files/doc/{f}")), "{names:?}");
        }
        assert_eq!(
            std::fs::read(out.path().join("files/doc").join(DOCS[0])).unwrap(),
            b"<html>"
        );
    }

    #[test]
    fn local_two_html_pages_is_none() {
        let (d, exe) = bin_dir("irsync");
        let doc = d.path().join("doc");
        put_docs(&doc);
        std::fs::remove_file(doc.join(DOCS[1])).unwrap();
        let s = Staged::from_local(&exe).unwrap();
        assert!(!s.contents().html);
        let (names, _out, _p) = unpack(&s);
        assert!(!names.iter().any(|n| n.contains("doc")), "{names:?}");
    }

    /// The HTML pages are sent from where `irsync man --html` finds them.
    #[test]
    fn local_html_places_are_those_of_irsync_man() {
        use clap::ValueEnum;
        let exe = Path::new("top/bin/irsync");
        let pages = irsync_man::Page::value_variants();
        assert_eq!(pages.len(), DOCS.len());
        for page in pages {
            let file = format!("{}.html", page.file_stem());
            assert!(DOCS.contains(&file.as_str()), "{file}");
            let ours: Vec<PathBuf> = local_doc_dirs(exe.parent().unwrap())
                .iter()
                .map(|d| d.join(&file))
                .collect();
            assert_eq!(ours, irsync_man::html_candidates(exe, *page), "{page:?}");
        }
    }

    #[test]
    fn exe_with_another_name() {
        let (_d, exe) = bin_dir("irsync-abc123");
        let s = Staged::from_local(&exe).unwrap();
        let (names, out, _p) = unpack(&s);
        assert!(names.contains(&"files/irsync".to_string()), "{names:?}");
        assert_eq!(
            std::fs::read(out.path().join("files/irsync")).unwrap(),
            b"fake irsync"
        );
    }

    #[test]
    fn packed_len_is_file_size() {
        let (_d, exe) = bin_dir("irsync");
        let p = Staged::from_local(&exe).unwrap().pack().unwrap();
        assert!(!p.is_empty());
        assert_eq!(p.len(), std::fs::metadata(p.path()).unwrap().len());
    }

    #[test]
    fn packed_irsync_is_the_file_not_a_link() {
        let (_d, exe) = bin_dir("irsync");
        let s = Staged::from_local(&exe).unwrap();
        let (_names, out, _p) = unpack(&s);
        let got = out.path().join("files/irsync");
        let meta = std::fs::symlink_metadata(&got).unwrap();
        assert!(meta.is_file(), "not a regular file");
        assert_eq!(std::fs::read(&got).unwrap(), b"fake irsync");
        // The exec bit: Unix only, as Windows has no modes.
        #[cfg(unix)]
        assert!(mode_of(&meta) & 0o111 != 0);
    }

    /// A release directory with a stand-in irsync, as `fetch` leaves it.
    fn release_dir() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("irsync-x");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("irsync"), b"r").unwrap();
        (tmp, dir)
    }

    fn staged_from(tmp: tempfile::TempDir, dir: &Path) -> Result<Staged> {
        Staged::from_release(release::Fetched::for_test(tmp, dir.to_path_buf()))
    }

    #[test]
    fn a_full_release_stages_all_eight() {
        let (tmp, dir) = release_dir();
        std::fs::write(dir.join("fileset"), b"f").unwrap();
        put_pages(&dir.join("man"));
        put_docs(&dir.join("doc"));
        let s = staged_from(tmp, &dir).unwrap();
        assert_eq!(
            s.contents(),
            Contents {
                fileset: true,
                man: true,
                html: true
            }
        );
        let (names, _out, _p) = unpack(&s);
        let mut want = vec!["files", "files/irsync", "files/fileset", "files/man"];
        want.extend(["files/man/man1", "files/man/man5", "installer.sh"]);
        for w in want {
            assert!(names.contains(&w.to_string()), "{w} missing in {names:?}");
        }
        for p in PAGES {
            assert!(names.contains(&format!("files/man/{p}")), "{names:?}");
        }
        for f in DOCS {
            assert!(names.contains(&format!("files/doc/{f}")), "{names:?}");
        }
    }

    #[test]
    fn a_release_with_two_html_pages_has_no_html() {
        let (tmp, dir) = release_dir();
        let doc = dir.join("doc");
        put_docs(&doc);
        std::fs::remove_file(doc.join(DOCS[2])).unwrap();
        let s = staged_from(tmp, &dir).unwrap();
        assert!(!s.contents().html);
        let (names, _out, _p) = unpack(&s);
        assert!(!names.iter().any(|n| n.contains("doc")), "{names:?}");
    }

    #[test]
    fn a_release_symlink_for_the_html_directory_or_a_page_is_an_error() {
        let (tmp, dir) = release_dir();
        let real = tmp.path().join("elsewhere");
        put_docs(&real);
        symlink_path(&real, dir.join("doc")).unwrap();
        let e = staged_from(tmp, &dir).unwrap_err().to_string();
        assert!(e.contains("doc"), "{e}");

        let (tmp, dir) = release_dir();
        let doc = dir.join("doc");
        put_docs(&doc);
        std::fs::remove_file(doc.join(DOCS[0])).unwrap();
        symlink_path("/etc/hosts", doc.join(DOCS[0])).unwrap();
        let e = staged_from(tmp, &dir).unwrap_err().to_string();
        assert!(e.contains(DOCS[0]), "{e}");
    }

    #[test]
    fn a_release_with_two_pages_has_no_man() {
        let (tmp, dir) = release_dir();
        let man = dir.join("man");
        put_pages(&man);
        std::fs::remove_file(man.join(PAGES[1])).unwrap();
        let s = staged_from(tmp, &dir).unwrap();
        assert!(!s.contents().man);
        let (names, _out, _p) = unpack(&s);
        assert!(!names.iter().any(|n| n.contains("man")), "{names:?}");
    }

    #[test]
    fn a_release_symlink_for_fileset_is_an_error() {
        let (tmp, dir) = release_dir();
        let secret = tmp.path().join("secret");
        std::fs::write(&secret, b"s").unwrap();
        symlink_path(&secret, dir.join("fileset")).unwrap();
        let e = staged_from(tmp, &dir).unwrap_err().to_string();
        assert!(e.contains("fileset"), "{e}");
    }

    #[test]
    fn a_release_symlink_for_a_man_directory_is_an_error() {
        for link_at in ["man", "man/man1"] {
            let (tmp, dir) = release_dir();
            let real = tmp.path().join("elsewhere");
            put_pages(&real);
            if link_at == "man" {
                symlink_path(&real, dir.join("man")).unwrap();
            } else {
                std::fs::create_dir(dir.join("man")).unwrap();
                symlink_path(real.join("man1"), dir.join("man/man1")).unwrap();
            }
            let e = staged_from(tmp, &dir).unwrap_err().to_string();
            assert!(e.contains(link_at), "{link_at}: {e}");
        }
    }

    #[test]
    fn a_release_whose_top_directory_is_a_symlink_is_an_error() {
        let (tmp, real) = release_dir();
        let dir = tmp.path().join("irsync-link");
        symlink_path(&real, &dir).unwrap();
        let e = staged_from(tmp, &dir).unwrap_err().to_string();
        assert!(e.contains("top directory"), "{e}");
    }

    #[test]
    fn a_release_symlink_for_a_page_is_an_error() {
        let (tmp, dir) = release_dir();
        let man = dir.join("man");
        put_pages(&man);
        std::fs::remove_file(man.join(PAGES[0])).unwrap();
        symlink_path("/etc/hosts", man.join(PAGES[0])).unwrap();
        let e = staged_from(tmp, &dir).unwrap_err().to_string();
        assert!(e.contains("irsync.1"), "{e}");
    }

    #[test]
    fn a_release_hard_link_for_fileset_is_an_error() {
        let (tmp, dir) = release_dir();
        let secret = tmp.path().join("secret");
        std::fs::write(&secret, b"s").unwrap();
        std::fs::hard_link(&secret, dir.join("fileset")).unwrap();
        let e = staged_from(tmp, &dir).unwrap_err().to_string();
        assert!(e.contains("fileset"), "{e}");
        assert!(e.contains("hard link"), "{e}");
    }

    /// On macOS, a staged file with an extended attribute; elsewhere, where
    /// `pack` passes no `--no-xattrs`, a plain one. The tar holds no
    /// attribute records.
    #[test]
    fn packed_tar_has_no_extended_attributes() {
        let (_d, exe) = bin_dir("irsync");
        if irsync_engine::platform::tar_writes_xattrs() {
            let set = Command::new("xattr")
                .args(["-w", "user.test", "1"])
                .arg(&exe)
                .status();
            assert!(set.is_ok_and(|s| s.success()), "xattr -w failed");
        }
        let p = Staged::from_local(&exe).unwrap().pack().unwrap();
        let raw = std::fs::read(p.path()).unwrap();
        for name in [&b"LIBARCHIVE.xattr"[..], b"SCHILY.xattr"] {
            assert!(
                !raw.windows(name.len()).any(|w| w == name),
                "{} in the tar",
                String::from_utf8_lossy(name)
            );
        }
    }

    #[test]
    fn extra_release_members_are_not_sent() {
        let (tmp, dir) = release_dir();
        std::fs::write(dir.join("evil"), b"x").unwrap();
        std::fs::create_dir(dir.join("extra")).unwrap();
        std::fs::write(dir.join("extra/more"), b"x").unwrap();
        std::fs::write(dir.join("README.md"), b"x").unwrap();
        let s = staged_from(tmp, &dir).unwrap();
        let (names, _out, _p) = unpack(&s);
        assert_eq!(names, ["files", "files/irsync", "installer.sh"]);
    }
}
