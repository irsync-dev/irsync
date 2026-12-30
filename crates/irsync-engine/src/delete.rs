//! The receiver's deletion pass (`--delete*`): removes destination paths the
//! source no longer has. It is the one operation that can destroy an
//! archive, so it is guarded:
//!
//! - it runs only when a delete mode was asked for (the planner collects no
//!   candidates otherwise);
//! - it refuses when either listing was incomplete, unless `ignore_errors`;
//! - it never follows symlinks: each path is removed by name through its
//!   parent directory, a [`Dir`](crate::platform::Dir) opened from the root
//!   without following any symlink and held across the check and the
//!   removal; a candidate whose parent is no longer a real directory is an
//!   error;
//! - directories are removed with `Dir::remove_dir` only, which fails
//!   unless the directory is empty, after their contents (deepest first); a
//!   directory that still holds something is an error for that path, never
//!   a recursive removal, except irsync's own leftover
//!   temporaries when they are all it holds (see `clear_temporaries`);
//! - where macOS keeps a file's extended attributes in a file beside it
//!   (`._NAME`), that one stays as long as `NAME` does, unless asked
//!   otherwise (see [`DeletePass::keep_side_files`]);
//! - where a volume lists a name in another Unicode form than it was made
//!   with, a path that is the source's in another form stays (see
//!   [`DeletePass::match_forms`]);
//! - it stops at `max_delete` (rsync exit code 25);
//! - on a dry run it only lists what it would delete.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use irsync_proto::v1::file_entry::Kind;

use crate::fs::names::form_key;
use crate::fs::paths::RelPath;
use crate::fs::safe::{open_dir_beneath, split_last};
use crate::fs::temp_name::is_temp_name;
use crate::options::DeleteMode;
use crate::platform::{cause, Cause, Create, Dir, Kind as FileKind, Open};
use crate::telemetry::meter::{Activity, Meter};

/// The deletion pass was not run because a listing was incomplete: a path
/// missing from the source listing may only be unreadable, not gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteRefused;

impl std::fmt::Display for DeleteRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "deletions skipped: a file listing was incomplete (--ignore-errors deletes anyway)",
        )
    }
}

impl std::error::Error for DeleteRefused {}

/// What a deletion pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteReport {
    /// Removed, in the order removed (deepest first).
    pub deleted: Vec<RelPath>,
    /// Dry run: what would have been removed, in the same order.
    pub would_delete: Vec<RelPath>,
    /// `max_delete` was reached with candidates left.
    pub stopped_at_max: bool,
    /// Paths that could not be removed.
    pub errors: Vec<(RelPath, String)>,
}

/// Collects deletion candidates while the planner walks the merged listings,
/// then removes them in one [`DeletePass::execute`].
pub struct DeletePass {
    mode: DeleteMode,
    max_delete: Option<u64>,
    delete_excluded: bool,
    dry_run: bool,
    ignore_errors: bool,
    /// Deletions an earlier connection of the same session already made
    /// (they count against `max_delete`).
    spent: u64,
    candidates: Vec<(RelPath, Kind)>,
    /// Directories that hold a protected (excluded) path: never removed.
    kept: HashSet<RelPath>,
    /// Paths kept whole, with everything below them (see
    /// [`DeletePass::protect_tree`]). Empty unless a new name that is the
    /// same to the directory put one there (see `Dir::folding`). Held as
    /// bytes, so that [`Self::in_kept_tree`] can look up each parent of a
    /// path without building a `RelPath` for it.
    trees: HashSet<Vec<u8>>,
    /// See [`DeletePass::keep_side_files`].
    keep_side_files: bool,
    /// See [`DeletePass::match_forms`]: the claimed paths, each as its
    /// [`form_key`]. `None` where a name is listed as it was made.
    claimed: Option<HashSet<Vec<u8>>>,
    /// Bumped per path handled (the session's inactivity watchdogs read it).
    activity: Arc<AtomicU64>,
    /// Told (handled, total) before the first candidate and after each one.
    progress: Option<DeleteProgress>,
    /// Times the removals.
    meter: Option<Arc<Meter>>,
}

impl std::fmt::Debug for DeletePass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeletePass")
            .field("mode", &self.mode)
            .field("max_delete", &self.max_delete)
            .field("dry_run", &self.dry_run)
            .field("candidates", &self.candidates.len())
            .finish_non_exhaustive()
    }
}

/// Told (done, total) per candidate handled; `total` is the candidate count.
pub type DeleteProgress = Arc<dyn Fn(u64, u64) + Send + Sync>;

impl DeletePass {
    pub fn new(
        mode: DeleteMode,
        max_delete: Option<u64>,
        delete_excluded: bool,
        dry_run: bool,
        ignore_errors: bool,
    ) -> DeletePass {
        DeletePass {
            mode,
            max_delete,
            delete_excluded,
            dry_run,
            ignore_errors,
            spent: 0,
            candidates: Vec::new(),
            kept: HashSet::new(),
            trees: HashSet::new(),
            keep_side_files: false,
            claimed: None,
            activity: Arc::default(),
            progress: None,
            meter: None,
        }
    }

