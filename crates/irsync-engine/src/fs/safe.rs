//! Symlink-safe file access: opening regular files without following a
//! final symlink, and resolving directories below a root component by
//! component without following any symlink on the way. Written once, on
//! [`Dir`], for every platform.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::fs::paths::RelPath;
use crate::platform::{self, Cause, Dir, Kind, Open, Stat};

/// Turns the error of an `O_NOFOLLOW` open of a symlink
/// ([`Cause::LinkRefused`]) into one that says so.
pub(crate) fn nofollow_error(e: io::Error, what: &Path) -> io::Error {
    if platform::cause(&e) == Cause::LinkRefused {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing to follow symlink {}", what.display()),
        )
    } else {
        e
    }
}

/// Fails unless the open file is a regular file.
pub(crate) fn require_regular(f: &File, what: &Path) -> io::Result<()> {
    require_regular_stat(f, what).map(drop)
}

/// [`require_regular`], returning the file's `fstat`.
fn require_regular_stat(f: &File, what: &Path) -> io::Result<Stat> {
    let st = platform::fstat(f)?;
    if st.kind != Kind::File {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", what.display()),
        ));
    }
    Ok(st)
}

/// Opens `path` read-only, refusing a symlink as the final component and
/// anything that is not a regular file (`O_NONBLOCK` so a FIFO planted
/// there cannot block the open; it has no effect on regular files), and
/// returns it with its `fstat`. A momentary descriptor shortage is waited
/// out (see [`super::transient`]).
pub fn open_regular_nofollow_stat(path: &Path) -> io::Result<(File, Stat)> {
    let f = super::transient::retry(|| platform::open_read_nofollow(path))
        .map_err(|e| nofollow_error(e, path))?;
    let st = require_regular_stat(&f, path)?;
    Ok((f, st))
}

/// Splits a non-root relative path into its parent and final name.
pub fn split_last(rel: &RelPath) -> io::Result<(RelPath, Vec<u8>)> {
    let b = rel.as_bytes();
    if b.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty relative path",
        ));
    }
    let (parent, name) = match b.iter().rposition(|&c| c == b'/') {
        Some(i) => (&b[..i], &b[i + 1..]),
        None => (&b[..0], b),
    };
    let parent = RelPath::new(parent)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path"))?;
    Ok((parent, name.to_vec()))
}

/// `e`, from opening a component on the way down, as the error that says
/// the way is refused (`message`) when the component is a symlink or not a
/// directory; any other error as it is.
fn refused(e: io::Error, message: impl FnOnce() -> String) -> io::Error {
    match platform::cause(&e) {
        Cause::LinkRefused | Cause::NotADirectory => {
            io::Error::new(io::ErrorKind::InvalidInput, message())
        }
        _ => e,
    }
}

/// The message of [`refused`] for the way to `dir`.
fn refused_in(dir: &RelPath) -> impl FnOnce() -> String + '_ {
    move || {
        format!(
            "{}: a path component is a symlink or not a directory",
            String::from_utf8_lossy(dir.as_bytes())
        )
    }
}

/// Opens the directory `root/dir`: `root` itself is opened normally (it
/// may be reached through symlinks the user chose), every component of
/// `dir` without following a link, so a symlink anywhere below `root` is
/// refused.
pub(crate) fn open_dir_beneath(root: &Path, dir: &RelPath) -> io::Result<Dir> {
    open_dir_beneath_with(root, dir, !tests_force_walk())
}

/// [`open_dir_beneath`]; with `fast`, a system that can (`openat2` on
/// Linux, `O_NOFOLLOW_ANY` on macOS) opens the whole way in one call,
/// otherwise every component is opened from the one above.
fn open_dir_beneath_with(root: &Path, dir: &RelPath, fast: bool) -> io::Result<Dir> {
    let _place = super::opens::enter();
    #[cfg(feature = "test-hooks")]
    WALKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut d = Dir::open_root(root)?;
    if dir.as_bytes().is_empty() {
        return Ok(d);
    }
    if fast {
        if let Some(r) = d.open_beneath(dir.as_bytes()) {
            return r.map_err(|e| refused(e, refused_in(dir)));
        }
    }
    for c in dir.components() {
        d = d.open_dir(c).map_err(|e| refused(e, refused_in(dir)))?;
    }
    Ok(d)
}

