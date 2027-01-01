//! The receiver's planner (rsync-generator style): merge-joins the sender's
//! listing with the local one and acts on every source path in order.
//! Directories, symlinks, specials and metadata-only changes are applied
//! here; regular files that need data are requested with `PlanItem` and
//! handed to the receiver's main loop.
//!
//! With a delete mode, destination-only paths become deletion candidates
//! (excluded ones only with `delete_excluded`; the receiver's own walk is
//! unfiltered, so its filters are applied here). `--delete-before` buffers the
//! merged listing until both listings have ended, has the main loop run the
//! deletion pass, and only then acts on the source paths. `--delete-during`
//! deletes as it goes: whenever the merge crosses a directory boundary, the
//! candidates it has left behind (neither the current path nor an ancestor
//! of it) are deleted in one pass before the planner goes on; what is still
//! above the current path waits for the final pass, which runs after the
//! transfers as for `--delete-after`. Either listing reports its gaps (a
//! directory it could not read, an entry it could not stat) in path order,
//! so a pass knows whether the listing it acts on is complete so far: a gap
//! stops every later pass unless `--ignore-errors`. On a dry run nothing is
//! created, changed or requested.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use irsync_proto::index::v1::SessionPlan;
use irsync_proto::v1::{
    file_entry::Kind, plan_item::Action, receiver_frame::Msg, FileEntry, Itemized,
};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tracing::Instrument;

use super::file_io::{index_old_file, OldFile};
use super::Done;
use crate::delete::DeletePass;
use crate::filter::Verdict;
use crate::fs::meta::{apply_metadata_at, create_special_at};
use crate::fs::paths::RelPath;
use crate::fs::safe::Beneath;
use crate::options::DeleteMode;
use crate::plan::{decide, itemize, merge_join, meta_differs, Decision, PathView, PlanOpts};
use crate::platform::{cause, Cause, Dir, Kind as FileKind, LinkKind};
use crate::session::control::{is_own_temp, Listed, ReceiverEv as Ev, ReceiverOut as Out};
use crate::session::engine::{blocking, Ctx};
use crate::side::Side;
use crate::telemetry::meter::Activity;
use crate::telemetry::PhaseKind;

/// A regular file the planner requested from the sender.
pub(in crate::session) struct Planned {
    pub file_id: u64,
    pub path: RelPath,
    /// The sender's listing entry (metadata applied at finalize).
    pub entry: FileEntry,
    pub action: Action,
    /// `APPEND`: the trusted prefix length.
    pub append_from: u64,
    /// The destination does not have it: placing it creates it.
    pub created: bool,
    pub deferred: Deferred,
    /// One of the session's in-flight slots, released when the file leaves
    /// the receiver (placed or failed).
    pub slot: OwnedSemaphorePermit,
}

/// What the planner started early or held back for a `DELTA` file; empty
/// for other actions and for files of a resumed plan.
#[derive(Default)]
pub(in crate::session) struct Deferred {
    /// Hashing of the old destination file, started at plan time so it
    /// runs alongside the sender's digest of the new one.
    pub prehash: Option<JoinHandle<Option<OldFile>>>,
    /// The itemize line, emitted by the receiver once the chunk list shows
    /// whether the content changed.
    pub itemize: Option<Itemize>,
}

/// A `DELTA` file's itemize line as planned (a transfer) and as it reads if
/// the content proves unchanged (attributes only; none if nothing differs).
pub(in crate::session) struct Itemize {
    pub planned: String,
    pub meta: Option<String>,
}

/// At most this many requested files are in flight (planned, not yet
/// acknowledged) per session; the planner waits for a slot before the next.
pub(in crate::session) const MAX_INFLIGHT: usize = 4096;

/// Descriptors a file in flight may hold: its `.part`, for a `DELTA` or
/// `APPEND` the old file, and the directory its writer holds, from the
/// writer's open to the file's placing: one, or with a partial dir two
/// (the `.part`'s and the destination's).
fn fds_per_inflight(partial_dir: bool) -> usize {
    if partial_dir {
        4
    } else {
        3
    }
}

/// Open files the in-flight window leaves to everything else: the
/// connection, the index and its journal, logs, hasher workers, local
/// chunk copies.
const NOFILE_RESERVE: usize = 256;

/// The in-flight window the process's soft open-file limit allows
/// ([`MAX_INFLIGHT`] at most, one at least), with or without a partial
/// dir (see [`fds_per_inflight`]).
fn inflight_for_limit(soft: u64, partial_dir: bool) -> usize {
    let spare = usize::try_from(soft)
        .unwrap_or(usize::MAX)
        .saturating_sub(NOFILE_RESERVE);
    (spare / fds_per_inflight(partial_dir)).clamp(1, MAX_INFLIGHT)
}

/// [`MAX_INFLIGHT`] (or a test's smaller cap), reduced to what the
/// open-file limit allows.
pub(super) fn inflight_cap(ctx: &Ctx) -> usize {
    #[cfg(feature = "test-hooks")]
    let cap = ctx.hooks.max_inflight.unwrap_or(MAX_INFLIGHT);
    #[cfg(not(feature = "test-hooks"))]
    let cap = {
        let _ = ctx;
        MAX_INFLIGHT
    };
    let partial_dir = ctx.opts.partial_dir.is_some();
    cap.min(inflight_for_limit(
        crate::platform::handle_limit(),
        partial_dir,
    ))
    .max(1)
}

/// A hard link (`-H`) the planner decided on: placed by the receiver after
/// every regular file, since its target may still be in flight.
pub(in crate::session) struct Linked {
    pub file_id: u64,
    pub path: RelPath,
    /// The sender's listing entry (kind `HARDLINK`, `link_target` = target).
    pub entry: FileEntry,
    pub target: RelPath,
    /// The destination does not have it: linking it creates it.
    pub created: bool,
}

pub(in crate::session) struct DirEntry {
    pub path: RelPath,
    pub entry: FileEntry,
    /// Created or metadata differs: apply even if no child changed.
    pub apply: bool,
}

#[derive(Default)]
pub(in crate::session) struct PlannerReport {
    pub skipped: u64,
    /// Of `skipped`, the files an earlier connection of this session
    /// placed: the metrics count those as transferred (#1203).
    pub skipped_before: u64,
    /// Source entries by kind (`--stats`).
    pub listed: crate::scan::ListStats,
    /// Items planned that did not exist at the destination.
    pub created: u64,
    pub errors: Vec<(RelPath, String)>,
    /// Source directories in path order (applied in reverse at the end).
    pub dirs: Vec<DirEntry>,
    /// Directories whose contents this session changes (their mtime moves).
    pub touched: HashSet<RelPath>,
    /// The deletion candidates, for the receiver to delete after the
    /// transfers (`None` without a delete mode or once run before them).
    pub deletes: Option<DeletePass>,
    /// The highest file id the plan used (an earlier connection's included).
    pub max_id: u64,
    /// Source regular files planned under a verified parent: the only
    /// paths the sender's final re-check may plan again (`RecheckChanged`).
    pub regular: HashSet<RelPath>,
    /// `-H` with the final re-check (`--paranoid`): per target, the other
    /// names of its link group the destination already shared with it and
    /// kept. A target sent again by the re-check is placed as a new inode,
    /// so these are linked to it again (see `Receiver::on_replan`).
    pub kept_links: HashMap<RelPath, Vec<(RelPath, FileEntry)>>,
    /// FIFOs and device nodes `-D` asked for that this side cannot make
    /// (see `Families::specials`): skipped, and counted in one warning.
    pub skipped_specials: u64,
    /// Where links have a kind (see `Families::link_kinds`): the links
    /// this session made as file links, their target not there yet or not
    /// a directory then. Each is looked at once more at the end of the
    /// session, when its target may have arrived or become a directory.
    pub relink: Vec<(RelPath, FileEntry)>,
}

/// What an earlier connection of a resumed session already planned: its file
/// ids are kept (so acknowledgements stay meaningful) and files it placed
/// are not requested again.
#[derive(Default)]
pub(super) struct Prior {
    /// Planned path -> (file id, placed).
    by_path: HashMap<RelPath, (u64, bool)>,
    /// The highest file id used so far.
    max_id: u64,
    /// Bytes of the files an earlier connection placed.
    placed_bytes: u64,
}

impl Prior {
    pub fn new(plan: &SessionPlan, is_done: impl Fn(u64) -> bool) -> Prior {
        let mut p = Prior::default();
        for e in &plan.entries {
            if let Ok(path) = RelPath::new(&e.path) {
                let done = is_done(e.file_id);
                if done {
                    let size = e.entry.as_ref().map_or(0, |f| f.size);
                    p.placed_bytes = p.placed_bytes.saturating_add(size);
                }
                p.by_path.insert(path, (e.file_id, done));
            }
            p.max_id = p.max_id.max(e.file_id);
        }
        p
    }

    /// Bytes of the files an earlier connection placed: the planner
    /// reports none of them as skipped (see [`Event::PlacedBefore`]).
    ///
    /// [`Event::PlacedBefore`]: crate::session::Event::PlacedBefore
    pub fn placed_bytes(&self) -> u64 {
        self.placed_bytes
    }
}

pub(super) fn parent_of(p: &RelPath) -> RelPath {
    let b = p.as_bytes();
    match b.iter().rposition(|&c| c == b'/') {
        Some(i) => RelPath::new(&b[..i]).unwrap_or_default(),
        None => RelPath::root(),
    }
}

/// Whether a destination entry is a regular file with other names, which a
/// change in place would reach too.
fn shares_inode(d: &PathView) -> bool {
    d.entry.kind() == Kind::Regular && d.entry.nlink > 1
}

/// Creates the entry at `at` from `make`, applies metadata, then renames it
/// into place. `make` gets the entry's directory, opened without following
/// a symlink below the root, and a temporary name in it:
/// `.irsync.<name>.tmp` (shortened to fit `NAME_MAX` when needed). Every
/// step works from that one descriptor.
pub(super) fn place_via_temp(
    at: &Beneath,
    make: impl FnOnce(&Dir, &[u8]) -> io::Result<()>,
    entry: &FileEntry,
    apply: &crate::fs::meta::ApplyOpts,
) -> io::Result<()> {
    let (dir, name) = at.parent()?;
    let tmp = crate::fs::temp_name::temp_name(&name, b".tmp");
    match dir.remove_file(&tmp) {
        Err(e) if cause(&e) != Cause::NotThere => return Err(e),
        _ => {}
    }
    let res = make(&dir, &tmp)
        .and_then(|()| apply_metadata_at(&dir, &tmp, entry, apply))
        .and_then(|()| crate::fs::transient::retry_in_use(|| dir.rename(&tmp, &dir, &name)));
    if res.is_err() {
        let _ = dir.remove_file(&tmp);
    }
    res
}