    pub fn mode(&self) -> DeleteMode {
        self.mode
    }

    /// Whether destination paths the receiver's filters exclude are deleted too.
    pub fn delete_excluded(&self) -> bool {
        self.delete_excluded
    }

    /// Share the session's activity marker: a long pass counts as progress.
    pub(crate) fn set_activity(&mut self, activity: Arc<AtomicU64>) {
        self.activity = activity;
    }

    /// Time the removals into `m`.
    pub(crate) fn set_meter(&mut self, m: Arc<Meter>) {
        self.meter = Some(m);
    }

    /// Report (handled, total) per candidate; called from the blocking thread.
    pub fn set_progress(&mut self, p: DeleteProgress) {
        self.progress = Some(p);
    }

    /// Deletions already made by earlier connections of this session.
    pub(crate) fn set_spent(&mut self, n: u64) {
        self.spent = n;
    }

    /// A destination path the planner decided to delete
    /// ([`crate::plan::Decision::Delete`]).
    pub fn plan(&mut self, path: RelPath, kind: Kind) {
        if path.as_bytes().is_empty() {
            // Never the session root.
            return;
        }
        self.candidates.push((path, kind));
    }

    /// A destination path that must survive (excluded, without
    /// `delete_excluded`): its parent directories are not removed either.
    pub(crate) fn protect(&mut self, path: &RelPath) {
        let mut b = path.as_bytes();
        while let Some(i) = b.iter().rposition(|&c| c == b'/') {
            b = &b[..i];
            let Ok(p) = RelPath::new(b) else { break };
            // Already kept: so are its parents.
            if !self.kept.insert(p) {
                break;
            }
        }
    }

    /// A destination path that must survive this pass whole: the path
    /// itself, everything below it and the directories above it. A new
    /// name that is refused because the directory takes it for this one
    /// protects it so: the destination keeps what it has of that entry
    /// instead of losing both names. Holds whatever the delete mode and
    /// `delete_excluded`.
    pub fn protect_tree(&mut self, path: &RelPath) {
        self.protect(path);
        self.trees.insert(path.as_bytes().to_vec());
    }

    /// Whether `path` is, or lies below, a path given to [`Self::protect_tree`]:
    /// one lookup for the path and one per directory above it, however
    /// many trees there are (#398).
    fn in_kept_tree(&self, path: &RelPath) -> bool {
        let b = path.as_bytes();
        self.trees.contains(b)
            || b.iter()
                .enumerate()
                .any(|(i, &c)| c == b'/' && self.trees.contains(&b[..i]))
    }

    /// Keep each `._NAME` whose `NAME` is still there: the tree lies on a
    /// volume where macOS keeps extended attributes in such files
    /// ([`Volume::side_files`](crate::platform::Volume::side_files)), and
    /// `--delete-system-files` was not given. Off: they are deleted like any
    /// other file.
    pub fn keep_side_files(&mut self) {
        self.keep_side_files = true;
    }

    /// The volume may list a name in another Unicode form than it was made
    /// with ([`Volume::rewrites_forms`](crate::platform::Volume::rewrites_forms)):
    /// a candidate that is a path of the source in another form
    /// ([`Self::claim`]) is that entry, and stays.
    pub(crate) fn match_forms(&mut self) {
        self.claimed = Some(HashSet::new());
    }

    /// Notes `path` as the source's, where this side's listing does not
    /// have it as it is written there (see [`Self::match_forms`]).
    pub(crate) fn claim(&mut self, path: &RelPath) {
        // An ASCII path has one form.
        if let Some(claimed) = self.claimed.as_mut().filter(|_| !is_ascii(path)) {
            claimed.insert(form_key(path.as_bytes()));
        }
    }

    /// Takes the claimed paths out of `candidates`.
    fn without_claimed(&self, candidates: &mut Vec<(RelPath, Kind)>) {
        if let Some(claimed) = self.claimed.as_ref().filter(|c| !c.is_empty()) {
            candidates.retain(|(p, _)| is_ascii(p) || !claimed.contains(&form_key(p.as_bytes())));
        }
    }

    /// Whether a candidate may have waited for its other form to come by.
    pub(crate) fn waited_for_forms(&self) -> bool {
        self.claimed.is_some() && self.candidates.iter().any(|(p, _)| !is_ascii(p))
    }

    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    /// The last candidate in path order (candidates arrive in that order).
    pub(crate) fn last_candidate(&self) -> Option<&RelPath> {
        self.candidates.last().map(|(p, _)| p)
    }