/// How many times a directory was opened below a root (by
/// [`open_dir_beneath`], fast or not), for tests that count opens.
#[cfg(feature = "test-hooks")]
static WALKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The value of the counter of walks.
#[cfg(feature = "test-hooks")]
pub fn walks() -> u64 {
    WALKS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    static FORCE_WALK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a test on this thread asks for the component walk.
fn tests_force_walk() -> bool {
    #[cfg(test)]
    return FORCE_WALK.with(|f| f.get());
    #[cfg(not(test))]
    false
}

/// The directories on the way to the entry a walk is at, held open.
///
/// A walk visits a tree in path order, so most entries share their
/// directory, or most of the way to it, with the one before. This keeps
/// the chain of directories from `base` down to the current one open,
/// each opened from its parent without following a symlink, and reopens
/// only what differs for the next entry.
pub struct DirStack {
    base: Dir,
    below: Vec<(Vec<u8>, Dir)>,
}

impl DirStack {
    /// `base` itself is opened by name (it may be reached through symlinks
    /// the user chose).
    pub fn new(base: &Path) -> io::Result<DirStack> {
        Ok(DirStack {
            base: Dir::open_root(base)?,
            below: Vec::new(),
        })
    }

    /// The directory `dir` below the base, with no symlink followed.
    pub fn dir(&mut self, dir: &RelPath) -> io::Result<&Dir> {
        let comps: Vec<&[u8]> = dir.components().collect();
        let keep = self
            .below
            .iter()
            .zip(&comps)
            .take_while(|((have, _), want)| have == *want)
            .count();
        self.below.truncate(keep);
        for c in &comps[keep..] {
            let parent = self.below.last().map_or(&self.base, |(_, d)| d);
            let d = parent.open_dir(c).map_err(|e| {
                refused(e, || {
                    "a path component is a symlink or not a directory".to_string()
                })
            })?;
            self.below.push((c.to_vec(), d));
        }
        Ok(self.below.last().map_or(&self.base, |(_, d)| d))
    }
}

/// Opens the directory that holds `base/rel` (see [`open_dir_beneath`]:
/// no symlink below `base` is followed) and gives `rel`'s final name.
///
/// A path checked once and used by name later can lead somewhere else by
/// then: whoever can change the tree, the other side of a second session
/// included, may have swapped a directory on the way for a symlink.
/// Everything a session does to a path from the other side therefore
/// starts here and goes on from the open directory.
pub(crate) fn open_parent_beneath(base: &Path, rel: &RelPath) -> io::Result<(Dir, Vec<u8>)> {
    let (parent, name) = split_last(rel)?;
    let dir = open_dir_beneath(base, &parent)?;
    Ok((dir, name))
}

/// Creates the directory `root/dir` and what is missing above it, without
/// following a symlink below `root`: a symlink where a directory should be
/// is an error, never a place to go on from. New directories get `mode`
/// (less the umask).
pub fn create_dir_all_beneath(root: &Path, dir: &RelPath, mode: u32) -> io::Result<Dir> {
    #[cfg(feature = "test-hooks")]
    WALKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut d = Dir::open_root(root)?;
    // Most of the time everything is there already: where one call opens
    // the whole way, try that first. Elsewhere the walk below finds it on
    // its own, so there is no first try that would walk twice.
    if !tests_force_walk() && !dir.as_bytes().is_empty() {
        match d.open_beneath(dir.as_bytes()) {
            Some(Err(e)) if platform::cause(&e) == Cause::NotThere => {}
            Some(r) => return r.map_err(|e| refused(e, refused_in(dir))),
            None => {}
        }
    }
    for c in dir.components() {
        let next = match d.open_dir(c) {
            Err(e) if platform::cause(&e) == Cause::NotThere => match d.create_dir(c, mode) {
                Ok(()) => d.open_dir(c),
                // Made by someone else meanwhile: fine, if it is a directory.
                Err(e) if platform::cause(&e) == Cause::AlreadyThere => d.open_dir(c),
                Err(e) => Err(e),
            },
            r => r,
        };
        d = next.map_err(|e| refused(e, refused_in(dir)))?;
    }
    Ok(d)
}

/// A place a session writes to: `rel` below `root`. `root` is a name this
/// side trusts (the export's directory, the user's destination); `rel`
/// comes from the other side. Every operation here opens `rel`'s directory
/// anew from `root` without following a symlink (see
/// [`open_parent_beneath`]) and works on the final name from that
/// directory, so a directory swapped for a symlink makes the operation
/// fail instead of leading it elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beneath {
    pub root: std::path::PathBuf,
    pub rel: RelPath,
}