/// Where links have a kind (see `Families::link_kinds`): the kind a link
/// at `at` to `target` is made as now, that of what `target` names from
/// the link's directory, and whether it names anything. A target that
/// names nothing (yet) makes a file link.
///
/// Only a stat, by path, outside `Dir`, which may follow links on the
/// way: it learns whether a directory is there, and nothing is opened or
/// written. Some targets are never looked at, and count as naming
/// nothing (a file link, whose kind no later look changes): one this
/// system would read as a network or device path
/// ([`link_target_refused`]), one that is no name here, and one relative
/// to a drive (`C:x`), which Windows would read from that drive's current
/// directory, the process's, not anything of the link's; so is a relative
/// one with a drive in the middle (`a\C:\b`). A relative
/// target's `..` takes the name before it away, as Windows reads a link;
/// one rooted without a drive (`\x`) is read on the volume of the session
/// root, where the link is. On Windows `/` is read as `\`, as the link is
/// made, so `//?/C:/x` is the long form of `C:\x` there too. Which of
/// these a target is comes from the one place that sorts it,
/// [`link_target::kind`](crate::platform::link_target::kind).
///
/// [`link_target_refused`]: crate::fs::names::link_target_refused
pub(super) fn link_kind(at: &Beneath, target: &[u8]) -> (LinkKind, bool) {
    use crate::platform::link_target::LinkTargetKind as TargetKind;
    use std::path::Component;
    let kind = crate::platform::link_target::kind(target, crate::platform::Platform::CURRENT);
    let has_prefix = |n: &std::ffi::OsStr| {
        matches!(Path::new(n).components().next(), Some(Component::Prefix(_)))
    };
    let not_looked_at = (LinkKind::File, false);
    if crate::fs::names::link_target_refused(target, crate::platform::Platform::CURRENT).is_some() {
        return not_looked_at;
    }
    let backslashed: Vec<u8>;
    let target = if crate::platform::Platform::CURRENT == crate::platform::Platform::Windows {
        backslashed = target
            .iter()
            .map(|&b| if b == b'/' { b'\\' } else { b })
            .collect();
        &backslashed[..]
    } else {
        target
    };
    let Ok(target) = crate::platform::bytes_to_os(target) else {
        return not_looked_at;
    };
    let target = Path::new(&target);
    let mut named = at.root.join(at.rel.parent().to_os());
    match kind {
        // Relative to a drive's current directory (`C:x`): not looked at.
        // The others were refused above.
        TargetKind::DriveRelative
        | TargetKind::Network
        | TargetKind::Device
        | TargetKind::Native => return not_looked_at,
        // Absolute: from where it says.
        TargetKind::DriveAbsolute | TargetKind::LongDrive => named = target.to_path_buf(),
        TargetKind::Rooted => {
            named = match at.root.components().next() {
                Some(Component::Prefix(p)) => Path::new(p.as_os_str()).join(target),
                _ => target.to_path_buf(),
            };
        }
        TargetKind::Relative => {
            for c in target.components() {
                match c {
                    Component::ParentDir => {
                        named.pop();
                    }
                    // A drive in the middle (`a\C:\b`) is no name:
                    // pushed, it would take the place of all before it.
                    Component::Normal(n) if Path::new(n).has_root() || has_prefix(n) => {
                        return not_looked_at
                    }
                    Component::Normal(n) => named.push(n),
                    // `.` reads from here.
                    _ => {}
                }
            }
        }
    }
    let named = crate::platform::native_path(&named).and_then(|p| std::fs::metadata(&*p));
    match named {
        Ok(m) if m.is_dir() => (LinkKind::Dir, true),
        Ok(_) => (LinkKind::File, true),
        Err(_) => (LinkKind::File, false),
    }
}

/// Applies `entry`'s metadata to what is at `at`, reached without
/// following a symlink below the root. The root itself goes by name.
pub(super) fn apply_metadata_beneath(
    at: &Beneath,
    entry: &FileEntry,
    apply: &crate::fs::meta::ApplyOpts,
) -> io::Result<()> {
    if at.rel.as_bytes().is_empty() {
        return crate::fs::meta::apply_metadata(&at.root, entry, apply);
    }
    let (dir, name) = at.parent()?;
    apply_metadata_at(&dir, &name, entry, apply)
}

/// Places `root/path` as a hard link to the regular file `root/target`
/// (`link`), or, without `-H` on this side, as an independent copy of it
/// with `entry`'s metadata. Both parents are resolved from `root` without
/// following any symlink, and every operation is relative to those
/// directory descriptors, so neither name can lead out of `root`. Whatever
/// is at `path` is replaced (never followed); a directory in the way is an
/// error.
pub(super) fn place_hardlink(
    root: &Path,
    target: &RelPath,
    path: &RelPath,
    link: bool,
    entry: &FileEntry,
    apply: &crate::fs::meta::ApplyOpts,
) -> io::Result<()> {
    use crate::fs::safe::{open_dir_beneath, split_last};
    use crate::platform::{Create, Open};

    let ctx = |what: &str, e: io::Error| io::Error::new(e.kind(), format!("{what}: {e}"));
    let (tdir, tname) = split_last(target)?;
    let (ldir, lname) = split_last(path)?;
    let tfd = open_dir_beneath(root, &tdir).map_err(|e| ctx("hard link target", e))?;
    let lfd = open_dir_beneath(root, &ldir)?;
    let tm = tfd.stat(&tname).map_err(|e| ctx("hard link target", e))?;
    if tm.kind != FileKind::File {
        return Err(io::Error::other("hard link target is not a regular file"));
    }
    let tmp = crate::fs::temp_name::temp_name(&lname, b".tmp");
    match lfd.remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if cause(&e) == Cause::NotThere => {}
        Err(e) => return Err(e),
    }
    let made = if link {
        if let Ok(m) = lfd.stat(&lname) {
            // Already linked (renaming a link over itself would leave the temp).
            if m.dev == tm.dev && m.ino == tm.ino {
                return Ok(());
            }
        }
        // The link shares the target's inode and with it the target's
        // metadata; no flags: a symlink at the target name is never followed.
        lfd.hard_link(&tmp, &tfd, &tname)
    } else {
        (|| {
            let read = Open {
                read: true,
                write: false,
                create: Create::No,
                truncate: false,
                nonblock: true,
                mode: 0,
            };
            let mut src = tfd.open_file(&tname, read)?;
            crate::fs::safe::require_regular(
                &src,
                Path::new(&crate::platform::bytes_to_os(&tname)?),
            )?;
            let new = Open {
                read: false,
                write: true,
                create: Create::New,
                truncate: false,
                nonblock: true,
                mode: 0o600,
            };
            let mut dst = lfd.open_file(&tmp, new)?;
            io::copy(&mut src, &mut dst)?;
            crate::fs::meta::apply_metadata_fd(&dst, entry, apply)
        })()
    };
    let res =
        made.and_then(|()| crate::fs::transient::retry_in_use(|| lfd.rename(&tmp, &lfd, &lname)));
    if res.is_err() {
        let _ = lfd.remove_file(&tmp);
    }
    res
}

/// Makes the place `at` a directory, replacing a non-directory in the
/// way. Its parent is reached without following a symlink below the root.
pub(super) fn mkdir_replacing(at: &Beneath) -> io::Result<()> {
    if at.rel.as_bytes().is_empty() {
        // The root: a name this side trusts, opened as written (see
        // `native_path`: on Windows no trailing dot or space is dropped).
        let root = crate::platform::native_path(&at.root)?;
        return match std::fs::symlink_metadata(&root) {
            Ok(m) if m.is_dir() => Ok(()),
            Ok(_) => {
                std::fs::remove_file(&root)?;
                std::fs::create_dir(&root)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(&root),
            Err(e) => Err(e),
        };
    }
    let (dir, name) = at.parent()?;
    let name = &name[..];
    let mkdir = || dir.create_dir(name, 0o777);
    match dir.stat(name) {
        Ok(st) if st.kind == FileKind::Dir => Ok(()),
        Ok(_) => {
            crate::fs::transient::retry_in_use(|| dir.remove_file(name))?;
            mkdir()
        }
        Err(e) if cause(&e) == Cause::NotThere => mkdir(),
        Err(e) => Err(e),
    }
}

/// The entries of a listing; a gap records its path in `gap` (the earliest
/// of either listing) and is otherwise skipped.
fn views(
    rx: mpsc::Receiver<Listed>,
    gap: Arc<Mutex<Option<RelPath>>>,
) -> impl futures_util::Stream<Item = PathView> + Send {
    futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|x| (x, rx)) })
        .filter_map(move |item| {
            let gap = gap.clone();
            async move {
                match item {
                    Listed::View(s) => Some(s),
                    Listed::Gap(path) => {
                        tracing::debug!(?path, "a listing has a gap: no deletions past it");
                        let mut first = gap.lock().unwrap_or_else(|e| e.into_inner());
                        if first.as_ref().is_none_or(|f| path < *f) {
                            *first = Some(path);
                        }
                        None
                    }
                }
            }
        })
}

/// Where directories take different names for one ([`Folding`]): the names
/// in each directory this pass creates a name in. A directory is asked how
/// it folds, and listed if it does, the first time a new name is to be made
/// in it, and its names are kept up to date with what the pass itself makes
/// (a name is added once it is made, or, for a file or hard link the
/// receiver places later, once it is requested) and deletes. Keyed by the
/// directory's path below the base (the index key's parent), as the names
/// are made there; within a directory by [`name_key`], so a check is one
/// lookup.
///
/// [`Folding`]: crate::platform::Folding
/// [`name_key`]: crate::fs::names::name_key
#[derive(Default)]
struct FoldedNames {
    dirs: HashMap<RelPath, DirNames>,
    /// On a volume that may list a name in another form than it was made
    /// with ([`Volume::rewrites_forms`]): the paths below the base that are
    /// the source's in this pass. Of the names already there only those not
    /// ASCII are noted: no other has a second form.
    ///
    /// [`Volume::rewrites_forms`]: crate::platform::Volume::rewrites_forms
    sources: HashSet<RelPath>,
    /// How many names [`FoldedNames::clashes`] compared, for its test.
    #[cfg(test)]
    compared: std::sync::atomic::AtomicUsize,
}

/// What [`FoldedNames`] knows of one directory.
struct DirNames {
    folding: crate::platform::Folding,
    /// Empty where nothing folds.
    by_key: HashMap<Vec<u8>, Vec<Vec<u8>>>,
}

impl FoldedNames {
    /// How `dir` folds names, if it is known.
    fn folding(&self, dir: &RelPath) -> Option<crate::platform::Folding> {
        self.dirs.get(dir).map(|d| d.folding)
    }

    /// Takes `names` as what `dir`, which folds as `folding` says, holds.
    fn insert_listing(
        &mut self,
        dir: RelPath,
        folding: crate::platform::Folding,
        names: Vec<Vec<u8>>,
    ) {
        let mut by_key: HashMap<Vec<u8>, Vec<Vec<u8>>> = HashMap::with_capacity(names.len());
        for n in names {
            by_key
                .entry(crate::fs::names::name_key(&n, folding))
                .or_default()
                .push(n);
        }
        self.dirs.insert(dir, DirNames { folding, by_key });
    }