    /// `--delete-during`: a pass over the candidates that are ready now that
    /// the merged listing has reached `current`: every candidate that is
    /// neither `current` nor an ancestor of it, since listings are in path
    /// order and nothing below those candidates can still come. A `._NAME`
    /// to be kept with its `NAME` also waits until the merge is past that,
    /// and it is known whether `NAME` goes. Where names change form
    /// ([`Self::match_forms`]), one that has several waits, with everything
    /// below it, until the merge has left its directory: the source's form
    /// may sort anywhere in that. The rest stay here. The new pass shares
    /// this one's settings and protected directories; `None` when nothing is
    /// ready.
    pub(crate) fn split_ready(&mut self, current: &RelPath) -> Option<DeletePass> {
        let under = |p: &RelPath| {
            let (c, p) = (current.as_bytes(), p.as_bytes());
            c.starts_with(p) && (c.len() == p.len() || p.is_empty() || c[p.len()] == b'/')
        };
        let keep = self.keep_side_files;
        let waits =
            |p: &RelPath| keep && side_file_of(p).is_some_and(|of| of >= *current || under(&of));
        let forms = self.claimed.is_some();
        // The last candidate that lies below no other, and whether it waits
        // for its other form. Below one that does not, nothing is the
        // source's.
        let mut top: Option<(RelPath, bool)> = None;
        let mut form_waits = |p: &RelPath| {
            if !forms {
                return false;
            }
            if let Some((t, w)) = &top {
                if p.as_bytes()
                    .strip_prefix(t.as_bytes())
                    .is_some_and(|rest| rest.starts_with(b"/"))
                {
                    return *w;
                }
            }
            let w = !is_ascii(p) && under(&p.parent());
            top = Some((p.clone(), w));
            w
        };
        let (mut ready, pending): (Vec<_>, Vec<_>) = std::mem::take(&mut self.candidates)
            .into_iter()
            .partition(|(p, _)| !form_waits(p) && !under(p) && !waits(p));
        self.candidates = pending;
        self.without_claimed(&mut ready);
        if ready.is_empty() {
            return None;
        }
        Some(DeletePass {
            mode: self.mode,
            max_delete: self.max_delete,
            delete_excluded: self.delete_excluded,
            dry_run: self.dry_run,
            ignore_errors: self.ignore_errors,
            spent: self.spent,
            candidates: ready,
            kept: self.kept.clone(),
            trees: self.trees.clone(),
            keep_side_files: self.keep_side_files,
            // Those claimed are out already.
            claimed: self.claimed.as_ref().map(|_| HashSet::new()),
            activity: self.activity.clone(),
            progress: self.progress.clone(),
            meter: self.meter.clone(),
        })
    }

    /// Runs the pass under `root` (blocking work off the async threads).
    /// Refuses when `listing_incomplete` unless `ignore_errors`.
    pub async fn execute(
        self,
        root: PathBuf,
        listing_incomplete: bool,
    ) -> Result<DeleteReport, DeleteRefused> {
        self.execute_below(root, RelPath::root(), listing_incomplete)
            .await
    }

    /// [`DeletePass::execute`] for a tree at `prefix` below `base`: every
    /// removal opens its directory from `base`, so no component of
    /// `prefix` is followed as a symlink either. A daemon's session root
    /// lies below its export, and the other side may have changed what is
    /// on the way since the session began.
    pub(crate) async fn execute_below(
        self,
        root: PathBuf,
        prefix: RelPath,
        listing_incomplete: bool,
    ) -> Result<DeleteReport, DeleteRefused> {
        if listing_incomplete && !self.ignore_errors {
            tracing::warn!(
                candidates = self.candidates.len(),
                "a listing is incomplete: skipping deletions"
            );
            return Err(DeleteRefused);
        }
        let res = tokio::task::spawn_blocking(move || self.run(&root, &prefix)).await;
        Ok(res.unwrap_or_else(|e| DeleteReport {
            errors: vec![(RelPath::root(), format!("deletion pass failed: {e}"))],
            ..DeleteReport::default()
        }))
    }