impl Beneath {
    pub fn new(root: &Path, rel: RelPath) -> Beneath {
        Beneath {
            root: root.to_path_buf(),
            rel,
        }
    }

    /// The place as a path name, for messages and logs only.
    pub fn path(&self) -> std::path::PathBuf {
        if self.rel.as_bytes().is_empty() {
            self.root.clone()
        } else {
            self.root.join(self.rel.to_os())
        }
    }

    /// The directory that holds the place, and the place's name in it.
    pub fn parent(&self) -> io::Result<(Dir, Vec<u8>)> {
        open_parent_beneath(&self.root, &self.rel)
    }

    /// Makes the directory that holds the place, and what is missing
    /// above, the root included (a name this side trusts, made by name).
    pub(crate) fn make_parent(&self) -> io::Result<()> {
        let (dir, _) = split_last(&self.rel)?;
        let root = platform::native_path(&self.root)?;
        if !root.is_dir() {
            std::fs::create_dir_all(&root)?;
        }
        create_dir_all_beneath(&self.root, &dir, 0o777).map(drop)
    }

    /// `lstat` of the place.
    pub fn lstat(&self) -> io::Result<Stat> {
        let (dir, name) = self.parent()?;
        dir.stat(&name)
    }

    /// Opens the place as `how` says (never following a symlink there).
    pub fn open(&self, how: Open) -> io::Result<File> {
        let (dir, name) = self.parent()?;
        dir.open_file(&name, how)
            .map_err(|e| nofollow_error(e, &self.path()))
    }

    /// Removes the file at the place.
    pub fn unlink(&self) -> io::Result<()> {
        let (dir, name) = self.parent()?;
        dir.remove_file(&name)
    }

    /// Renames what is at the place to `to`.
    pub fn rename_to(&self, to: &Beneath) -> io::Result<()> {
        let (from_dir, from_name) = self.parent()?;
        let (to_dir, to_name) = to.parent()?;
        from_dir.rename(&from_name, &to_dir, &to_name)
    }

    /// The place with its directory opened now, once (one walk), for
    /// many operations to come.
    pub fn at(&self) -> io::Result<At> {
        let (dir, name) = self.parent()?;
        Ok(At {
            dir: Arc::new(dir),
            name,
            shown: self.path(),
        })
    }

    /// Whether `other` lies in the same directory as this place.
    pub fn shares_parent(&self, other: &Beneath) -> bool {
        let parent = |b: &Beneath| split_last(&b.rel).ok().map(|(p, _)| p);
        self.root == other.root && parent(self) == parent(other)
    }

    /// The place in the directory `held` already holds open: no walk.
    /// The caller makes sure it is this place's directory (see
    /// [`Beneath::shares_parent`]).
    pub fn at_in(&self, held: &At) -> io::Result<At> {
        let (_, name) = split_last(&self.rel)?;
        Ok(At {
            dir: held.dir.clone(),
            name,
            shown: self.path(),
        })
    }
}

/// A place whose directory is held open: a [`Beneath`] after its one
/// walk (see [`Beneath::at`]). Everything done here goes on from that
/// directory, by the final name, never following a symlink at it.
///
/// The directory is the one the walk reached without a symlink. Moved
/// elsewhere later, it is still the one worked in, so what is done here
/// stays in it; a symlink put at its old name is never followed.
#[derive(Debug, Clone)]
pub struct At {
    dir: Arc<Dir>,
    name: Vec<u8>,
    shown: PathBuf,
}

impl At {
    /// The place as it was named when its directory was opened, for
    /// messages and logs only.
    pub fn path(&self) -> &Path {
        &self.shown
    }

    /// `lstat` of the place.
    pub fn lstat(&self) -> io::Result<Stat> {
        self.dir.stat(&self.name)
    }

    /// Opens the place as `how` says (never following a symlink there).
    pub fn open(&self, how: Open) -> io::Result<File> {
        self.dir
            .open_file(&self.name, how)
            .map_err(|e| nofollow_error(e, &self.shown))
    }

    /// Removes the file at the place.
    pub fn unlink(&self) -> io::Result<()> {
        self.dir.remove_file(&self.name)
    }

    /// Renames what is at the place to `to`.
    pub fn rename_to(&self, to: &At) -> io::Result<()> {
        self.dir.rename(&self.name, &to.dir, &to.name)
    }
}