    /// The other names in `dir` that it takes for `name`.
    fn clashes<'a>(&'a self, dir: &RelPath, name: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
        self.dirs
            .get(dir)
            .filter(|d| d.folding.any())
            .and_then(|d| {
                let same = d.by_key.get(&crate::fs::names::name_key(name, d.folding))?;
                Some((d.folding, same))
            })
            .into_iter()
            .flat_map(move |(folding, same)| {
                same.iter().map(Vec::as_slice).filter(move |n| {
                    #[cfg(test)]
                    self.compared
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    *n != name && crate::fs::names::same_name(n, name, folding)
                })
            })
    }

    /// Whether `dir`'s kept names hold `name` in this very spelling.
    fn holds(&self, dir: &RelPath, name: &[u8]) -> bool {
        self.dirs.get(dir).is_some_and(|d| {
            d.by_key
                .get(&crate::fs::names::name_key(name, d.folding))
                .is_some_and(|same| same.iter().any(|n| n == name))
        })
    }

    /// Notes `name` as made in `dir` (a directory already asked).
    fn made(&mut self, dir: &RelPath, name: &[u8]) {
        if let Some(d) = self.dirs.get_mut(dir).filter(|d| d.folding.any()) {
            let key = crate::fs::names::name_key(name, d.folding);
            let spellings = d.by_key.entry(key).or_default();
            if !spellings.iter().any(|n| n == name) {
                spellings.push(name.to_vec());
            }
        }
    }

    /// Notes the directory `name` as made in `dir`: where `dir` folds
    /// nothing, neither does a new directory in it, so it is not asked.
    fn made_dir(&mut self, dir: &RelPath, name: &[u8]) {
        if self.folding(dir).is_some_and(|f| !f.any()) {
            if let Ok(new) = dir.join(name) {
                self.insert_listing(new, crate::platform::Folding::default(), Vec::new());
            }
        }
    }

    /// The source's own name, handled earlier in this pass, that the
    /// directory takes for the one at `key` (below the base). Only for a
    /// directory already asked: before that no new name was made in it, nor
    /// one found there in another form.
    fn taken(&self, key: &RelPath) -> Option<Vec<u8>> {
        let (dir, name) = crate::fs::safe::split_last(key).ok()?;
        let other = self.clashes(&dir, &name).find(|other| {
            dir.join(other)
                .is_ok_and(|other| self.sources.contains(&other))
        });
        other.map(<[u8]>::to_vec)
    }

    /// Forgets the name at `key` (below the base): this session deleted it.
    fn deleted(&mut self, key: &RelPath) {
        if let Ok((dir, name)) = crate::fs::safe::split_last(key) {
            if let Some(d) = self.dirs.get_mut(&dir).filter(|d| d.folding.any()) {
                let key = crate::fs::names::name_key(&name, d.folding);
                if let Some(spellings) = d.by_key.get_mut(&key) {
                    spellings.retain(|n| *n != name);
                }
            }
        }
    }
}

/// A new name the planner checked against the names in its directory:
/// noted as made once it is ([`Planner::made`]).
struct NewName {
    dir: RelPath,
    name: Vec<u8>,
}

/// Why a new name is refused where names fold: the message, and the
/// existing name (a session path) it clashes with, if that is the reason.
struct NameRefusal {
    msg: String,
    existing: Option<RelPath>,
}

/// The refusal of `path`, a name its directory does not list but answers
/// to: a second name of `other` there (on Windows its 8.3 short name), or
/// of an entry that could not be told.
fn refused_alias(path: &RelPath, other: Option<&[u8]>) -> NameRefusal {
    let existing = other.and_then(|o| parent_of(path).join(o).ok());
    let shown = match (&existing, other) {
        (Some(p), _) => crate::fs::paths::escape_path(p.as_bytes()),
        (None, Some(o)) => crate::fs::paths::escape_path(o),
        (None, None) => "an entry already there".into(),
    };
    NameRefusal {
        msg: format!("is another name of {shown}"),
        existing,
    }
}

/// What answers to a name its directory does not list it under: `None`
/// when nothing answers, or the name is listed as it is. Else the listed
/// name of that entry, if one is found.
type Alias = Option<Option<Vec<u8>>>;

/// The [`Alias`] of `at`'s name in `at`'s directory, and that directory
/// held open, for the next name in it. `held` is that directory from the
/// name before, if the caller has it: the lookup then costs no walk from
/// the root, which is most of its cost in a deep tree (#1246).
///
/// A held directory that fails (removed meanwhile: Windows then refuses
/// everything through its handle) is opened anew from the root, as
/// without one. One swapped for another meanwhile still answers, for the
/// directory it was: the write to come opens its directory anew
/// ([`Beneath`]), so it stays below the root either way.
fn alias_of(at: &Beneath, held: Option<Dir>) -> io::Result<(Alias, Option<Dir>)> {
    if let Some(d) = held {
        let (_, name) = crate::fs::safe::split_last(&at.rel)?;
        if let Ok(alias) = alias_in(&d, &name) {
            return Ok((alias, Some(d)));
        }
    }
    let (d, name) = match at.parent() {
        Ok(p) => p,
        Err(e) if cause(&e) == Cause::NotThere => return Ok((None, None)),
        Err(e) => return Err(e),
    };
    let alias = alias_in(&d, &name)?;
    Ok((alias, Some(d)))
}

/// The [`Alias`] of `name` in the directory `d`.
fn alias_in(d: &Dir, name: &[u8]) -> io::Result<Alias> {
    let st = match d.stat(name) {
        Ok(st) => st,
        Err(e) if cause(&e) == Cause::NotThere => return Ok(None),
        Err(e) => return Err(e),
    };
    let listed = d.list()?;
    if listed.iter().any(|n| n == name) {
        return Ok(None);
    }
    let other = listed.into_iter().find(|n| {
        d.stat(n)
            .is_ok_and(|o| (o.dev, o.ino, o.kind) == (st.dev, st.ino, st.kind))
    });
    Ok(Some(other))
}

/// The refusal of `path`, whose directory takes its name for `other`.
fn refused_for(path: &RelPath, other: &[u8]) -> NameRefusal {
    let existing = parent_of(path).join(other).ok();
    let shown = existing
        .as_ref()
        .map(|p| crate::fs::paths::escape_path(p.as_bytes()))
        .unwrap_or_else(|| crate::fs::paths::escape_path(other));
    let b = path.as_bytes();
    let name = &b[b.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1)..];
    let what = if crate::fs::names::same_but_form(other, name) {
        "Unicode form"
    } else {
        "case"
    };
    NameRefusal {
        msg: format!("differs only by {what} from {shown}"),
        existing,
    }
}

struct Planner {
    ctx: Arc<Ctx>,
    out: Out,
    events: mpsc::UnboundedSender<Ev>,
    popts: PlanOpts,
    report: PlannerReport,
    ok_dirs: HashSet<RelPath>,
    /// Each directory that failed, with the one that failed first: itself,
    /// or the failed directory it lies below.
    failed_dirs: HashMap<RelPath, RelPath>,
    /// For each directory that failed on its own, how many entries below
    /// it were left out because of it.
    below_failed: BTreeMap<RelPath, u64>,
    next_id: u64,
    prior: Prior,
    deletes: Option<DeletePass>,
    /// Directories the receiver's filters exclude (so is everything below).
    excluded_dirs: HashSet<RelPath>,
    /// `-H`: the destination inode of each multiply-linked regular file
    /// this session leaves in place, so links to it already there are kept.
    kept_inodes: HashMap<RelPath, (u64, u64)>,
    /// Regular files this session placed or kept, each under a parent the
    /// planner verified: the only paths a hard link may point at.
    regular_ok: HashSet<RelPath>,
    /// Slots for files in flight (see [`MAX_INFLIGHT`]).
    inflight: Arc<Semaphore>,
    /// The names of the directories new names go into, where names fold.
    names: FoldedNames,
    /// Where a directory may answer to a name it does not list: the
    /// directory (a session path) the last new name was looked up in, held
    /// open for the next name in it ([`alias_of`]). Let go when the plan
    /// moves on to another directory and when it ends: on Windows an open
    /// directory stops another program from renaming one above it.
    alias_dir: Option<(RelPath, Dir)>,
    /// `Done::Planned` events still on their way (test hook, see
    /// `SideHooks::delay_planned`); all arrive before `PlannerFinished`.
    #[cfg(feature = "test-hooks")]
    delayed: Vec<tokio::task::JoinHandle<()>>,
}

impl Planner {
    /// Posts a `Done::Planned` to the main loop.
    fn post_planned(&mut self, ev: Ev) {
        #[cfg(feature = "test-hooks")]
        if let Some(d) = self.ctx.hooks.delay_planned {
            let events = self.events.clone();
            self.delayed.push(tokio::spawn(async move {
                tokio::time::sleep(d).await;
                let _ = events.send(ev);
            }));
            return;
        }
        let _ = self.events.send(ev);
    }

    fn error(&mut self, path: &RelPath, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::info!(?path, error = %msg, "receiver");
        self.ctx
            .bus
            .emit(crate::session::Event::Failed(path.clone(), msg.clone()));
        self.report.errors.push((path.clone(), msg));
    }

    /// A directory that failed on its own: nothing below it is made.
    fn fail_dir(&mut self, path: RelPath) {
        self.failed_dirs.insert(path.clone(), path);
    }

    /// One line per directory that failed with entries below it: how many
    /// were left out with it.
    fn report_below_failed(&mut self) {
        for (dir, n) in std::mem::take(&mut self.below_failed) {
            let msg = if n == 1 {
                "1 entry below it not created".to_string()
            } else {
                format!("{n} entries below it not created")
            };
            self.error(&dir, msg);
        }
    }

    /// A source file found up to date: counted, reported on the bus and
    /// added to the bytes the heartbeat tells the peer about. A file an
    /// earlier connection of this session placed is only counted: the
    /// connection's `PlacedBefore` already put its size in the percent.
    fn note_skipped(&mut self, path: &RelPath, size: u64) {
        self.report.skipped += 1;
        if matches!(self.prior.by_path.get(path), Some(&(_, true))) {
            self.report.skipped_before += 1;
            return;
        }
        self.ctx.busy.counts.skip();
        self.ctx
            .bus
            .emit(crate::session::Event::Skipped(path.clone(), size));
        self.ctx
            .busy
            .skipped_bytes
            .fetch_add(size, std::sync::atomic::Ordering::Relaxed);
    }

    /// A link a real run made: its `-i` code, to a daemon's client with the
    /// link's target (for its `-v` line) and on the local bus.
    async fn itemize_link(&self, path: &RelPath, code: String, target: Vec<u8>) {
        if self.ctx.opts.itemize && self.ctx.meter.side() == Side::Daemon {
            self.out
                .send_paced(Msg::Itemized(Itemized {
                    path: path.as_bytes().to_vec(),
                    code: code.clone(),
                    link_target: target.clone(),
                }))
                .await;
        }
        let bus = &self.ctx.bus;
        bus.emit(crate::session::Event::Itemized(path.clone(), code));
        bus.emit(crate::session::Event::Linked(path.clone(), target));
    }

    fn touch_parent(&mut self, path: &RelPath) {
        if !path.as_bytes().is_empty() {
            self.report.touched.insert(parent_of(path));
        }
    }