    fn run(mut self, root: &Path, prefix: &RelPath) -> DeleteReport {
        // Deepest first; among equals, reverse path order (children before
        // their directory however the names sort). A `._NAME` to be kept
        // with its `NAME` comes after its siblings: by then `NAME` is gone
        // if it was to go.
        let keep = self.keep_side_files;
        self.candidates.sort_by(|(a, _), (b, _)| {
            let depth = |p: &RelPath| p.components().count();
            let side = |p: &RelPath| keep && side_file_of(p).is_some();
            depth(b)
                .cmp(&depth(a))
                .then_with(|| side(a).cmp(&side(b)))
                .then_with(|| b.cmp(a))
        });
        // What a dry run would have removed, for the same question.
        let mut gone: HashSet<RelPath> = HashSet::new();
        let meter = self.meter.clone();
        let _timed = meter.as_deref().map(|m| m.start(Activity::Delete));
        let mut rep = DeleteReport::default();
        let mut count = self.spent;
        let mut parent: ParentCache = None;
        let mut candidates = std::mem::take(&mut self.candidates);
        self.without_claimed(&mut candidates);
        let total = candidates.len() as u64;
        let report = |handled: u64| {
            if let Some(p) = &self.progress {
                p(handled, total);
            }
        };
        report(0);
        let mut handled = 0u64;
        'all: for (path, _) in candidates {
            self.activity.fetch_add(1, Ordering::Relaxed);
            'one: {
                if self.kept.contains(&path) {
                    tracing::info!(?path, "not deleting a directory that holds excluded files");
                    break 'one;
                }
                if !self.trees.is_empty() && self.in_kept_tree(&path) {
                    tracing::info!(
                        ?path,
                        "not deleting: its directory takes a new name for this one"
                    );
                    break 'one;
                }
                if let Some(of) = side_file_of(&path).filter(|_| keep) {
                    if !gone.contains(&of) && still_there(root, &below(prefix, &of), &mut parent) {
                        tracing::debug!(
                            ?path,
                            "not deleting: macOS keeps attributes of a file here"
                        );
                        break 'one;
                    }
                }
                if self.max_delete.is_some_and(|max| count >= max) {
                    rep.stopped_at_max = true;
                    break 'all;
                }
                if self.dry_run {
                    if keep {
                        gone.insert(path.clone());
                    }
                    rep.would_delete.push(path);
                    count += 1;
                    break 'one;
                }
                match remove_one(root, &below(prefix, &path), &mut parent) {
                    Ok(true) => {
                        tracing::info!(?path, "deleted");
                        rep.deleted.push(path);
                        count += 1;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!(?path, error = %e, "delete failed");
                        let msg = if crate::fs::transient::is_in_use(&e) {
                            e.to_string()
                        } else {
                            format!("delete: {e}")
                        };
                        rep.errors.push((path, msg));
                    }
                }
            }
            handled += 1;
            report(handled);
        }
        if rep.stopped_at_max {
            tracing::warn!(
                max = self.max_delete,
                "deletions stopped at the --max-delete limit"
            );
        }
        rep
    }
}

/// The parent directory last opened by [`remove_one`]: candidates come
/// deepest first in reverse path order, so siblings share it.
type ParentCache = Option<(RelPath, Dir)>;

fn is_ascii(path: &RelPath) -> bool {
    path.as_bytes().is_ascii()
}

/// The path whose extended attributes macOS would keep in `path`, by its
/// name: `a/NAME` for `a/._NAME`, and the root for `._.` in it (a volume's
/// top directory has no parent to hold its own). `None` for any other name.
fn side_file_of(path: &RelPath) -> Option<RelPath> {
    let b = path.as_bytes();
    let at = b.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
    match b[at..].strip_prefix(b"._")? {
        b"" => None,
        b"." => (at == 0).then(RelPath::root),
        name => RelPath::new(&[&b[..at], name].concat()).ok(),
    }
}

/// Whether something is at `path` below `root`, reached without following a
/// symlink. A question the system does not answer counts as yes: what
/// depends on it is then not deleted.
fn still_there(root: &Path, path: &RelPath, parent: &mut ParentCache) -> bool {
    let mut there = || -> io::Result<bool> {
        if path.as_bytes().is_empty() {
            return Ok(true);
        }
        let (dir, name) = split_last(path)?;
        let Some(fd) = parent_dir(root, dir, parent)? else {
            return Ok(false);
        };
        match fd.stat(&name) {
            Ok(_) => Ok(true),
            Err(e) if cause(&e) == Cause::NotThere => Ok(false),
            Err(e) => Err(e),
        }
    };
    there().unwrap_or(true)
}