/// [`open_regular_nofollow_stat`] for `base/rel`, with no symlink followed in
/// any component of `rel` (see [`open_parent_beneath`]).
pub fn open_regular_beneath(base: &Path, rel: &RelPath) -> io::Result<File> {
    open_regular_beneath_stat(base, rel).map(|(f, _)| f)
}

/// [`open_regular_beneath`], also returning the open file's `fstat`.
pub fn open_regular_beneath_stat(base: &Path, rel: &RelPath) -> io::Result<(File, Stat)> {
    let what = base.join(rel.to_os());
    let how = Open {
        read: true,
        write: false,
        create: platform::Create::No,
        truncate: false,
        nonblock: true,
        mode: 0,
    };
    let f = super::transient::retry(|| {
        let (dir, name) = open_parent_beneath(base, rel)?;
        let _place = super::opens::enter();
        dir.open_file(&name, how)
    })
    .map_err(|e| nofollow_error(e, &what))?;
    let st = require_regular_stat(&f, &what)?;
    Ok((f, st))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testutil::symlink;
    use crate::platform::Create;

    /// Runs `f` with the component walk, then with the fast open.
    fn both_ways(f: fn()) {
        for walk in [true, false] {
            FORCE_WALK.with(|w| w.set(walk));
            f();
        }
        FORCE_WALK.with(|w| w.set(false));
    }

    fn rw(create: Create, mode: u32) -> Open {
        Open {
            read: true,
            write: true,
            create,
            truncate: false,
            nonblock: false,
            mode,
        }
    }

    #[test]
    fn open_regular_beneath_follows_no_symlink_on_the_way() {
        both_ways(open_regular_beneath_follows_no_symlink_on_the_way_body);
    }

    fn open_regular_beneath_follows_no_symlink_on_the_way_body() {
        let (d, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        std::fs::write(d.path().join("a/b/f"), b"inside").unwrap();
        std::fs::write(outside.path().join("f"), b"outside").unwrap();
        let rel = |p: &str| RelPath::new(p.as_bytes()).unwrap();
        let read = |r: &str| {
            use std::io::Read;
            let mut s = String::new();
            open_regular_beneath(d.path(), &rel(r)).map(|mut f| {
                f.read_to_string(&mut s).unwrap();
                s
            })
        };
        assert_eq!(read("a/b/f").unwrap(), "inside");
        // The directory is swapped for a link to one outside.
        std::fs::rename(d.path().join("a/b"), d.path().join("a/moved")).unwrap();
        symlink(outside.path(), &d.path().join("a/b")).unwrap();
        assert_eq!(
            std::fs::read(d.path().join("a/b/f")).unwrap(),
            b"outside",
            "by name, the path now leads outside"
        );
        let e = read("a/b/f").unwrap_err();
        assert!(e.to_string().contains("symlink"), "{e}");
        // A link as the final name, a directory, and the root are refused.
        symlink(&outside.path().join("f"), &d.path().join("l")).unwrap();
        assert!(read("l").unwrap_err().to_string().contains("symlink"));
        assert!(read("a").is_err());
        assert!(open_regular_beneath(d.path(), &RelPath::root()).is_err());
    }

    #[test]
    fn a_place_beneath_a_root_is_never_reached_through_a_symlink() {
        both_ways(a_place_beneath_a_root_is_never_reached_through_a_symlink_body);
    }

    fn a_place_beneath_a_root_is_never_reached_through_a_symlink_body() {
        let (d, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let rel = |p: &str| RelPath::new(p.as_bytes()).unwrap();
        let at = |p: &str| Beneath::new(d.path(), rel(p));
        let create = rw(Create::IfMissing, 0o600);

        // Missing directories are made; the file is created and renamed.
        at("a/b/part").make_parent().unwrap();
        at("a/b/part").open(create).unwrap();
        assert!(at("a/b/part").lstat().is_ok());
        at("a/b/part").rename_to(&at("a/f")).unwrap();
        assert!(d.path().join("a/f").is_file());
        at("a/f").unlink().unwrap();
        assert!(!d.path().join("a/f").exists());

        // `a/b` becomes a link out of the tree: nothing goes through it.
        std::fs::remove_dir(d.path().join("a/b")).unwrap();
        symlink(outside.path(), &d.path().join("a/b")).unwrap();
        std::fs::write(outside.path().join("victim"), b"keep").unwrap();
        assert!(at("a/b/part").open(create).is_err());
        assert!(at("a/b/new/part").make_parent().is_err());
        assert!(at("a/b/victim").lstat().is_err());
        assert!(at("a/b/victim").unlink().is_err());
        std::fs::write(d.path().join("a/src"), b"new").unwrap();
        assert!(at("a/src").rename_to(&at("a/b/victim")).is_err());
        assert!(at("a/b/victim").rename_to(&at("a/stolen")).is_err());
        let left: Vec<_> = std::fs::read_dir(outside.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["victim"]);
        assert_eq!(
            std::fs::read(outside.path().join("victim")).unwrap(),
            b"keep"
        );

        // A link as the final name is not opened either.
        symlink(&outside.path().join("victim"), &d.path().join("l")).unwrap();
        assert!(at("l").open(rw(Create::No, 0)).is_err());
    }

    #[test]
    fn open_regular_nofollow_stat_refuses_symlinks_and_non_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("f"), b"x").unwrap();
        symlink(&d.path().join("f"), &d.path().join("l")).unwrap();
        assert!(open_regular_nofollow_stat(&d.path().join("f")).is_ok());
        let e = open_regular_nofollow_stat(&d.path().join("l")).unwrap_err();
        assert!(e.to_string().contains("refusing to follow symlink"), "{e}");
        assert!(open_regular_nofollow_stat(d.path()).is_err());
    }

    #[test]
    fn open_dir_beneath_refuses_symlinked_components() {
        both_ways(open_dir_beneath_refuses_symlinked_components_body);
    }

    fn open_dir_beneath_refuses_symlinked_components_body() {
        let d = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        symlink(out.path(), &d.path().join("esc")).unwrap();
        let r = |s: &[u8]| RelPath::new(s).unwrap();
        assert!(open_dir_beneath(d.path(), &r(b"a/b")).is_ok());
        assert!(open_dir_beneath(d.path(), &RelPath::root()).is_ok());
        assert!(open_dir_beneath(d.path(), &r(b"esc")).is_err());
        assert!(open_dir_beneath(d.path(), &r(b"a/missing")).is_err());
        let (p, n) = split_last(&r(b"a/b/c")).unwrap();
        assert_eq!((p.as_bytes(), &n[..]), (&b"a/b"[..], &b"c"[..]));
        let (p, n) = split_last(&r(b"c")).unwrap();
        assert_eq!((p.as_bytes(), &n[..]), (&b""[..], &b"c"[..]));
    }

    /// The fast tests below compare the one-call open (`openat2` on Linux,
    /// `O_NOFOLLOW_ANY` on macOS) with the walk; this makes sure the fast
    /// side really is that call here, not the walk again.
    #[test]
    fn one_call_open_is_used_here() {
        if !platform::opens_beneath_in_one_call() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("a")).unwrap();
        let root = Dir::open_root(d.path()).unwrap();
        assert!(matches!(root.open_beneath(b"a"), Some(Ok(_))));
    }

    /// A way out of the root is refused like a symlink.
    #[test]
    fn one_call_open_refuses_a_way_out() {
        if !platform::opens_beneath_in_one_call() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("a")).unwrap();
        let root = Dir::open_root(&d.path().join("a")).unwrap();
        let e = root
            .open_beneath(b"../a")
            .expect("the one-call open is there")
            .unwrap_err();
        assert_eq!(platform::cause(&e), Cause::LinkRefused, "{e}");
    }

    fn rel(s: &str) -> RelPath {
        RelPath::new(s.as_bytes()).unwrap()
    }

    fn walk_and_fast(root: &Path, dir: &str) -> (io::Result<Dir>, io::Result<Dir>) {
        (
            open_dir_beneath_with(root, &rel(dir), false),
            open_dir_beneath_with(root, &rel(dir), true),
        )
    }

    #[test]
    fn fast_open_opens_nested() {
        if !platform::opens_beneath_in_one_call() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b/c")).unwrap();
        let got = open_dir_beneath_with(d.path(), &rel("a/b/c"), true).unwrap();
        let want = Dir::open_root(&d.path().join("a/b/c")).unwrap();
        let (g, w) = (got.stat_self().unwrap(), want.stat_self().unwrap());
        assert_eq!((g.dev, g.ino), (w.dev, w.ino));
        assert!(open_dir_beneath_with(d.path(), &RelPath::root(), true).is_ok());
    }

    #[test]
    fn fast_open_refuses_a_symlinked_component() {
        if !platform::opens_beneath_in_one_call() {
            return;
        }
        let (d, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(out.path().join("b")).unwrap();
        symlink(out.path(), &d.path().join("a")).unwrap();
        let (walk, fast) = walk_and_fast(d.path(), "a/b");
        let (walk, fast) = (walk.unwrap_err(), fast.unwrap_err());
        assert_eq!(fast.kind(), io::ErrorKind::InvalidInput, "{fast}");
        assert_eq!(fast.to_string(), walk.to_string());
        assert!(fast.to_string().contains("symlink"));
    }

    #[test]
    fn fast_open_refuses_a_final_symlink() {
        if !platform::opens_beneath_in_one_call() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a")).unwrap();
        symlink(&d.path().join("a"), &d.path().join("a/l")).unwrap();
        let (walk, fast) = walk_and_fast(d.path(), "a/l");
        let (walk, fast) = (walk.unwrap_err(), fast.unwrap_err());
        assert_eq!(fast.kind(), io::ErrorKind::InvalidInput, "{fast}");
        assert_eq!(fast.to_string(), walk.to_string());
    }

    #[test]
    fn fast_open_keeps_not_there_and_not_a_directory() {
        if !platform::opens_beneath_in_one_call() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a")).unwrap();
        std::fs::write(d.path().join("a/f"), b"x").unwrap();
        for (path, not_there) in [
            ("a/missing", true),
            ("a/missing/deeper", true),
            ("a/f", false),
            ("a/f/x", false),
        ] {
            let (walk, fast) = walk_and_fast(d.path(), path);
            let (walk, fast) = (walk.unwrap_err(), fast.unwrap_err());
            // A file on the way is the refusal, a missing name is not.
            assert_eq!(
                platform::cause(&fast) == Cause::NotThere,
                not_there,
                "{path}: {fast}"
            );
            assert_eq!(platform::cause(&walk), platform::cause(&fast), "{path}");
            assert_eq!(fast.to_string(), walk.to_string(), "{path}");
            if !not_there {
                assert!(fast.to_string().contains("symlink or not a directory"));
            }
        }
    }

    #[test]
    fn create_dir_all_beneath_fast_then_walk() {
        if !platform::opens_beneath_in_one_call() {
            return;
        }
        let (d, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        create_dir_all_beneath(d.path(), &rel("a/b/c"), 0o777).unwrap();
        assert!(d.path().join("a/b/c").is_dir());
        create_dir_all_beneath(d.path(), &rel("x/y"), 0o777).unwrap();
        assert!(d.path().join("x/y").is_dir());
        symlink(out.path(), &d.path().join("s")).unwrap();
        assert!(create_dir_all_beneath(d.path(), &rel("s"), 0o777).is_err());
        assert!(create_dir_all_beneath(d.path(), &rel("s/new"), 0o777).is_err());
        assert!(!out.path().join("new").exists());
    }

    /// A directory whose path below the root is longer than one call takes
    /// (4096 bytes on Linux, 1024 on macOS) is still made and opened: the
    /// one-call open gives way to the walk, which has no limit on the
    /// whole path. The one-call open stays in use for the paths that fit.
    #[cfg(unix)]
    #[test]
    fn a_path_longer_than_one_call_takes_is_walked() {
        let d = tempfile::tempdir().unwrap();
        let name = "d".repeat(200);
        let deep = rel(&vec![name.as_str(); 25].join("/"));
        assert!(deep.as_bytes().len() > 4096);
        create_dir_all_beneath(d.path(), &deep, 0o777).unwrap();
        // Once more, now that all of it is there.
        create_dir_all_beneath(d.path(), &deep, 0o777).unwrap();
        let dir = open_dir_beneath(d.path(), &deep).unwrap();
        dir.create_dir(b"last", 0o777).unwrap();
        let (parent, last) = open_parent_beneath(d.path(), &deep.join(b"last").unwrap()).unwrap();
        assert_eq!(last, b"last");
        assert_eq!(parent.stat(b"last").unwrap().kind, platform::Kind::Dir);
        if platform::opens_beneath_in_one_call() {
            let root = Dir::open_root(d.path()).unwrap();
            assert!(matches!(root.open_beneath(name.as_bytes()), Some(Ok(_))));
        }
    }
}