    async fn one(&mut self, path: RelPath, src: PathView, mut dst: Option<PathView>) {
        #[cfg(feature = "test-hooks")]
        if let Some(d) = self.ctx.hooks.slow_plan {
            tokio::time::sleep(d).await;
        }
        let meter = self.ctx.meter.clone();
        let planning = meter.start(Activity::Plan);
        if let Some((held, _)) = &self.alias_dir {
            if *held != parent_of(&path) {
                self.alias_dir = None;
            }
        }
        self.report.listed.count(&src.entry);
        self.ctx.busy.counts.list(&src.entry);
        let is_dir = src.entry.kind() == Kind::Directory;
        if is_own_temp(&path) {
            // Never a sender's real entry (listings leave them out): a peer
            // naming one tries to make us write through our own temp files.
            self.error(
                &path,
                "refusing a name reserved for irsync's temporary files",
            );
            if is_dir {
                self.fail_dir(path);
            }
            return;
        }
        // A name this system cannot hold fails its entry, before any join
        // or conversion: `a:b`, `a\b` on Windows; on macOS bytes that are
        // not UTF-8, in the name it gets here (a single file may get
        // another than it is sent under). Elsewhere every name passes.
        if let Some(why) = crate::fs::names::refused_path(&path, crate::platform::Platform::CURRENT)
            .or_else(|| crate::fs::names::not_text_here(&self.ctx.key(&path)))
        {
            self.error(&path, why);
            if is_dir {
                self.fail_dir(path);
            }
            return;
        }
        if self.ctx.system_keeps(&path) {
            // At the top of a volume the system keeps this name for itself,
            // and this side's walk leaves it out. A sender whose root is a
            // folder lists it like any other (a copy of a Windows drive
            // holds one), so it is no error: left out with all below it,
            // as the walk would. What is there stays as it is.
            tracing::debug!(?path, "left out: the system's own at the top of a volume");
            return;
        }
        if let Some(single) = &self.ctx.single {
            // The session is for one file, under one name. Anything else a
            // sender lists is refused: it would land next to that file, in
            // a directory the user never offered as a destination.
            // Nor is the one name ever a directory: a sender offers a
            // single file only for an entry that is not one.
            if !path.as_bytes().is_empty() && (path != single.wire || is_dir) {
                self.error(&path, "not the single file this session is for");
                if is_dir {
                    self.fail_dir(path);
                }
                return;
            }
        }
        if path.as_bytes().is_empty() {
            if !is_dir {
                self.error(&path, "source root is not a directory");
                self.fail_dir(path);
                return;
            }
            if self.ctx.single.is_some() {
                // The directory that holds a single file: never planned, so
                // its metadata is never applied.
                self.ok_dirs.insert(path);
                return;
            }
        } else {
            let parent = parent_of(&path);
            if let Some(first) = self.failed_dirs.get(&parent).cloned() {
                // Counted against the directory that failed first, which
                // says so once at the end: hundreds of lines for its
                // entries would bury its own error.
                *self.below_failed.entry(first.clone()).or_default() += 1;
                if is_dir {
                    self.failed_dirs.insert(path, first);
                }
                return;
            }
            if !self.ok_dirs.contains(&parent) {
                self.error(&path, "parent is not a directory in the source listing");
                if is_dir {
                    self.fail_dir(path);
                }
                return;
            }
        }
        // Both sides hold the same rules, and an honest sender never lists
        // what they exclude. One that does is refused: the user took these
        // paths out of the sync, and what is there under them stays. (A
        // single file is filtered by the sender, under its source name.)
        if self.ctx.single.is_none()
            && !path.as_bytes().is_empty()
            && self.ctx.filters.matches(&path, is_dir) == Verdict::Exclude
        {
            self.error(
                &path,
                "excluded by the filter rules, but listed by the sender",
            );
            if is_dir {
                self.fail_dir(path);
            }
            return;
        }
        if src.entry.kind() == Kind::Symlink && !self.popts.preserve.links {
            tracing::debug!(?path, "skipping symlink (links not preserved)");
            return;
        }
        if src.entry.kind() == Kind::Socket {
            // rsync's behaviour: sockets are not transferred.
            tracing::warn!(?path, "skipping socket");
            return;
        }
        if matches!(
            src.entry.kind(),
            Kind::Fifo | Kind::CharDev | Kind::BlockDev
        ) && !self.ctx.families.specials()
        {
            // None can be made here: those asked for are counted, for one
            // warning at the end, and the session goes on.
            if crate::plan::wants_special(src.entry.kind(), &self.ctx.opts.preserve) {
                self.report.skipped_specials += 1;
            }
            return;
        }
        // Listed here under another Unicode form: compared like any other.
        let mut other_form = false;
        if self.ctx.families.volume.rewrites_forms && !path.as_bytes().is_ascii() {
            if dst.is_none() {
                dst = self.there_in_another_form(&path).await;
                other_form = dst.is_some();
            } else {
                let key = self.ctx.key(&path);
                if let Some(other) = self.names.taken(&key) {
                    // The source's other form of this name came first, and
                    // what is listed here is that one.
                    let refusal = refused_for(&path, &other);
                    self.refuse(path, is_dir, refusal);
                    return;
                }
                self.names.sources.insert(key);
            }
        }
        let mut decision = decide(Some(&src), dst.as_ref(), &self.popts);
        if decision == Decision::Skip
            && src.entry.kind() == Kind::Symlink
            && dst.is_some()
            && self.ctx.families.link_kinds()
            && !self.ctx.opts.dry_run
            && self.link_kind_differs(&path, &src.entry.link_target).await
        {
            // Up to date but of the wrong kind (made before its target was
            // a directory, on an earlier run or a lost connection): made
            // again.
            decision = Decision::Symlink;
        }
        if let Decision::Hardlink { target } = &decision {
            decision = self.link_decision(target, &src, dst.as_ref());
        }
        if decision == Decision::MetaOnly
            && src.entry.kind() == Kind::Regular
            && dst.as_ref().is_some_and(shares_inode)
        {
            // Applied in place, the metadata would reach every other name of
            // the destination's inode: rebuild it from its own chunks instead.
            decision = Decision::Delta;
        }
        if let Decision::Hardlink { target } = &decision {
            // Only to a file this session handles as a regular file under a
            // verified parent: never to a peer-chosen path elsewhere (through
            // a symlink, out of the root), nor to one that failed planning.
            if !self.regular_ok.contains(target) {
                let msg = format!(
                    "hard link: target {} is not a regular file received in this session",
                    String::from_utf8_lossy(target.as_bytes())
                );
                self.error(&path, msg);
                return;
            }
        }
        let mut new_name = None;
        if other_form
            || (decision != Decision::Skip && dst.is_none() && !path.as_bytes().is_empty())
        {
            // A new name, where the directory may take one already in it for
            // the same: that one would be written over instead.
            match self.name_clash(&path).await {
                Ok(n) => new_name = Some(n),
                Err(refusal) => {
                    self.refuse(path, is_dir, refusal);
                    return;
                }
            }
        }
        if other_form {
            // There already, whatever is decided for it.
            self.made(&new_name);
        }
        if src.entry.kind() == Kind::Regular {
            // Withdrawn again if applying its metadata fails below.
            self.regular_ok.insert(path.clone());
        }
        if src.entry.kind() == Kind::Regular && src.entry.nlink > 1 {
            if let (Decision::Skip | Decision::MetaOnly, Some(d)) = (&decision, &dst) {
                if d.entry.kind() == Kind::Regular {
                    self.kept_inodes
                        .insert(path.clone(), (d.entry.dev, d.entry.inode));
                }
            }
        }
        let mut deferred = None;
        // A link a real run makes is itemized once it is there, as rsync
        // does: its code and target.
        let mut link_made = None;
        if decision != Decision::Skip {
            if dst.is_none() {
                self.report.created += 1;
            }
            let (p, local) = (&self.popts.preserve, self.popts.families);
            let code = itemize(&decision, Some(&src), dst.as_ref(), '>', p, local);
            if decision == Decision::Symlink && !self.ctx.opts.dry_run {
                link_made = Some((code, src.entry.link_target.clone()));
            } else if decision == Decision::Delta && !self.ctx.opts.dry_run {
                // Itemized by the receiver once the chunk list shows whether
                // the content changed (a `touch` is an attribute update).
                let meta = dst
                    .as_ref()
                    .filter(|d| meta_differs(&src.entry, &d.entry, p, local))
                    .map(|_| itemize(&Decision::MetaOnly, Some(&src), dst.as_ref(), '>', p, local));
                deferred = Some(Itemize {
                    planned: code,
                    meta,
                });
            } else {
                // A receiving daemon tells the (sending) client what it plans.
                // Paced: nothing else bounds these (directories, links and
                // metadata-only changes take no in-flight slot), so a slow
                // link stalls the planner instead of the queue growing.
                if self.ctx.opts.itemize && self.ctx.meter.side() == Side::Daemon {
                    // A dry run's link goes with its target, for `-n -v`.
                    let link_target = if decision == Decision::Symlink {
                        src.entry.link_target.clone()
                    } else {
                        Vec::new()
                    };
                    self.out
                        .send_paced(Msg::Itemized(Itemized {
                            path: path.as_bytes().to_vec(),
                            code: code.clone(),
                            link_target,
                        }))
                        .await;
                }
                let bus = &self.ctx.bus;
                bus.emit(crate::session::Event::Itemized(path.clone(), code));
                // rsync -n -v lists what would be transferred.
                if self.ctx.opts.dry_run
                    && matches!(
                        decision,
                        Decision::Whole | Decision::Delta | Decision::Append { .. }
                    )
                {
                    bus.emit(crate::session::Event::WouldTransfer(path.clone()));
                }
                if self.ctx.opts.dry_run && decision == Decision::Symlink {
                    bus.emit(crate::session::Event::WouldLink(
                        path.clone(),
                        src.entry.link_target.clone(),
                    ));
                }
            }
        }
        if self.ctx.opts.dry_run {
            // Decide only: nothing is created, changed or requested (a name
            // that would be made is noted, so a later case variant is
            // reported as it would be).
            self.made(&new_name);
            if is_dir {
                self.ok_dirs.insert(path);
            } else if src.entry.kind() == Kind::Regular && decision == Decision::Skip {
                self.note_skipped(&path, src.entry.size);
            }
            return;
        }
        // Made or placed, it is created: counted in the stored session, for
        // a connection that plans again and finds it there.
        let creates = dst.is_none();
        let at = self.ctx.place(&path);
        let apply = self.ctx.apply_opts(&src.entry);
        let entry = src.entry.clone();
        let res = match decision {
            Decision::Skip | Decision::Delete => {
                if is_dir {
                    self.ok_dirs.insert(path.clone());
                    self.report.dirs.push(DirEntry {
                        path,
                        entry,
                        apply: false,
                    });
                } else if matches!(entry.kind(), Kind::Regular | Kind::Hardlink) {
                    self.note_skipped(&path, entry.size);
                    if entry.kind() == Kind::Hardlink
                        && self.popts.preserve.hard_links
                        && self.ctx.opts.settle
                    {
                        if let Ok(target) = RelPath::new(&entry.link_target) {
                            self.report
                                .kept_links
                                .entry(target)
                                .or_default()
                                .push((path, entry));
                        }
                    }
                }
                return;
            }
            Decision::Hardlink { target } => {
                self.touch_parent(&path);
                let Some(file_id) = self.file_id(&path, entry.size) else {
                    return;
                };
                // Placed after every regular file (the target may be in flight).
                self.made(&new_name);
                let _ = self.events.send(Ev::Recv(Done::Linked(Box::new(Linked {
                    file_id,
                    path,
                    entry,
                    target,
                    created: creates,
                }))));
                return;
            }
            Decision::Mkdir => {
                // Making an entry is placing it, not planning.
                drop(planning);
                let placing = meter.start(Activity::Place);
                let res = blocking(move || mkdir_replacing(&at)).await;
                drop(placing);
                match res {
                    Ok(()) => {
                        self.made(&new_name);
                        if let Some(n) = &new_name {
                            self.names.made_dir(&n.dir, &n.name);
                        }
                        if creates {
                            let _ = self.events.send(Ev::Recv(Done::Created));
                        }
                        self.touch_parent(&path);
                        self.ok_dirs.insert(path.clone());
                        self.report.dirs.push(DirEntry {
                            path,
                            entry,
                            apply: true,
                        });
                    }
                    Err(e) => {
                        let msg = if crate::fs::transient::is_in_use(&e) {
                            e.to_string()
                        } else {
                            format!("mkdir: {e}")
                        };
                        self.error(&path, msg);
                        self.fail_dir(path);
                    }
                }
                return;
            }
            Decision::MetaOnly if is_dir => {
                // Applied after the children, like every directory.
                self.ok_dirs.insert(path.clone());
                self.report.dirs.push(DirEntry {
                    path,
                    entry,
                    apply: true,
                });
                return;
            }
            Decision::MetaOnly => {
                drop(planning);
                let _placing = meter.start(Activity::Place);
                blocking(move || apply_metadata_beneath(&at, &entry, &apply)).await
            }
            Decision::Symlink => {
                // A target this system would read as a network or device
                // path is never made into a link (on Unix every target is).
                if let Some(why) = crate::fs::names::link_target_refused(
                    &entry.link_target,
                    crate::platform::Platform::CURRENT,
                ) {
                    self.error(&path, why);
                    return;
                }
                self.touch_parent(&path);
                drop(planning);
                let _placing = meter.start(Activity::Place);
                let kinds = self.ctx.families.link_kinds();
                let made = entry.clone();
                let placed = blocking(move || {
                    // A link to what is not there yet is a file link for now.
                    let kind = if kinds {
                        link_kind(&at, &entry.link_target).0
                    } else {
                        LinkKind::File
                    };
                    place_via_temp(
                        &at,
                        |dir, tmp| dir.symlink(tmp, &entry.link_target, kind),
                        &entry,
                        &apply,
                    )
                    .map(|()| kind)
                })
                .await;
                if kinds && matches!(placed, Ok(LinkKind::File)) {
                    self.report.relink.push((path.clone(), made));
                }
                placed.map(|_| ())
            }
            Decision::Special => {
                self.touch_parent(&path);
                drop(planning);
                let _placing = meter.start(Activity::Place);
                blocking(move || {
                    place_via_temp(
                        &at,
                        |dir, tmp| create_special_at(dir, tmp, &entry),
                        &entry,
                        &apply,
                    )
                })
                .await
            }
            Decision::Whole | Decision::Delta | Decision::Append { .. } => {
                // Placing it (now or on an earlier connection) moved the parent's mtime.
                self.touch_parent(&path);
                let Some(file_id) = self.file_id(&path, entry.size) else {
                    return;
                };
                let (action, append_from) = match decision {
                    Decision::Delta => (Action::Delta, 0),
                    Decision::Append { from } => (Action::Append, from),
                    _ => (Action::Whole, 0),
                };
                let prehash = matches!(action, Action::Delta | Action::Append).then(|| {
                    self.ctx.hooks.event("prehash", &path);
                    let (ctx, p) = (self.ctx.clone(), path.clone());
                    tokio::spawn(async move { index_old_file(&ctx, &p).await })
                });
                // Bounded in flight: wait until an earlier file is acknowledged
                // (the peer's doing, not planning time).
                drop(planning);
                let Ok(slot) = self.inflight.clone().acquire_owned().await else {
                    return;
                };
                let _planning = meter.start(Activity::Plan);
                self.made(&new_name);
                // The main loop registers the file, then requests it: the
                // peer cannot answer a request for a file not yet known.
                self.post_planned(Ev::Recv(Done::Planned(Box::new(Planned {
                    file_id,
                    path: path.clone(),
                    entry,
                    action,
                    append_from,
                    created: creates,
                    deferred: Deferred {
                        prehash,
                        itemize: deferred,
                    },
                    slot,
                }))));
                return;
            }
        };
        match res {
            Ok(()) => {
                self.made(&new_name);
                if creates {
                    let _ = self.events.send(Ev::Recv(Done::Created));
                }
                if let Some((code, target)) = link_made {
                    self.itemize_link(&path, code, target).await;
                }
            }
            Err(e) => {
                self.regular_ok.remove(&path);
                self.error(&path, e.to_string());
            }
        }
    }