/// The directory `dir` below `root`, opened without following a symlink
/// unless `parent` holds it already. `None` when it is gone.
fn parent_dir<'a>(
    root: &Path,
    dir: RelPath,
    parent: &'a mut ParentCache,
) -> io::Result<Option<&'a Dir>> {
    if parent.as_ref().is_none_or(|(p, _)| *p != dir) {
        *parent = None;
        match open_dir_beneath(root, &dir) {
            Ok(fd) => *parent = Some((dir, fd)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(parent.as_ref().map(|(_, fd)| fd))
}

/// Clears irsync's own temporaries (`.irsync.<name>.part` / `.tmp`, see
/// [`is_temp_name`]) from the directory `name` in `parent`, so that what an
/// interrupted sync left there does not keep a directory the source
/// removed. Only when they are all it holds and no writer holds one of its
/// `.part`s (each is locked while its writer runs): otherwise they stay,
/// and removing the directory fails as for any that is not empty. Their
/// progress records go at the next GC, which finds the parts missing.
fn clear_temporaries(parent: &Dir, name: &[u8]) -> io::Result<()> {
    // Not a directory we can open: removing it reports why.
    let Ok(dir) = parent.open_dir(name) else {
        return Ok(());
    };
    // In the order the directory gives them; reading stops at the first
    // name that is not a temporary, which keeps the directory.
    let (mut temps, mut only_temps) = (Vec::new(), true);
    dir.list_while(|n| {
        only_temps = is_temp_name(n);
        if only_temps {
            temps.push(n.to_vec());
        }
        only_temps
    })?;
    if !only_temps {
        return Ok(());
    }
    // Every `.part` locked before any goes: none is a running writer's.
    let read = Open {
        read: true,
        write: false,
        create: Create::No,
        truncate: false,
        nonblock: true,
        mode: 0,
    };
    let mut held = Vec::new();
    for t in temps.iter().filter(|t| t.ends_with(b".part")) {
        let file = match dir.open_file(t, read) {
            Ok(f) => f,
            // A symlink is no writer's: removed below, never followed.
            Err(e) if matches!(cause(&e), Cause::NotThere | Cause::LinkRefused) => continue,
            Err(e) => return Err(e),
        };
        match crate::platform::try_lock_file(&file) {
            Ok(()) => held.push(file),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    for t in &temps {
        match dir.remove_file(t) {
            Ok(()) => {}
            Err(e) if cause(&e) == Cause::NotThere => {}
            Err(e) => return Err(e),
        }
    }
    let shown = crate::platform::bytes_to_os(name).unwrap_or_default();
    tracing::debug!(dir = ?shown, n = temps.len(), "removed leftover temporaries");
    Ok(())
}

/// `path` below `prefix`.
fn below(prefix: &RelPath, path: &RelPath) -> RelPath {
    match (prefix.as_bytes(), path.as_bytes()) {
        ([], _) => path.clone(),
        (_, []) => prefix.clone(),
        (a, b) => {
            RelPath::new(&[a, b"/", b].concat()).expect("joining canonical paths stays canonical")
        }
    }
}

/// Removes one path relative to its parent directory, which is opened from
/// `root` component by component without following a symlink (see
/// [`open_dir_beneath`]) and held while the path is checked and removed: a
/// parent swapped for a symlink cannot redirect the removal outside the
/// tree. `Dir::remove_dir` for a directory (fails unless empty),
/// `Dir::remove_file` for anything else, symlinks included (never followed).
/// `Ok(false)` when it is already gone; a parent that is no longer a real
/// directory is an error.
fn remove_one(root: &Path, path: &RelPath, parent: &mut ParentCache) -> io::Result<bool> {
    let (dir, name) = split_last(path)?;
    let Some(fd) = parent_dir(root, dir, parent)? else {
        return Ok(false);
    };
    let st = match fd.stat(&name) {
        Ok(st) => st,
        Err(e) if cause(&e) == Cause::NotThere => return Ok(false),
        Err(e) => return Err(e),
    };
    // Another program holding it is waited out briefly (Windows).
    let removed = if st.kind == FileKind::Dir {
        clear_temporaries(fd, &name)?;
        crate::fs::transient::retry_in_use(|| fd.remove_dir(&name))
    } else {
        crate::fs::transient::retry_in_use(|| fd.remove_file(&name))
    };
    match removed {
        Ok(()) => Ok(true),
        Err(e) if cause(&e) == Cause::NotThere => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(s: &str) -> RelPath {
        RelPath::new(s.as_bytes()).unwrap()
    }

    #[test]
    fn a_kept_tree_holds_its_path_and_what_lies_below() {
        let mut p = pass(None, false, false);
        p.protect_tree(&rel("a/Foo"));
        p.protect_tree(&rel("b"));
        for kept in ["a/Foo", "a/Foo/x", "a/Foo/x/y", "b", "b/c"] {
            assert!(p.in_kept_tree(&rel(kept)), "{kept} not kept");
        }
        // Not the parents, and not names that only start with the same bytes.
        for gone in ["a", "a/Fo", "a/Foobar", "a/Foo.d/x", "bb", "c/b", "c/a/Foo"] {
            assert!(!p.in_kept_tree(&rel(gone)), "{gone} kept");
        }
    }

    fn pass(max: Option<u64>, dry_run: bool, ignore_errors: bool) -> DeletePass {
        DeletePass::new(DeleteMode::After, max, false, dry_run, ignore_errors)
    }

    fn tree() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("d/e")).unwrap();
        std::fs::write(t.path().join("d/e/f"), b"f").unwrap();
        std::fs::write(t.path().join("d/g"), b"g").unwrap();
        std::fs::write(t.path().join("h"), b"h").unwrap();
        t
    }

    fn plan_all(p: &mut DeletePass) {
        for (s, k) in [
            ("d", Kind::Directory),
            ("d/e", Kind::Directory),
            ("d/e/f", Kind::Regular),
            ("d/g", Kind::Regular),
            ("h", Kind::Regular),
        ] {
            p.plan(rel(s), k);
        }
    }

    #[tokio::test]
    async fn deletes_deepest_first() {
        let t = tree();
        let mut p = pass(None, false, false);
        plan_all(&mut p);
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        let order: Vec<&[u8]> = rep.deleted.iter().map(|p| p.as_bytes()).collect();
        assert_eq!(order, [&b"d/e/f"[..], b"d/g", b"d/e", b"h", b"d"]);
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 0);
    }

    /// A daemon's session root lies below its export. If a component of it
    /// is swapped for a link after the session began, the pass must not
    /// delete in the tree the link leads to.
    #[tokio::test]
    async fn a_session_root_swapped_for_a_link_is_not_deleted_through() {
        let (export, outside) = (tempfile::tempdir().unwrap(), tree());
        // The candidates were collected from the real session root `s`.
        std::fs::create_dir(export.path().join("s")).unwrap();
        let mut p = pass(None, false, false);
        plan_all(&mut p);
        std::fs::remove_dir(export.path().join("s")).unwrap();
        crate::platform::testutil::symlink(outside.path(), &export.path().join("s")).unwrap();

        let rep = p
            .execute_below(export.path().to_path_buf(), rel("s"), false)
            .await
            .unwrap();
        assert!(rep.deleted.is_empty(), "{:?}", rep.deleted);
        assert!(!rep.errors.is_empty());
        for kept in ["d/e/f", "d/g", "h"] {
            assert!(outside.path().join(kept).exists(), "{kept} was deleted");
        }

        // Below a real directory the same pass deletes.
        let export = tempfile::tempdir().unwrap();
        std::fs::create_dir(export.path().join("s")).unwrap();
        std::fs::create_dir_all(export.path().join("s/d/e")).unwrap();
        std::fs::write(export.path().join("s/d/e/f"), b"f").unwrap();
        std::fs::write(export.path().join("s/d/g"), b"g").unwrap();
        std::fs::write(export.path().join("s/h"), b"h").unwrap();
        let mut p = pass(None, false, false);
        plan_all(&mut p);
        let rep = p
            .execute_below(export.path().to_path_buf(), rel("s"), false)
            .await
            .unwrap();
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(rep.deleted.len(), 5);
        assert_eq!(
            std::fs::read_dir(export.path().join("s")).unwrap().count(),
            0
        );
    }

    #[tokio::test]
    async fn refuses_when_incomplete_unless_ignore_errors() {
        let t = tree();
        let mut p = pass(None, false, false);
        plan_all(&mut p);
        assert_eq!(
            p.execute(t.path().to_path_buf(), true).await,
            Err(DeleteRefused)
        );
        assert!(t.path().join("d/e/f").exists());
        let mut p = pass(None, false, true);
        plan_all(&mut p);
        let rep = p.execute(t.path().to_path_buf(), true).await.unwrap();
        assert_eq!(rep.deleted.len(), 5);
    }

    #[tokio::test]
    async fn dry_run_and_max_delete() {
        let t = tree();
        let mut p = pass(Some(2), true, false);
        plan_all(&mut p);
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert!(rep.deleted.is_empty());
        assert_eq!(rep.would_delete, [rel("d/e/f"), rel("d/g")]);
        assert!(rep.stopped_at_max);
        assert!(t.path().join("d/e/f").exists());

        let mut p = pass(Some(3), false, false);
        p.set_spent(1);
        plan_all(&mut p);
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert_eq!(rep.deleted, [rel("d/e/f"), rel("d/g")]);
        assert!(rep.stopped_at_max);
    }

    #[tokio::test]
    async fn symlinks_are_removed_not_followed() {
        let t = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("precious"), b"p").unwrap();
        crate::platform::testutil::symlink(outside.path(), &t.path().join("link")).unwrap();
        let mut p = pass(None, false, false);
        // Even a planned path through the link stays untouched.
        p.plan(rel("link/precious"), Kind::Regular);
        p.plan(rel("link"), Kind::Symlink);
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert_eq!(rep.deleted, [rel("link")]);
        assert!(outside.path().join("precious").exists());
        // The path under a parent that is no longer a directory is an
        // error, not a silent skip.
        assert_eq!(rep.errors.len(), 1, "{:?}", rep.errors);
        assert_eq!(rep.errors[0].0, rel("link/precious"));
    }

    /// An interrupted sync left a `.part` (and a `.tmp`) in a directory the
    /// source has since removed: they are irsync's own, so the directory
    /// goes with them.
    #[tokio::test]
    async fn a_directory_holding_only_leftover_temporaries_is_removed() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("d")).unwrap();
        std::fs::write(t.path().join("d/.irsync.f.part"), b"partial").unwrap();
        std::fs::write(t.path().join("d/.irsync.l.tmp"), b"").unwrap();
        let mut p = pass(None, false, false);
        p.plan(rel("d"), Kind::Directory);
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(rep.deleted, [rel("d")]);
        assert!(!t.path().join("d").exists());
    }

    /// A `.part` another writer holds, or anything besides irsync's
    /// temporaries, keeps the directory, and the temporaries in it.
    #[tokio::test]
    async fn temporaries_stay_when_the_directory_cannot_go() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("busy")).unwrap();
        std::fs::write(t.path().join("busy/.irsync.f.part"), b"partial").unwrap();
        let held = std::fs::File::open(t.path().join("busy/.irsync.f.part")).unwrap();
        crate::platform::try_lock_file(&held).unwrap();
        std::fs::create_dir(t.path().join("full")).unwrap();
        std::fs::write(t.path().join("full/.irsync.f.part"), b"partial").unwrap();
        std::fs::write(t.path().join("full/kept"), b"k").unwrap();
        let mut p = pass(None, false, false);
        p.plan(rel("busy"), Kind::Directory);
        p.plan(rel("full"), Kind::Directory);
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert!(rep.deleted.is_empty(), "{:?}", rep.deleted);
        assert_eq!(rep.errors.len(), 2, "{:?}", rep.errors);
        assert!(t.path().join("busy/.irsync.f.part").exists());
        assert!(t.path().join("full/.irsync.f.part").exists());
        drop(held);
    }

    #[tokio::test]
    async fn non_empty_directory_is_an_error_not_a_recursive_removal() {
        let t = tree();
        let mut p = pass(None, false, false);
        // `d/g` and `d/e/f` are not candidates: `d` cannot go.
        p.plan(rel("d"), Kind::Directory);
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert!(rep.deleted.is_empty());
        assert_eq!(rep.errors.len(), 1);
        assert_eq!(rep.errors[0].0, rel("d"));
        assert!(t.path().join("d/e/f").exists());
    }

    #[test]
    fn split_ready_takes_what_the_merge_has_left_behind() {
        // Candidates arrive in path order, so none is past the current path.
        let mut p = pass(None, false, false);
        for s in ["0_old", "a", "a/b", "a/b/x"] {
            p.plan(rel(s), Kind::Regular);
        }
        p.protect(&rel("a/b/keep"));
        // Inside a/b: only what is neither a/b/y nor above it.
        let ready = p.split_ready(&rel("a/b/y")).unwrap();
        let names = |p: &DeletePass| -> Vec<String> {
            p.candidates
                .iter()
                .map(|(p, _)| String::from_utf8_lossy(p.as_bytes()).into_owned())
                .collect()
        };
        assert_eq!(names(&ready), ["0_old", "a/b/x"]);
        assert!(
            ready.kept.contains(&rel("a/b")),
            "protection travels with the pass"
        );
        assert_eq!(names(&p), ["a", "a/b"]);
        // Nothing new is ready while still under a/b.
        assert!(p.split_ready(&rel("a/b/z")).is_none());
        // Leaving a/b for a/d: a/b itself, and a sibling seen since.
        p.plan(rel("a/c"), Kind::Regular);
        assert_eq!(names(&p.split_ready(&rel("a/d")).unwrap()), ["a/b", "a/c"]);
        // Leaving a: the rest, including the ancestor itself.
        p.plan(rel("a/old"), Kind::Regular);
        assert_eq!(names(&p.split_ready(&rel("b")).unwrap()), ["a", "a/old"]);
        assert!(p.is_empty());
        // A root-level directory waits while the merge is below it, and a name
        // that merely shares a prefix is not below it.
        p.plan(rel("z"), Kind::Directory);
        assert!(p.split_ready(&rel("z/x")).is_none());
        assert_eq!(names(&p.split_ready(&rel("zz")).unwrap()), ["z"]);
    }

    #[test]
    fn a_side_file_belongs_to_the_name_after_its_prefix() {
        let of = |s: &str| side_file_of(&rel(s)).map(|p| p.as_bytes().to_vec());
        assert_eq!(of("._x"), Some(b"x".to_vec()));
        assert_eq!(of("a/._x.y"), Some(b"a/x.y".to_vec()));
        // The root's own; below it a directory's lies beside it instead.
        assert_eq!(of("._."), Some(Vec::new()));
        assert_eq!(of("a/._."), None);
        for other in ["._", "a/._", ".x", "x", "x._y", "._a/x", "._.."] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    /// On a volume where macOS keeps attributes in `._NAME`, one whose
    /// `NAME` stays is kept, and one whose `NAME` is gone or goes is not.
    /// A dry run says the same. Without `keep_side_files` all go.
    #[tokio::test]
    async fn side_files_stay_with_their_file() {
        let mut names = vec![
            "._dir", "._gone", "._keep", "._orphan", "dir/._in", "old/._x", "old/x", "gone",
        ];
        // Windows drops the dot at the end of such a name.
        if cfg!(unix) {
            names.push("._.");
        }
        let names = &names[..];
        let run = |keep: bool, dry_run: bool| async move {
            let t = tempfile::tempdir().unwrap();
            for d in ["dir", "old"] {
                std::fs::create_dir(t.path().join(d)).unwrap();
            }
            for f in names.iter().chain(&["keep", "dir/in"]) {
                std::fs::write(t.path().join(f), b"x").unwrap();
            }
            let mut p = pass(None, dry_run, false);
            if keep {
                p.keep_side_files();
            }
            for f in names {
                p.plan(rel(f), Kind::Regular);
            }
            p.plan(rel("old"), Kind::Directory);
            let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
            assert!(rep.errors.is_empty(), "{:?}", rep.errors);
            let listed = if dry_run {
                rep.would_delete
            } else {
                rep.deleted
            };
            let mut v: Vec<String> = listed
                .iter()
                .map(|p| String::from_utf8_lossy(p.as_bytes()).into_owned())
                .collect();
            v.sort();
            assert_eq!(t.path().join("._keep").exists(), keep || dry_run);
            v
        };
        for dry_run in [false, true] {
            assert_eq!(
                run(true, dry_run).await,
                ["._gone", "._orphan", "gone", "old", "old/._x", "old/x"],
                "dry run: {dry_run}"
            );
            assert_eq!(run(false, dry_run).await.len(), names.len() + 1);
        }
    }

    /// `--delete-during`: a `._NAME` to be kept with its `NAME` waits until
    /// the merge has passed `NAME`, so both are in the same pass or `NAME`
    /// is known to stay.
    #[test]
    fn a_side_file_waits_for_its_file() {
        let mut p = pass(None, false, false);
        p.keep_side_files();
        p.plan(rel("._m"), Kind::Regular);
        assert!(p.split_ready(&rel("a/b")).is_none());
        // At `m` itself and below it, `m` may still turn out to go.
        assert!(p.split_ready(&rel("m")).is_none());
        assert!(p.split_ready(&rel("m/x")).is_none());
        assert_eq!(p.split_ready(&rel("n")).unwrap().candidates.len(), 1);
    }

    fn candidates(p: &DeletePass) -> Vec<&str> {
        let bytes = p.candidates.iter().map(|(p, _)| p.as_bytes());
        bytes.map(|b| std::str::from_utf8(b).unwrap()).collect()
    }

    /// Where names change form, a candidate that is the source's in another
    /// form stays, and what only the destination has goes, below an
    /// accented directory too.
    #[tokio::test]
    async fn a_claimed_path_stays_in_any_form() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("e\u{301}")).unwrap();
        for f in ["e\u{301}/kept", "e\u{301}/old", "o\u{301}"] {
            std::fs::write(t.path().join(f), b"x").unwrap();
        }
        let mut p = pass(None, false, false);
        p.match_forms();
        p.plan(rel("e\u{301}"), Kind::Directory);
        p.plan(rel("e\u{301}/kept"), Kind::Regular);
        p.plan(rel("e\u{301}/old"), Kind::Regular);
        p.plan(rel("o\u{301}"), Kind::Regular);
        p.claim(&rel("\u{e9}"));
        p.claim(&rel("\u{e9}/kept"));
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(rep.deleted, [rel("e\u{301}/old"), rel("o\u{301}")]);
        assert!(t.path().join("e\u{301}/kept").exists());
    }

    /// `--delete-during`: an accented candidate waits, with all below it,
    /// until the merge has left its directory, as the source's form may
    /// still come by. Others do not wait, nor does an accented one below a
    /// directory the source does not have.
    #[test]
    fn split_ready_waits_for_other_forms() {
        let mut p = pass(None, false, false);
        p.match_forms();
        for (path, kind) in [
            ("a/b", Kind::Directory),
            ("a/b/e\u{301}", Kind::Regular),
            ("a/e\u{301}", Kind::Directory),
            ("a/e\u{301}/x", Kind::Regular),
            ("a/f", Kind::Regular),
        ] {
            p.plan(rel(path), kind);
        }
        let ready = p.split_ready(&rel("a/z")).unwrap();
        assert_eq!(candidates(&ready), ["a/b", "a/b/e\u{301}", "a/f"]);
        assert!(p.split_ready(&rel("a/z/y")).is_none());
        p.claim(&rel("a/\u{e9}"));
        let ready = p.split_ready(&rel("b")).unwrap();
        assert!(ready.waited_for_forms());
        assert_eq!(candidates(&ready), ["a/e\u{301}/x"]);
        // At the top, until the listings end.
        p.plan(rel("e\u{301}"), Kind::Regular);
        assert!(p.split_ready(&rel("z")).is_none());
    }

    #[tokio::test]
    async fn protected_paths_keep_their_directories() {
        let t = tree();
        let mut p = pass(None, false, false);
        p.plan(rel("d"), Kind::Directory);
        p.plan(rel("d/e"), Kind::Directory);
        p.plan(rel("d/e/f"), Kind::Regular);
        p.protect(&rel("d/g"));
        let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(rep.deleted, [rel("d/e/f"), rel("d/e")]);
        assert!(t.path().join("d/g").exists());
    }

    /// A tree kept whole: the path, everything below it and the
    /// directories above it stay, in every pass split off for
    /// `--delete-during` too; a name that only starts the same goes.
    #[tokio::test]
    async fn a_protected_tree_keeps_itself_and_everything_below() {
        for mode in [DeleteMode::After, DeleteMode::During, DeleteMode::Before] {
            let t = tree();
            std::fs::write(t.path().join("d/ee"), b"ee").unwrap();
            let mut p = DeletePass::new(mode, None, true, false, false);
            plan_all(&mut p);
            p.plan(rel("d/ee"), Kind::Regular);
            p.protect_tree(&rel("d/e"));
            let p = if mode == DeleteMode::During {
                p.split_ready(&rel("z")).unwrap()
            } else {
                p
            };
            let rep = p.execute(t.path().to_path_buf(), false).await.unwrap();
            assert!(rep.errors.is_empty(), "{mode:?}: {:?}", rep.errors);
            let mut deleted = rep.deleted.clone();
            deleted.sort();
            assert_eq!(deleted, [rel("d/ee"), rel("d/g"), rel("h")], "{mode:?}");
            assert!(t.path().join("d/e/f").exists(), "{mode:?}");
        }
    }
}