    /// Where links have a kind: whether the link at `path`, which the
    /// planner found up to date, is of another kind than what `target`
    /// names now (one stat of each). A target that names nothing is no
    /// difference: a file link is what it would be made as.
    async fn link_kind_differs(&self, path: &RelPath, target: &[u8]) -> bool {
        self.ctx.hooks.event("kind-check", path);
        let (at, target) = (self.ctx.place(path), target.to_vec());
        blocking(move || {
            let (want, resolved) = link_kind(&at, &target);
            let (dir, name) = at.parent()?;
            Ok(resolved && dir.link_kind(&name)? != want)
        })
        .await
        .unwrap_or(false)
    }

    /// What is at `path`, which this side's listing does not have: on a
    /// volume that may list a name in another Unicode form than it was made
    /// with, it may still be there, listed in that form (or below a
    /// directory that is). The volume finds it by either.
    async fn there_in_another_form(&self, path: &RelPath) -> Option<PathView> {
        let (base, key, rel) = (self.ctx.base.clone(), self.ctx.key(path), path.clone());
        // From the base, with no symlink followed on the way. What cannot
        // be asked is planned as new, and fails there if it has to.
        let (mut entry, _) = blocking(move || crate::fs::meta::lstat_beneath(&base, &key))
            .await
            .ok()?;
        entry.path = rel.as_bytes().to_vec();
        Some(PathView {
            entry,
            digest: None,
        })
    }

    /// Fails the entry `path` for its name. The name there is kept whole
    /// this run, whatever the delete mode: it is all the destination holds
    /// of the entry the source has under another spelling.
    fn refuse(&mut self, path: RelPath, is_dir: bool, refusal: NameRefusal) {
        if let (Some(existing), Some(pass)) = (&refusal.existing, self.deletes.as_mut()) {
            pass.protect_tree(existing);
        }
        self.error(&path, refusal.msg);
        if is_dir {
            self.fail_dir(path);
        }
    }

    /// Notes a checked new name as made (see [`FoldedNames`]).
    fn made(&mut self, new: &Option<NewName>) {
        if let Some(n) = new {
            self.names.made(&n.dir, &n.name);
            if self.ctx.families.volume.rewrites_forms {
                if let Ok(key) = n.dir.join(&n.name) {
                    self.names.sources.insert(key);
                }
            }
        }
    }

    /// Where a directory takes different names for one: refuses the new
    /// name `path` when its directory takes it for another in it (there
    /// before, or made by this pass), with the message and that name; else
    /// the name to note once it is made. The directory is asked and listed
    /// the first time, off the async threads (see [`FoldedNames`]).
    ///
    /// On a volume that may list a name in another Unicode form than it was
    /// made with, a name there that differs only in form and is not itself
    /// the source's is no clash: it is this name, from an earlier run.
    async fn name_clash(&mut self, path: &RelPath) -> Result<NewName, NameRefusal> {
        let refused = |msg: String| NameRefusal {
            msg,
            existing: None,
        };
        let at = self.ctx.place(path);
        let (dir, name) =
            crate::fs::safe::split_last(&at.rel).map_err(|e| refused(e.to_string()))?;
        if self.names.folding(&dir).is_none() {
            // For a directory not made yet (a dry run): nothing in it to
            // clash with, and it will fold as the one it is made in.
            let unmade = crate::fs::safe::split_last(&dir)
                .ok()
                .and_then(|(above, _)| self.names.folding(&above))
                .unwrap_or(crate::platform::Folding::USUAL);
            #[cfg(feature = "test-hooks")]
            let hooked = self.ctx.hooks.folding;
            #[cfg(not(feature = "test-hooks"))]
            let hooked = None;
            let (folding, listed) = blocking(move || match at.parent() {
                Ok((d, _)) => {
                    let folding = hooked.unwrap_or_else(|| d.folding());
                    let names = if folding.any() { d.list()? } else { Vec::new() };
                    Ok((folding, names))
                }
                Err(e) if cause(&e) == Cause::NotThere => {
                    Ok((hooked.unwrap_or(unmade), Vec::new()))
                }
                Err(e) => Err(e),
            })
            .await
            .map_err(|e| refused(format!("listing its directory: {e}")))?;
            self.names.insert_listing(dir.clone(), folding, listed);
        }
        let rewrites = self.ctx.families.volume.rewrites_forms;
        let mut there_in_another_form = false;
        for other in self.names.clashes(&dir, &name) {
            let form_only = crate::fs::names::same_but_form(other, &name);
            let sources = dir
                .join(other)
                .is_ok_and(|key| self.names.sources.contains(&key));
            if rewrites && form_only && !sources {
                there_in_another_form = true;
                continue;
            }
            return Err(refused_for(path, other));
        }
        // Where a directory may answer to a name it does not list (on
        // Windows an 8.3 short name): such a name is another entry's, and
        // would be written through into it.
        if crate::platform::Platform::CURRENT.names_may_alias()
            && !there_in_another_form
            && !self.names.holds(&dir, &name)
        {
            let at = self.ctx.place(path);
            let parent = parent_of(path);
            let held = self
                .alias_dir
                .take()
                .filter(|(d, _)| *d == parent)
                .map(|(_, d)| d);
            let (alias, held) = blocking(move || alias_of(&at, held))
                .await
                .map_err(|e| refused(format!("looking its name up: {e}")))?;
            self.alias_dir = held.map(|d| (parent, d));
            if let Some(other) = alias {
                return Err(refused_alias(path, other.as_deref()));
            }
        }
        Ok(NewName { dir, name })
    }

    /// The id for a planned path: kept from an earlier connection of this
    /// session, or new. `None` (counted as skipped) if that connection
    /// already placed it.
    fn file_id(&mut self, path: &RelPath, size: u64) -> Option<u64> {
        match self.prior.by_path.get(path) {
            Some(&(_, true)) => {
                self.note_skipped(path, size);
                None
            }
            Some(&(id, false)) => Some(id),
            None => {
                self.next_id += 1;
                Some(self.next_id)
            }
        }
    }

    /// A hard link in the sender's listing. With `-H`, a destination that
    /// already shares the (unchanged) target's inode is kept. Without `-H`
    /// on this side, or on a volume without links (FAT32, exFAT), it is an
    /// independent file, compared like one.
    fn link_decision(&self, target: &RelPath, src: &PathView, dst: Option<&PathView>) -> Decision {
        let linked = Decision::Hardlink {
            target: target.clone(),
        };
        let Some(d) = dst.filter(|d| d.entry.kind() == Kind::Regular) else {
            return linked;
        };
        if self.popts.preserve.hard_links && !self.ctx.families.volume.no_links {
            let same = self.kept_inodes.get(target) == Some(&(d.entry.dev, d.entry.inode));
            return if same { Decision::Skip } else { linked };
        }
        let as_file = PathView {
            entry: FileEntry {
                kind: Kind::Regular as i32,
                ..src.entry.clone()
            },
            digest: None,
        };
        match decide(Some(&as_file), Some(d), &self.popts) {
            d @ (Decision::Skip | Decision::MetaOnly) => d,
            _ => linked,
        }
    }

    /// Whether the receiver's filters exclude `path` (or a directory above
    /// it). Called for every merged path, in order, while deleting.
    fn excluded(&mut self, path: &RelPath, is_dir: bool) -> bool {
        if path.as_bytes().is_empty() {
            return false;
        }
        let ex = self.excluded_dirs.contains(&parent_of(path))
            || self.ctx.filters.matches(path, is_dir) == Verdict::Exclude;
        if ex && is_dir {
            self.excluded_dirs.insert(path.clone());
        }
        ex
    }

    /// Deletion bookkeeping for one merged path, in merge order: a
    /// destination-only path becomes a candidate (or is protected).
    fn consider(&mut self, path: &RelPath, src: Option<&PathView>, dst: Option<&PathView>) {
        if self.deletes.is_none() {
            return;
        }
        let is_dir = dst
            .or(src)
            .is_some_and(|s| s.entry.kind() == Kind::Directory);
        let excluded = self.excluded(path, is_dir);
        if let (Some(_), None, Some(pass)) = (src, dst, self.deletes.as_mut()) {
            pass.claim(path);
        }
        if let (None, Some(d)) = (src, dst) {
            self.extraneous(path.clone(), d, excluded);
        }
    }

    fn extraneous(&mut self, path: RelPath, dst: &PathView, excluded: bool) {
        let Some(pass) = self.deletes.as_mut() else {
            return;
        };
        if decide(None, Some(dst), &self.popts) != Decision::Delete {
            return;
        }
        // Without -r a directory's contents were never compared: it stays.
        if !self.popts.preserve.recursive && dst.entry.kind() == Kind::Directory {
            return;
        }
        if excluded && !pass.delete_excluded() {
            pass.protect(&path);
        } else {
            pass.plan(path, dst.entry.kind());
        }
    }

    /// `--delete-during`, at a directory boundary: hands the candidates the
    /// merge has left behind to the receiver's main loop and waits for them
    /// to be deleted. The pass is incomplete when a listing reported a gap
    /// at or before its last candidate: the merge may have pulled a gap
    /// past the current path already, which explains nothing before it.
    async fn delete_during(&mut self, current: &RelPath, gap: &Mutex<Option<RelPath>>) {
        let Some(ready) = self.deletes.as_mut().and_then(|d| d.split_ready(current)) else {
            return;
        };
        let first_gap = gap.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let incomplete = match (first_gap, ready.last_candidate()) {
            // Another form of a name sorts elsewhere: any gap may hide it.
            (Some(_), _) if ready.waited_for_forms() => true,
            (Some(g), Some(last)) => g <= *last,
            _ => false,
        };
        let (tx, rx) = oneshot::channel();
        let _ = self.events.send(Ev::Recv(Done::DeleteDuring {
            pass: Box::new(ready),
            incomplete,
            reply: tx,
        }));
        if let Ok(deleted) = rx.await {
            for p in &deleted {
                self.touch_parent(p);
                let key = self.ctx.key(p);
                self.names.deleted(&key);
            }
        }
    }

    /// `--delete-before`: hands the candidates to the receiver's main loop,
    /// which deletes once both listings have ended, and waits for it.
    async fn delete_before(&mut self) {
        let Some(pass) = self.deletes.take() else {
            return;
        };
        let (tx, rx) = oneshot::channel();
        let _ = self
            .events
            .send(Ev::Recv(Done::DeleteBefore(Box::new(pass), tx)));
        // A dropped reply means the session failed (this task is aborted).
        if let Ok(deleted) = rx.await {
            for p in &deleted {
                self.touch_parent(p);
                let key = self.ctx.key(p);
                self.names.deleted(&key);
            }
        }
    }
}

/// What the receiver does with a file the sender's final re-check found
/// changed (`RecheckChanged`), decided by [`replan`].
pub(super) struct Replanned {
    /// Request it again: none if nothing (or only metadata) needs sending.
    pub request: Option<(Action, u64)>,
    /// Nothing was at the path at the destination.
    pub created: bool,
    /// The itemize line, if anything is done.
    pub itemize: Option<String>,
}

/// Why [`replan`] refuses a file: its destination shares its inode with
/// other names, and a resumed session does not know which of them are the
/// source's links, so it cannot link them again to the new file.
const SHARED_UNKNOWN: &str = "changed during the sync, not sent again: its destination has \
     other names (hard links) this resumed session cannot link to the new file";

/// Plans a file again that the sender found changed at its final re-check
/// (`--paranoid`), with `entry` as it is now, against what the destination
/// holds now: as the planner plans a listed file, except that size and
/// mtime prove nothing (the sender saw the file change, perhaps with its
/// mtime set back), so the contents are compared as with `--checksum`.
/// `path` was planned as a regular file under a verified parent already.
/// A metadata-only change is applied here, never to a destination that
/// shares its inode with other names (it is rebuilt, as the planner does).
/// `-H`: `links_known` says whether the caller knows the destination's
/// other names of the file (kept at planning) and links them again; if it
/// does not, a destination with other names is refused.
pub(super) async fn replan(
    ctx: &Arc<Ctx>,
    names: &mut crate::fs::ids::IdNames,
    path: &RelPath,
    entry: &FileEntry,
    links_known: bool,
) -> io::Result<Replanned> {
    let (base, key, rel) = (ctx.base.clone(), ctx.key(path), path.clone());
    let dst = blocking(
        // From the base, with no symlink followed on the way.
        move || match crate::fs::meta::lstat_beneath(&base, &key) {
            Ok((mut entry, _)) => {
                entry.path = rel.as_bytes().to_vec();
                Ok(Some(entry))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        },
    )
    .await?;
    let mut dst = dst.map(|entry| PathView {
        entry,
        digest: None,
    });
    if let Some(d) = &mut dst {
        names.attach(&mut d.entry);
    }
    let shared = dst.as_ref().is_some_and(shares_inode);
    if shared && ctx.opts.preserve.hard_links && !links_known {
        return Err(io::Error::other(SHARED_UNKNOWN));
    }
    let src = PathView {
        entry: entry.clone(),
        digest: None,
    };
    let o = &ctx.opts;
    let popts = PlanOpts {
        checksum: true,
        update_only: o.update_only,
        delete: false,
        preserve: ctx.families.preserve(o.preserve),
        append: o.append,
        families: ctx.families,
    };
    let mut decision = decide(Some(&src), dst.as_ref(), &popts);
    if decision == Decision::MetaOnly && shared {
        // Applied in place, it would reach every other name of the inode.
        decision = Decision::Delta;
    }
    let itemize = (decision != Decision::Skip).then(|| {
        itemize(
            &decision,
            Some(&src),
            dst.as_ref(),
            '>',
            &popts.preserve,
            popts.families,
        )
    });
    let created = dst.is_none();
    let request = match decision {
        Decision::Skip => None,
        Decision::MetaOnly => {
            let (at, entry, apply) = (ctx.place(path), entry.clone(), ctx.apply_opts(entry));
            blocking(move || apply_metadata_beneath(&at, &entry, &apply)).await?;
            None
        }
        Decision::Delta => Some((Action::Delta, 0)),
        Decision::Append { from } => Some((Action::Append, from)),
        _ => Some((Action::Whole, 0)),
    };
    Ok(Replanned {
        request,
        created,
        itemize,
    })
}

/// Merge-joins the listings and acts on every path; reports at the end.
pub(super) async fn plan(
    ctx: Arc<Ctx>,
    out: Out,
    events: mpsc::UnboundedSender<Ev>,
    peer: mpsc::Receiver<Listed>,
    local: mpsc::Receiver<Listed>,
    prior: Prior,
) {
    #[cfg(feature = "test-hooks")]
    if ctx.hooks.panic_planner {
        panic!("test hook: the planner panics");
    }
    let phase = ctx.phase(PhaseKind::Plan);
    plan_listings(ctx, out, events, peer, local, prior)
        .instrument(phase.span().clone())
        .await;
}

async fn plan_listings(
    ctx: Arc<Ctx>,
    out: Out,
    events: mpsc::UnboundedSender<Ev>,
    peer: mpsc::Receiver<Listed>,
    local: mpsc::Receiver<Listed>,
    prior: Prior,
) {
    let inflight = Arc::new(Semaphore::new(inflight_cap(&ctx)));
    let o = &ctx.opts;
    let deletes = (o.delete != DeleteMode::Off).then(|| {
        let mut pass = DeletePass::new(
            o.delete,
            o.max_delete,
            o.delete_excluded,
            o.dry_run,
            o.ignore_errors,
        );
        if ctx.families.volume.side_files && !o.delete_system_files {
            pass.keep_side_files();
        }
        if ctx.families.volume.rewrites_forms {
            pass.match_forms();
        }
        pass
    });
    let popts = PlanOpts {
        checksum: ctx.opts.checksum,
        update_only: ctx.opts.update_only,
        delete: deletes.is_some(),
        preserve: ctx.families.preserve(ctx.opts.preserve),
        append: ctx.opts.append,
        families: ctx.families,
    };
    let meter = ctx.meter.clone();
    let mut p = Planner {
        ctx,
        out,
        events: events.clone(),
        popts,
        report: PlannerReport::default(),
        ok_dirs: HashSet::new(),
        failed_dirs: HashMap::new(),
        below_failed: BTreeMap::new(),
        next_id: prior.max_id,
        prior,
        deletes,
        excluded_dirs: HashSet::new(),
        kept_inodes: HashMap::new(),
        regular_ok: HashSet::new(),
        inflight,
        names: FoldedNames::default(),
        alias_dir: None,
        #[cfg(feature = "test-hooks")]
        delayed: Vec::new(),
    };
    let mode = p.deletes.as_ref().map(|d| d.mode());
    // The first gap either listing reported, known before the merge yields
    // any path after it (it may be known one path early).
    let gap = Arc::new(Mutex::new(None));
    // Both listings are in order: the peer's listing reader refuses one
    // that is not (a protocol error), and this side's comes from its walk.
    // The sender's entries as this side keeps them (mtimes it can hold,
    // link targets as it writes them).
    let families = p.ctx.families;
    let peer = views(peer, gap.clone()).map(move |mut v| {
        families.entry_in(&mut v.entry);
        v
    });
    let joined = merge_join(peer, views(local, gap.clone()));
    futures_util::pin_mut!(joined);
    if mode == Some(DeleteMode::Before) {
        // Every candidate is known only once both listings have ended.
        let mut sources = Vec::new();
        while let Some((path, src, dst)) = joined.next().await {
            {
                let _planning = meter.start(Activity::Plan);
                p.consider(&path, src.as_ref(), dst.as_ref());
            }
            if let Some(src) = src {
                sources.push((path, src, dst));
            }
        }
        p.delete_before().await;
        for (path, src, dst) in sources {
            p.one(path, src, dst).await;
        }
    } else {
        let during = mode == Some(DeleteMode::During);
        let mut dir: Option<RelPath> = None;
        while let Some((path, src, dst)) = joined.next().await {
            if during {
                let parent = path.parent();
                if dir.as_ref() != Some(&parent) {
                    dir = Some(parent);
                    p.delete_during(&path, &gap).await;
                }
            }
            {
                let _planning = meter.start(Activity::Plan);
                p.consider(&path, src.as_ref(), dst.as_ref());
            }
            if let Some(src) = src {
                p.one(path, src, dst).await;
            }
        }
    }
    p.alias_dir = None;
    p.report_below_failed();
    p.report.deletes = p.deletes.take();
    p.report.max_id = p.next_id;
    p.report.regular = std::mem::take(&mut p.regular_ok);
    // Only names of a target the plan kept as a regular file.
    let regular = &p.report.regular;
    p.report.kept_links.retain(|t, _| regular.contains(t));
    #[cfg(feature = "test-hooks")]
    for t in std::mem::take(&mut p.delayed) {
        let _ = t.await;
    }
    let _ = events.send(Ev::Recv(Done::PlannerFinished(Box::new(p.report))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::meta::ApplyOpts;
    use crate::platform::testutil::symlink;

    /// A held directory answers as a fresh walk does, and is handed back
    /// for the next name (#1246). Where the volume makes 8.3 short names,
    /// it also finds the entry a short name belongs to.
    #[test]
    fn a_held_directory_answers_as_a_fresh_one() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("a/b")).unwrap();
        std::fs::write(t.path().join("a/b/longfilename.txt"), b"x").unwrap();
        let at = |p: &str| Beneath::new(t.path(), RelPath::new(p.as_bytes()).unwrap());
        let (alias, held) = alias_of(&at("a/b/new"), None).unwrap();
        assert_eq!(alias, None);
        assert!(held.is_some());
        let (alias, held) = alias_of(&at("a/b/longfilename.txt"), held).unwrap();
        assert_eq!(alias, None, "listed under this very name");
        let (alias, held) = alias_of(&at("a/b/LONGFI~1.TXT"), held).unwrap();
        assert!(held.is_some());
        if t.path().join("a/b/LONGFI~1.TXT").exists() {
            assert_eq!(alias, Some(Some(b"longfilename.txt".to_vec())));
        } else {
            assert_eq!(alias, None);
        }
        // A directory not made yet: nothing to hold.
        let (alias, held) = alias_of(&at("a/missing/new"), None).unwrap();
        assert_eq!(alias, None);
        assert!(held.is_none());
    }

    /// A held directory that was removed meanwhile, and made again, does
    /// not fail the lookup: Windows refuses everything through the old
    /// handle, and the directory is then opened anew (#1246).
    #[test]
    fn a_held_directory_removed_meanwhile_does_not_fail_the_lookup() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("a/b")).unwrap();
        let at = |p: &str| Beneath::new(t.path(), RelPath::new(p.as_bytes()).unwrap());
        let (_, held) = alias_of(&at("a/b/new"), None).unwrap();
        assert!(held.is_some());
        std::fs::remove_dir(t.path().join("a/b")).unwrap();
        std::fs::create_dir(t.path().join("a/b")).unwrap();
        let (alias, held) = alias_of(&at("a/b/new"), held).unwrap();
        assert_eq!(alias, None);
        assert!(held.is_some());
    }

    /// The folded names of one directory: each check is one lookup, so it
    /// compares a new name with at most the one that has its key, not with
    /// every name there, which would take quadratic time. Counted, not
    /// timed: a time limit fails on a busy machine (#1222).
    #[test]
    fn a_new_name_is_compared_only_with_the_names_of_its_key() {
        for forms in [false, true] {
            compared_only_by_key(crate::platform::Folding { case: true, forms });
        }
    }

    fn compared_only_by_key(folding: crate::platform::Folding) {
        let mut names = FoldedNames::default();
        let dir = RelPath::new(b"d").unwrap();
        names.insert_listing(dir.clone(), folding, vec![b"Existing".to_vec()]);
        let clash = |names: &FoldedNames, name: &str| {
            let other = names.clashes(&dir, name.as_bytes()).next();
            other.map(|n| String::from_utf8(n.to_vec()).unwrap())
        };
        const NEW: usize = 1000;
        for i in 0..NEW {
            let name = format!("File{i:05}");
            assert_eq!(clash(&names, &name), None);
            names.made(&dir, name.as_bytes());
            let other = name.to_lowercase();
            assert_eq!(clash(&names, &other), Some(name.clone()));
            // The exact spelling is no clash.
            assert_eq!(clash(&names, &name), None);
        }
        assert_eq!(clash(&names, "EXISTING"), Some("Existing".into()));
        names.deleted(&RelPath::new(b"d/Existing").unwrap());
        assert_eq!(clash(&names, "EXISTING"), None);
        // Of the three checks per name, the first finds nothing to compare
        // with; so does the last check of "EXISTING".
        let compared = names.compared.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(compared, 2 * NEW + 1);
    }

    /// What a link's target names from its directory decides its kind; a
    /// target that names nothing is a file link to look at again; one
    /// Windows reads as a network path is never looked at; one rooted
    /// without a drive is read on the root's volume; the long form of a
    /// drive-absolute target (`\\?\C:\…`) is read like the short one.
    #[test]
    fn a_links_kind_is_that_of_what_its_target_names() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("sub").join("d")).unwrap();
        std::fs::write(t.path().join("f"), b"f").unwrap();
        let at = Beneath::new(t.path(), RelPath::new(b"sub/a").unwrap());
        assert_eq!(link_kind(&at, b"d"), (LinkKind::Dir, true));
        assert_eq!(link_kind(&at, b"../f"), (LinkKind::File, true));
        assert_eq!(link_kind(&at, b"missing"), (LinkKind::File, false));
        let abs = crate::platform::os_to_bytes(t.path().join("sub").as_os_str());
        assert_eq!(link_kind(&at, &abs), (LinkKind::Dir, true));
        if crate::platform::Platform::CURRENT == crate::platform::Platform::Windows {
            // Refused, and relative to a drive: not looked at.
            assert_eq!(
                link_kind(&at, b"\\\\server\\share\\x"),
                (LinkKind::File, false)
            );
            assert_eq!(link_kind(&at, b"C:sub"), (LinkKind::File, false));
            // A drive in the middle is no name either. It must not be read
            // from that drive's current directory: `src` is a directory
            // in this process's.
            let cwd = std::env::current_dir().unwrap();
            assert!(cwd.join("src").is_dir(), "{cwd:?}");
            let Some(std::path::Component::Prefix(drive)) = cwd.components().next() else {
                panic!("{cwd:?}");
            };
            let mut middle = b"d\\".to_vec();
            middle.extend_from_slice(&crate::platform::os_to_bytes(drive.as_os_str()));
            middle.extend_from_slice(b"\\src");
            assert_eq!(link_kind(&at, &middle), (LinkKind::File, false));
            // `\Users\...\sub`, on the drive the root is on.
            let full = t.path().join("sub");
            let rooted: std::path::PathBuf = full
                .components()
                .skip_while(|c| matches!(c, std::path::Component::Prefix(_)))
                .collect();
            let rooted = crate::platform::os_to_bytes(rooted.as_os_str());
            assert!(rooted.starts_with(b"\\"), "{rooted:?}");
            assert_eq!(link_kind(&at, &rooted), (LinkKind::Dir, true));
            // The long form of an absolute target, also written with `/`.
            let long = crate::platform::os_to_bytes(
                crate::platform::native_path(&full).unwrap().as_os_str(),
            );
            assert!(long.starts_with(b"\\\\?\\"), "{long:?}");
            assert_eq!(link_kind(&at, &long), (LinkKind::Dir, true));
            let slashed: Vec<u8> = long
                .iter()
                .map(|&b| if b == b'\\' { b'/' } else { b })
                .collect();
            assert_eq!(link_kind(&at, &slashed), (LinkKind::Dir, true));
        }
    }

    /// Every form of a target goes to all three that decide by its kind,
    /// and they agree: a target is refused exactly when it is a network or
    /// device path, a link that is made is followed as written or to a
    /// drive, and a target that is refused or relative to a drive is never
    /// looked at.
    #[test]
    fn the_three_readers_of_a_link_target_agree() {
        use crate::platform::link_target::{self, LinkTargetKind, WINDOWS_EXAMPLES};
        use crate::platform::Platform;
        let t = tempfile::tempdir().unwrap();
        let at = Beneath::new(t.path(), RelPath::new(b"sub/a").unwrap());
        for &(target, kind) in WINDOWS_EXAMPLES {
            let refused =
                crate::fs::names::link_target_refused(target.as_bytes(), Platform::Windows)
                    .is_some();
            assert_eq!(refused, kind.is_network_or_device(), "{target:?}");
            let units: Vec<u16> = target.encode_utf16().collect();
            let on_a_drive_or_as_written = match link_target::native_substitute(&units) {
                None => true,
                Some(s) => {
                    let s = String::from_utf16(&s).unwrap();
                    let rest = s.strip_prefix("\\??\\").expect(target);
                    link_target::kind(rest.as_bytes(), Platform::Windows)
                        == LinkTargetKind::DriveAbsolute
                }
            };
            // Not the other way round: `\\.\C:\x` would lead to a drive and
            // is refused all the same.
            assert!(refused || on_a_drive_or_as_written, "{target:?}");
            if Platform::CURRENT == Platform::Windows
                && (refused || kind == LinkTargetKind::DriveRelative)
            {
                assert_eq!(
                    link_kind(&at, target.as_bytes()),
                    (LinkKind::File, false),
                    "{target:?}"
                );
            }
        }
    }

    #[test]
    fn inflight_cap_fits_the_open_file_limit() {
        // A generous limit allows the whole window.
        assert_eq!(inflight_for_limit(524_288, false), MAX_INFLIGHT);
        // The common soft limit of 1024: what a file in flight holds (its
        // `.part`, the old file, and the directory the writer holds, or two
        // with a partial dir) plus the reserve must fit, and most of the
        // limit should still go to files.
        for held_dirs in [1, 2] {
            let per_file = 2 + held_dirs;
            let cap = inflight_for_limit(1024, held_dirs == 2);
            assert_eq!(fds_per_inflight(held_dirs == 2), per_file);
            assert!(
                cap * per_file + NOFILE_RESERVE <= 1024,
                "{cap} x {per_file}"
            );
            assert!(cap >= 192, "{cap}");
        }
        // Never zero, however small the limit.
        assert_eq!(inflight_for_limit(0, true), 1);
    }

    /// Windows has no open-file limit to read, so its fixed handle window
    /// must allow the whole in-flight window, also with a partial dir.
    #[test]
    #[cfg(windows)]
    fn the_windows_handle_window_allows_the_whole_window() {
        for partial_dir in [false, true] {
            let cap = inflight_for_limit(crate::platform::handle_limit(), partial_dir);
            assert_eq!(cap, MAX_INFLIGHT, "partial_dir={partial_dir}");
        }
    }

    /// The entry's directory was swapped for a link out of the tree after
    /// the listing named it. Nothing is made, changed or replaced out
    /// there: no directory, no symlink, no FIFO, no mode. Unix only: it
    /// places a FIFO and sets modes, which Windows has not.
    #[test]
    #[cfg(unix)]
    fn placing_never_goes_through_a_swapped_directory() {
        let (root, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(out.path().join("victim"), b"keep").unwrap();
        crate::platform::set_mode_path(&out.path().join("victim"), 0o600).unwrap();
        let at = |p: &str| Beneath::new(root.path(), RelPath::new(p.as_bytes()).unwrap());
        let apply = ApplyOpts {
            perms: true,
            times: true,
            ..ApplyOpts::default()
        };
        let entry = |mode: u32| FileEntry {
            mode,
            mtime_sec: 1_600_000_000,
            ..FileEntry::default()
        };
        let link = |at: &Beneath| {
            place_via_temp(
                at,
                |dir, tmp| dir.symlink(tmp, b"/etc", LinkKind::File),
                &entry(0o120777),
                &ApplyOpts::default(),
            )
        };
        let fifo = |at: &Beneath| {
            let e = FileEntry {
                kind: Kind::Fifo as i32,
                ..entry(0o010644)
            };
            place_via_temp(at, |dir, tmp| create_special_at(dir, tmp, &e), &e, &apply)
        };

        // In a real directory all of it works.
        mkdir_replacing(&at("d")).unwrap();
        mkdir_replacing(&at("d/sub")).unwrap();
        link(&at("d/l")).unwrap();
        fifo(&at("d/p")).unwrap();
        std::fs::write(root.path().join("d/victim"), b"x").unwrap();
        apply_metadata_beneath(&at("d/victim"), &entry(0o100640), &apply).unwrap();
        let mode = |p: &Path| crate::platform::lstat(p).unwrap().mode;
        assert_eq!(mode(&root.path().join("d/victim")), 0o640);
        assert!(root.path().join("d/sub").is_dir());
        assert_eq!(
            std::fs::read_link(root.path().join("d/l")).unwrap(),
            Path::new("/etc")
        );
        // A non-directory in the way is replaced.
        mkdir_replacing(&at("d/l")).unwrap();
        assert!(root.path().join("d/l").is_dir());

        // `d` becomes a link to the outside directory.
        std::fs::rename(root.path().join("d"), root.path().join("moved")).unwrap();
        symlink(out.path(), &root.path().join("d")).unwrap();
        assert!(mkdir_replacing(&at("d/sub")).is_err());
        assert!(mkdir_replacing(&at("d/victim")).is_err());
        assert!(link(&at("d/l")).is_err());
        assert!(link(&at("d/victim")).is_err());
        assert!(fifo(&at("d/p")).is_err());
        assert!(apply_metadata_beneath(&at("d/victim"), &entry(0o100666), &apply).is_err());
        let names: Vec<_> = std::fs::read_dir(out.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["victim"]);
        assert_eq!(std::fs::read(out.path().join("victim")).unwrap(), b"keep");
        assert_eq!(mode(&out.path().join("victim")), 0o600);

        // A link swapped in at the final name: its target keeps its mode.
        symlink(&out.path().join("victim"), &root.path().join("f")).unwrap();
        let _ = apply_metadata_beneath(&at("f"), &entry(0o100666), &apply);
        assert_eq!(mode(&out.path().join("victim")), 0o600);
    }

    /// The containment half of the test above, on every system: once the
    /// entry's directory is swapped for a link out of the tree (a junction
    /// on Windows, which needs no privilege), no directory or file is made
    /// out there, nothing is replaced and no time is set.
    #[test]
    fn placing_never_goes_through_a_swapped_directory_on_any_system() {
        use crate::platform::{Create, Open};
        let (root, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(out.path().join("victim"), b"keep").unwrap();
        let at = |p: &str| Beneath::new(root.path(), RelPath::new(p.as_bytes()).unwrap());
        let times = ApplyOpts {
            times: true,
            ..ApplyOpts::default()
        };
        let entry = FileEntry {
            mode: 0o100644,
            mtime_sec: 1_600_000_000,
            ..FileEntry::default()
        };
        let new = Open {
            read: false,
            write: true,
            create: Create::New,
            truncate: false,
            nonblock: true,
            mode: 0o600,
        };
        let file = |at: &Beneath| {
            place_via_temp(
                at,
                |dir, tmp| dir.open_file(tmp, new).map(drop),
                &entry,
                &times,
            )
        };
        let modified = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();

        // In a real directory all of it works.
        mkdir_replacing(&at("d")).unwrap();
        mkdir_replacing(&at("d/sub")).unwrap();
        file(&at("d/f")).unwrap();
        assert!(root.path().join("d/sub").is_dir());
        assert!(root.path().join("d/f").is_file());
        let before = modified(&out.path().join("victim"));

        // `d` becomes a link to the outside directory.
        std::fs::rename(root.path().join("d"), root.path().join("moved")).unwrap();
        #[cfg(unix)]
        symlink(out.path(), &root.path().join("d")).unwrap();
        #[cfg(windows)]
        crate::platform::testutil::junction(out.path(), &root.path().join("d")).unwrap();
        assert!(mkdir_replacing(&at("d/sub")).is_err());
        assert!(mkdir_replacing(&at("d/victim")).is_err());
        assert!(file(&at("d/f")).is_err());
        assert!(file(&at("d/victim")).is_err());
        assert!(apply_metadata_beneath(&at("d/victim"), &entry, &times).is_err());
        let names: Vec<_> = std::fs::read_dir(out.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["victim"]);
        assert_eq!(std::fs::read(out.path().join("victim")).unwrap(), b"keep");
        assert_eq!(modified(&out.path().join("victim")), before);
    }

    #[test]
    fn place_hardlink_never_follows_symlinked_components() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        std::fs::write(out.path().join("secret"), b"s").unwrap();
        std::fs::write(root.path().join("t"), b"t").unwrap();
        symlink(out.path(), &root.path().join("esc")).unwrap();
        let r = |s: &[u8]| RelPath::new(s).unwrap();
        let e = FileEntry::default();
        let none = ApplyOpts::default();
        for link in [true, false] {
            // Target through a symlinked directory.
            let err = place_hardlink(root.path(), &r(b"esc/secret"), &r(b"l"), link, &e, &none)
                .unwrap_err();
            assert!(err.to_string().contains("symlink"), "{err}");
            assert!(!root.path().join("l").exists());
            // Link name through a symlinked directory.
            assert!(place_hardlink(root.path(), &r(b"t"), &r(b"esc/l"), link, &e, &none).is_err());
            assert!(!out.path().join("l").exists());
        }
        // A symlink as the target itself is not a regular file.
        symlink(&out.path().join("secret"), &root.path().join("s")).unwrap();
        assert!(place_hardlink(root.path(), &r(b"s"), &r(b"l"), true, &e, &none).is_err());
        assert_eq!(
            crate::platform::lstat(&out.path().join("secret"))
                .unwrap()
                .nlink,
            1
        );
        // The normal case links, and a second run keeps the link.
        place_hardlink(root.path(), &r(b"t"), &r(b"l"), true, &e, &none).unwrap();
        place_hardlink(root.path(), &r(b"t"), &r(b"l"), true, &e, &none).unwrap();
        let (a, b) = (
            crate::platform::lstat(&root.path().join("t")).unwrap(),
            crate::platform::lstat(&root.path().join("l")).unwrap(),
        );
        assert_eq!(a.ino, b.ino);
        place_hardlink(root.path(), &r(b"t"), &r(b"c"), false, &e, &none).unwrap();
        assert_eq!(std::fs::read(root.path().join("c")).unwrap(), b"t");
        assert_ne!(
            crate::platform::lstat(&root.path().join("c")).unwrap().ino,
            a.ino
        );
    }

    /// Every file and directory below `dir`, with each file's bytes.
    fn snapshot(dir: &Path) -> Vec<(std::path::PathBuf, Option<Vec<u8>>)> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let path = e.unwrap().path();
                let rel = path.strip_prefix(dir).unwrap().to_path_buf();
                if std::fs::symlink_metadata(&path).unwrap().is_dir() {
                    out.push((rel, None));
                    todo.push(path);
                } else {
                    out.push((rel, Some(std::fs::read(&path).unwrap_or_default())));
                }
            }
        }
        out.sort();
        out
    }

    /// The race of `tests/containment.rs`'s attack tests, on the placement
    /// only this module reaches: `a/b` is swapped for a link to a directory
    /// outside while hard links are placed into it and copies made from it.
    /// Runs until the link was put in place and each of the two operations
    /// (link, copy) has succeeded and has been refused for the link at
    /// least once; the outside directory must not change.
    #[test]
    fn place_hardlink_never_links_outside() {
        use crate::platform::testutil::swap_for_link;
        use std::time::{Duration, Instant};
        const MIN_TRIES: usize = 500;
        const LIMIT: Duration = Duration::from_secs(20);
        let (root, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(root.path().join("a/b")).unwrap();
        std::fs::write(root.path().join("a/t"), b"target").unwrap();
        std::fs::write(root.path().join("a/b/f"), b"inside").unwrap();
        std::fs::write(out.path().join("f"), b"outside").unwrap();
        std::fs::write(out.path().join("l0"), b"keep").unwrap();
        let before = snapshot(out.path());
        let r = |s: &str| RelPath::new(s.as_bytes()).unwrap();
        let (e, none) = (FileEntry::default(), ApplyOpts::default());
        /// What the tries came to: refused for the link, or otherwise.
        #[derive(Debug, Default)]
        struct Counts {
            ok: usize,
            link: usize,
            other: usize,
        }
        impl Counts {
            fn note(&mut self, res: io::Result<()>) -> io::Result<()> {
                match &res {
                    Ok(()) => self.ok += 1,
                    Err(e)
                        if e.kind() == io::ErrorKind::InvalidInput
                            && e.to_string().contains("symlink") =>
                    {
                        self.link += 1
                    }
                    Err(_) => self.other += 1,
                }
                res
            }
        }
        // Each operation must meet the link on its own: one set of counts each.
        let (mut linked, mut copied) = (Counts::default(), Counts::default());
        let start = Instant::now();
        let (tries, swaps) = {
            let swap = swap_for_link(&root.path().join("a/b"), out.path());
            let mut i = 0;
            loop {
                let met = |n: &Counts| n.ok > 0 && n.link > 0;
                if i >= MIN_TRIES && met(&linked) && met(&copied) && swap.swaps() > 0 {
                    break;
                }
                assert!(
                    start.elapsed() < LIMIT,
                    "the attack was not met within {LIMIT:?}: {i} tries, {} swaps, \
                     link {linked:?}, copy {copied:?}",
                    swap.swaps()
                );
                // A link into the swapped directory.
                let _ = linked.note(place_hardlink(
                    root.path(),
                    &r("a/t"),
                    &r(&format!("a/b/l{i}")),
                    true,
                    &e,
                    &none,
                ));
                // A copy of a file in the swapped directory.
                let copy = format!("a/c{i}");
                if copied
                    .note(place_hardlink(
                        root.path(),
                        &r("a/b/f"),
                        &r(&copy),
                        false,
                        &e,
                        &none,
                    ))
                    .is_ok()
                {
                    let got = std::fs::read(root.path().join(&copy)).unwrap();
                    assert_eq!(got, b"inside", "copied through the link");
                }
                i += 1;
            }
            (i, swap.swaps())
        };
        eprintln!("{tries} tries, {swaps} swaps, link {linked:?}, copy {copied:?}");
        assert_eq!(snapshot(out.path()), before);
        assert!(std::fs::symlink_metadata(root.path().join("a/b"))
            .unwrap()
            .is_dir());
    }
}
