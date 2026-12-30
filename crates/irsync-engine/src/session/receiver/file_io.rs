//! The receiver role's file and data-stream I/O: opening `.part` writers,
//! deciding which chunks the receiver's own files can supply, copying those
//! while the sender delivers the rest, finalizing, and routing each incoming
//! data stream into the current writer of its file. A request whose streams
//! and local copies have all ended with chunks still missing is reported
//! back as `Drained`.
//!
//! For a `DELTA`, chunks the sender has to deliver are first offered a
//! basis: block signatures over the old file around the chunk's place
//! (`offer_bases`), so the sender can answer with operations against it
//! (`crate::delta`). A chunk rebuilt from operations is verified like any
//! other; one that does not verify stays missing and is re-requested raw.
//!
//! With `--inplace` the writer is the destination file itself, so every
//! write goes through a [`Gate`] that admits chunks in ascending order,
//! and the old content is only ever read above the write cursor.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use iroh::endpoint::{RecvStream, VarInt};
use irsync_proto::chunk::{ChunkRecord, FileDigest, CHUNK_PARAMS};
use irsync_proto::v1::{
    file_entry::Kind, plan_item::Action, receiver_frame::Msg, ChunkBasis, DataChunk,
    DataStreamHeader, FileEntry, Hash, NeedChunks,
};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::Done;
use crate::delta::{decode, encoded_len, Basis, Op, Region, MIN_BLOCK};
use crate::fs::meta::apply_metadata_fd;
use crate::fs::paths::RelPath;
use crate::index::{ChunkHolder, IndexHandle, NewEntry};
use crate::net::frame::read_msg_tapped;
use crate::net::tap::{ConnTap, StreamKind as TapStream, StreamTap};
use crate::part_file::{discard_part, CloneSource, FileWriter, FinalizeError, Verified};
use crate::scan::ScanItem;
use crate::session::control::{ReceiverEv as Ev, ReceiverOut as Out};
use crate::session::engine::{blocking, Ctx};
use crate::session::limits::{basis_wire_len, need_piece, ByteBudget, Held, BASIS_BATCH};
use crate::telemetry::meter::{Activity, Counter, Meter};

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_owned())
}

/// The file's writer. Never held across a network read or anything else
/// that needs the peer (only local disk work), so the main loop may await it.
pub(super) type Slot = Arc<tokio::sync::Mutex<Option<FileWriter>>>;

/// Where a data stream for a file id goes: the current writer generation.
#[derive(Clone)]
pub(super) struct Route {
    pub gen: u32,
    pub slot: Slot,
    /// The chunk list, shared with the file's state and its `Fill`.
    pub digest: Arc<FileDigest>,
    /// Units of delivery still running: one per requested chunk whose data
    /// stream has not ended, plus one for the local-copy task while it runs.
    pub pending: Arc<AtomicUsize>,
    /// The file's session path (events and logs).
    pub path: RelPath,
    /// The old destination file (`DELTA`), held open while bases over it
    /// are out: copies in the sender's operations read from it.
    pub old: Option<Arc<File>>,
    /// The region of `old` signed and offered for each chunk (by our
    /// index): copies are taken from there only (see [`Region`]).
    pub offered: Offered,
    /// `--inplace`: admits writes in ascending chunk order.
    pub gate: Option<Arc<Gate>>,
    /// `APPEND`: the sender's list is the tail only, so its chunk indices
    /// (requests, bases, stream headers) are ours minus this.
    pub idx_base: u32,
    /// The number of the chunk list `digest` is (`NeedChunks.list`).
    pub list: u32,
    /// The data streams routed here, and those of them that ended with the
    /// mark that the source is unchanged, for `list`.
    pub marks: Arc<Marks>,
}

/// Counts a route's data streams and their marks (`DataChunk.unchanged_list`).
#[derive(Default)]
pub(super) struct Marks {
    streams: AtomicUsize,
    marked: AtomicUsize,
}

impl Marks {
    /// Every data stream so far ended with the mark, and there was one: the
    /// sender found its source unchanged after reading each, so the file
    /// may be placed without `MayPlace`. Asked once every chunk is in, so
    /// every stream that delivered one has been counted.
    pub(super) fn all(&self) -> bool {
        let streams = self.streams.load(Ordering::SeqCst);
        streams > 0 && self.marked.load(Ordering::SeqCst) == streams
    }
}

/// The sender's index of our chunk `idx` (see [`Route::idx_base`]).
pub(super) fn sender_idx(base: u32, idx: u32) -> u32 {
    idx - base
}

/// The regions offered as bases, by chunk index; shared by a route's clones.
pub(super) type Offered = Arc<std::sync::Mutex<HashMap<u32, Region>>>;

/// Notes that `wire`, the basis of chunk `idx`, is about to go out.
fn offer(route: &Route, idx: u32, wire: &ChunkBasis) {
    route
        .offered
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(idx, Region::of(wire));
}

pub(super) type Routes = Arc<std::sync::Mutex<HashMap<u64, Route>>>;

/// A chunk one of the receiver's own files holds: its index in the chunk
/// list, the file (absolute) and the chunk's offset in that file.
pub(super) type LocalChunk = (u32, crate::fs::safe::Beneath, u64);

/// A basis to offer for a chunk: its index, and the region of the old file
/// (offset, length) to sign for it.
pub(super) type BasisSpec = (u32, u64, u32);

struct GateState {
    /// The first chunk not yet settled: written, rejected or given up.
    cursor: u32,
    settled: Vec<bool>,
}

/// Orders the writes of an in-place file: a chunk may be written once
/// every chunk before it is settled (so nothing above the cursor has been
/// overwritten yet and forward reads of the old content stay valid), or
/// at any time once it lies below the cursor (a re-sent chunk rewrites a
/// range every forward reference has already passed).
pub(in crate::session) struct Gate {
    state: std::sync::Mutex<GateState>,
    tx: watch::Sender<u32>,
}

const GATE_CLOSED: u32 = u32::MAX;

impl Gate {
    /// A gate for `total` chunks of which `missing` are still to come.
    pub fn new(missing: &[u32], total: usize) -> Gate {
        let mut settled = vec![true; total];
        for &i in missing {
            if let Some(b) = settled.get_mut(i as usize) {
                *b = false;
            }
        }
        let cursor = Self::advance(&settled, 0);
        Gate {
            state: std::sync::Mutex::new(GateState { cursor, settled }),
            tx: watch::channel(cursor).0,
        }
    }

    fn advance(settled: &[bool], mut c: u32) -> u32 {
        while settled.get(c as usize).copied().unwrap_or(false) {
            c += 1;
        }
        c
    }

    /// Waits until chunk `idx` may be written; false once the gate is
    /// closed (the writer was retired).
    pub(crate) async fn admit(&self, idx: u32) -> bool {
        let mut rx = self.tx.subscribe();
        loop {
            let c = *rx.borrow_and_update();
            if c == GATE_CLOSED {
                return false;
            }
            if idx <= c {
                return true;
            }
            if rx.changed().await.is_err() {
                return false;
            }
        }
    }

    /// Chunk `idx` is done with, delivered or not.
    pub fn settle(&self, idx: u32) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(b) = s.settled.get_mut(idx as usize) {
            *b = true;
        }
        if idx == s.cursor {
            s.cursor = Self::advance(&s.settled, s.cursor);
            self.tx.send_replace(s.cursor);
        }
    }

    pub fn close(&self) {
        self.tx.send_replace(GATE_CLOSED);
    }
}

/// The old destination file of a `DELTA`, hashed: its digest and the stat
/// the digest was computed under.
pub(in crate::session) struct OldFile {
    pub digest: FileDigest,
    pub entry: FileEntry,
    pub ctime: (i64, u32),
}

pub(in crate::session) enum Opened {
    /// The `.part` writer and the chunks it still needs.
    Writer(Box<Fill>),
    /// The destination already holds the content (a `DELTA` whose
    /// whole-file hash matches): settled in place by [`settle_identical`].
    Identical { file: File, digest: Arc<FileDigest> },
}

pub(in crate::session) struct Fill {
    pub writer: FileWriter,
    /// Chunks with no local source: to be requested from the sender.
    pub remote: Vec<u32>,
    /// Chunks an indexed file holds: copied while the sender delivers the rest.
    pub local: Vec<LocalChunk>,
    pub digest: Arc<FileDigest>,
    /// Chunks of `remote` to offer a basis for (see [`offer_bases`]).
    pub bases: Vec<BasisSpec>,
    /// The old file the bases are over (set when `bases` is not empty).
    pub old: Option<Arc<File>>,
    /// `--inplace`: the writer is the destination; writes are ordered.
    pub gate: Option<Arc<Gate>>,
    /// See [`Route::idx_base`].
    pub idx_base: u32,
}

/// Picks the chunks of `remote` worth a basis and the old-file region for
/// each: from one chunk length before the chunk to two after, clamped to
/// the old file (from the chunk's own offset on when `forward_only`: in
/// place, bytes below it are already overwritten). Nothing is offered for
/// a file that lost more than half its chunks (a rewrite: the signatures
/// would match nothing) unless it is tiny, for a chunk starting past the
/// old file's end (appended data), or once the regions add up to the old
/// file's size (one cached pass at most; a few chunk lengths at least, so
/// a small file is covered whole).
fn basis_specs(
    chunks: &[ChunkRecord],
    remote: &[u32],
    old_size: u64,
    forward_only: bool,
) -> Vec<BasisSpec> {
    if remote.len() * 2 > chunks.len() && chunks.len() > 2 {
        return Vec::new();
    }
    let budget = old_size.max(3 * u64::from(CHUNK_PARAMS.max));
    let mut specs = Vec::new();
    let mut used = 0u64;
    for &idx in remote {
        let Some(c) = chunks.get(idx as usize) else {
            continue;
        };
        if c.offset >= old_size {
            continue;
        }
        let len = u64::from(c.len);
        let start = if forward_only {
            c.offset
        } else {
            c.offset.saturating_sub(len)
        };
        let end = old_size.min(c.offset + 2 * len);
        let region = end - start;
        if region < 2 * MIN_BLOCK as u64 {
            continue;
        }
        if used + region > budget {
            break;
        }
        used += region;
        specs.push((idx, start, region as u32));
    }
    specs
}

/// Makes sure the destination's current file at `path` has its chunks in
/// the index (a cache hit if it is fresh there, a read otherwise), so a
/// `DELTA` can take them from it. Failures only mean nothing local.
/// Hashes the old destination file (from the index when its row is fresh)
/// so its chunks can be found and its whole-file hash compared.
pub(super) async fn index_old_file(ctx: &Ctx, path: &RelPath) -> Option<OldFile> {
    hash_key(ctx, &ctx.key(path)).await
}

/// Hashes the regular file at index key `key` through the session's
/// hasher (cached when its row is fresh), so its chunks are in the index.
async fn hash_key(ctx: &Ctx, key: &RelPath) -> Option<OldFile> {
    let (base, rel) = (ctx.base.clone(), key.clone());
    let (entry, ctime) = blocking(move || crate::fs::meta::lstat_beneath(&base, &rel))
        .await
        .ok()?;
    if entry.kind() != Kind::Regular {
        return None;
    }
    let item = ScanItem {
        path: key.clone(),
        entry: entry.clone(),
        ctime,
    };
    let since = crate::session::wait_start(&ctx.meter);
    let hashed = ctx.hasher.digest(&item).await;
    crate::session::record_hash_wait(&ctx.meter, since);
    if hashed.is_ok() {
        // The chunk lookup that follows reads the index: wait for the
        // digest to be written there.
        let index = ctx.index().clone();
        let _ = blocking(move || {
            index.flush();
            Ok(())
        })
        .await;
    }
    match hashed {
        Ok(hashed) => Some(OldFile {
            digest: hashed.digest,
            entry,
            ctime,
        }),
        Err(e) => {
            tracing::debug!(?key, error = %e, "hashing failed");
            None
        }
    }
}

/// Before a whole file of `size` bytes is fetched: hashes the destination
/// files of exactly that size the walk found without a fresh index row
/// (up to [`crate::warm::CANDIDATES`]), so the chunk lookup that follows
/// can find a renamed or copied file. Each candidate is tried once per
/// session.
async fn warm_candidates(ctx: &Ctx, size: u64) {
    let keys = ctx.cold.take(size);
    if keys.is_empty() {
        return;
    }
    futures_util::future::join_all(keys.iter().map(|key| async move {
        if hash_key(ctx, key).await.is_some() {
            ctx.hooks.event("warm", key);
        }
    }))
    .await;
}

/// Opens the destination if it is still the file `old` was hashed from:
/// same size, mtime, ctime, device and inode.
async fn unchanged_file(ctx: &Ctx, key: &RelPath, old: &OldFile) -> Option<File> {
    let (base, local) = (ctx.base.clone(), ctx.local_key(key));
    let (entry, ctime) = (old.entry.clone(), old.ctime);
    blocking(move || {
        // No symlink followed on the way: what is read here is signed and
        // offered to the sender as the old file.
        let file = crate::fs::safe::open_regular_beneath(&base, &local)?;
        let m = crate::platform::file_metadata(&file)?;
        let same = m.size == entry.size
            && m.mtime == (entry.mtime_sec, entry.mtime_nsec)
            && m.ctime == ctime
            && (m.dev, m.ino) == (entry.dev, entry.inode);
        Ok(same.then_some(file))
    })
    .await
    .ok()
    .flatten()
}

/// Opens the `.part` writer (adopting earlier progress) and sorts the
/// chunks still missing into those an indexed local file holds and those
/// the sender has to deliver. Nothing is copied here: the request for the
/// remote set should go out before the local copies start.
///
/// A `DELTA` whose old file hashes to the chunk list's whole-file hash
/// needs no `.part` at all: it is returned as [`Opened::Identical`].
///
/// `prehash`: the planner's early hashing of the old file (`DELTA`), awaited
/// rather than repeated.
pub(super) async fn open_writer(
    ctx: Arc<Ctx>,
    path: RelPath,
    action: Action,
    prehash: Option<JoinHandle<Option<OldFile>>>,
    mut digest: Arc<FileDigest>,
    sparse: bool,
) -> io::Result<Opened> {
    #[cfg(feature = "test-hooks")]
    if let Some(e) = ctx.hooks.failure(crate::session::Step::Open, &path) {
        return Err(e);
    }
    // The writer works on index keys under the index root, so its partial
    // record is keyed like every other index row; the file lands at the same place.
    let key = ctx.key(&path);
    // The old file's size, when there is one to offer bases over; its
    // descriptor and chunk list when it is still the file that was hashed.
    let mut old_size = None;
    let mut old_file: Option<Arc<File>> = None;
    let mut old_digest: Option<FileDigest> = None;
    // The old file's hash: the planner's early start, or now.
    let mut old = None;
    if matches!(action, Action::Delta | Action::Append) {
        old = match prehash {
            Some(h) => h.await.ok().flatten(),
            None => index_old_file(&ctx, &path).await,
        };
    }
    if action == Action::Delta {
        let same = old
            .as_ref()
            .filter(|o| o.digest.size == digest.size && o.digest.hash == digest.hash);
        #[cfg(feature = "test-hooks")]
        if same.is_some() {
            if let Some(h) = &ctx.hooks.before_identical_check {
                h(&path).await;
            }
        }
        // The old file, still the one that was hashed: the source of a
        // clone for the `.part`, of the bases, and settled in place when
        // the content is already there.
        if let Some(o) = &old {
            if let Some(file) = unchanged_file(&ctx, &key, o).await {
                // Settled in place, the metadata would reach every other name
                // of a linked old file: it is rebuilt from itself instead.
                if same.is_some() && o.entry.nlink <= 1 {
                    return Ok(Opened::Identical { file, digest });
                }
                old_file = Some(Arc::new(file));
            } else {
                tracing::debug!(?path, "destination changed since it was hashed");
            }
        }
        old_size = old.as_ref().map(|o| o.entry.size);
        old_digest = old.take().map(|o| o.digest);
    }
    // An `APPEND` list covers the tail only: the old file, which must
    // still be the planned prefix, supplies the rest of the list and its
    // bytes; the whole-file hash is folded here, not checked.
    let mut verify_whole = true;
    let mut idx_base = 0u32;
    if action == Action::Append {
        let from = digest.chunks.first().map_or(digest.size, |c| c.offset);
        let basis = match old.take() {
            Some(o) if o.digest.size == from && o.entry.size == from => o,
            _ => return Err(invalid("append: destination is not the planned prefix")),
        };
        let Some(file) = unchanged_file(&ctx, &key, &basis).await else {
            return Err(invalid("append: destination changed since it was planned"));
        };
        let mut chunks = basis.digest.chunks.clone();
        idx_base = chunks.len() as u32;
        chunks.extend_from_slice(&digest.chunks);
        digest = Arc::new(FileDigest {
            size: digest.size,
            hash: [0; 32],
            chunks,
        });
        ctx.hooks.event("append", &path);
        old_size = Some(from);
        old_file = Some(Arc::new(file));
        old_digest = Some(basis.digest);
        verify_whole = false;
    }
    let (base, rel, index, pd, activity, meter) = (
        ctx.base.clone(),
        key.clone(),
        ctx.index().clone(),
        ctx.partial_dir_from_base(),
        ctx.activity.clone(),
        Some(ctx.meter.clone()),
    );
    let expected = digest.clone();
    let (clone_file, clone_digest) = (old_file.clone(), old_digest);
    let inplace = ctx.opts.inplace && matches!(action, Action::Delta | Action::Append);
    // Same-size files not hashed yet may hold the chunks: hashed first, so
    // the lookup below finds them.
    let reuse = ctx.opts.reuse_local;
    if reuse && action == Action::Whole && !digest.chunks.is_empty() {
        warm_candidates(&ctx, digest.size).await;
    }
    let lookup_base = ctx.base.clone();
    #[cfg(feature = "test-hooks")]
    let busy_wait = ctx.hooks.part_busy_wait;
    // The writer, and where its missing chunks can be copied from, in one
    // blocking call.
    let open = move || {
        let clone = match (&clone_file, &clone_digest) {
            (Some(file), Some(digest)) => Some(CloneSource { file, digest }),
            _ => None,
        };
        let w = match clone {
            // In place needs the old file as hashed; otherwise a `.part`.
            Some(old) if inplace => FileWriter::open_inplace(
                &base,
                &rel,
                &expected,
                index.clone(),
                activity,
                meter,
                old,
            ),
            clone => FileWriter::open_from(
                &base,
                &rel,
                &expected,
                pd.as_ref(),
                index.clone(),
                activity,
                meter,
                clone,
            ),
        }?;
        let wanted: Vec<(u32, [u8; 32])> = w
            .missing_chunks()
            .into_iter()
            .map(|i| (i, expected.chunks[i as usize].hash))
            .collect();
        let found = if wanted.is_empty() {
            Ok(Vec::new())
        } else if reuse {
            local_sources(&index, &lookup_base, &wanted)
        } else {
            // `--no-rename-detection`: no other local file is a source.
            Ok(wanted.iter().map(|&(i, _)| (i, None)).collect())
        };
        Ok((w, found))
    };
    let (mut w, found) = blocking(move || {
        #[cfg(feature = "test-hooks")]
        return crate::part_file::with_busy_wait(busy_wait, open);
        #[cfg(not(feature = "test-hooks"))]
        open()
    })
    .await?;
    if w.cloned() {
        ctx.hooks.event("clone", &path);
    }
    if w.inplace() {
        ctx.hooks.event("inplace", &path);
    }
    w.set_sparse(sparse);
    w.set_verify_whole(verify_whole);
    w.set_sync(ctx.opts.fsync);
    #[cfg(feature = "test-hooks")]
    if ctx
        .hooks
        .failure(crate::session::Step::Write, &path)
        .is_some()
    {
        if let Some(&i) = w.missing_chunks().first() {
            w.fail_write_at(i, 0);
        }
    }
    let (mut remote, mut local) = (Vec::new(), Vec::new());
    match found {
        Ok(found) => {
            for (idx, hit) in found {
                match hit {
                    // In place, the file's own bytes below the chunk
                    // are gone by the time it is written.
                    Some((p, off))
                        if w.inplace() && p == key && off < digest.chunks[idx as usize].offset =>
                    {
                        remote.push(idx)
                    }
                    Some((p, off)) => {
                        let from = crate::fs::safe::Beneath::new(&ctx.base, ctx.local_key(&p));
                        local.push((idx, from, off))
                    }
                    None => remote.push(idx),
                }
            }
        }
        Err(e) => {
            tracing::warn!(?path, error = %e, "chunk lookup failed");
            remote = w.missing_chunks();
        }
    }
    let mut bases = match old_size {
        // A chunk partly written by an earlier connection continues raw
        // from where it stopped: no basis for it.
        Some(size) if !remote.is_empty() => {
            let unheld: Vec<u32> = remote
                .iter()
                .copied()
                .filter(|&i| w.held_bytes(i) == 0)
                .collect();
            basis_specs(&digest.chunks, &unheld, size, w.inplace())
        }
        _ => Vec::new(),
    };
    let gate = w
        .inplace()
        .then(|| Arc::new(Gate::new(&w.missing_chunks(), digest.chunks.len())));
    let mut old = old_file;
    if !bases.is_empty() && old.is_none() {
        let (base, local) = (ctx.base.clone(), ctx.local_key(&key));
        match blocking(move || crate::fs::safe::open_regular_beneath(&base, &local)).await {
            Ok(f) => old = Some(Arc::new(f)),
            Err(e) => {
                tracing::debug!(?path, error = %e, "old file not opened; no bases");
                bases.clear();
            }
        }
    }
    Ok(Opened::Writer(Box::new(Fill {
        writer: w,
        remote,
        local,
        digest,
        bases,
        old,
        gate,
        idx_base,
    })))
}

/// Signs each region in `specs` from the old file and sends it as a
/// `ChunkBasis`, then requests the chunks `request` (those of the specs,
/// or in place every remote chunk, so that one request is ascending). The
/// request always goes out: a basis that could not be computed just means
/// a raw chunk. The sender uses each basis for the request that follows
/// it and drops it.
///
/// Bases are held under the session's basis budget (`budget`, see
/// [`BASIS_BUDGET`](crate::session::limits::BASIS_BUDGET)) from being sent until
/// their request is queued. They go out in batches of at most
/// [`BASIS_BATCH`], each followed by the request for its chunks; a basis
/// that does not fit first requests the batch so far, which frees its
/// bytes without anything from the peer, and only then waits for room. In
/// place, the one ascending request comes last, so nothing could be freed
/// before it: a basis that does not fit now is not offered (its chunk goes
/// raw), and nothing waits for the budget.
///
/// Every frame is paced (`Out::send_paced`): a mostly rewritten large
/// file signs bases at disk speed, so a slow link stalls this task instead
/// of the queue growing. It holds no lock while it waits (see [`Slot`]),
/// and what it holds of the budget goes back however it ends, dropped
/// included (see [`Held`]). Once the file's writer is retired (a new chunk
/// list, a failure) its bases are stale: the task stops before signing
/// another or waiting for room for one (see [`retired`]).
#[allow(clippy::too_many_arguments)]
pub(super) async fn offer_bases(
    ctx: Arc<Ctx>,
    out: Out,
    route: Route,
    old: Arc<File>,
    specs: Vec<BasisSpec>,
    request: Vec<u32>,
    file_id: u64,
    budget: Arc<ByteBudget>,
) {
    let held = Held::new(budget);
    if route.gate.is_some() {
        offer_in_place(ctx, out, route, old, specs, request, file_id, held).await;
    } else {
        offer_batched(ctx, out, route, old, specs, request, file_id, held).await;
    }
}

/// [`offer_bases`] for a new file: bases in batches, each followed by its
/// request, then the request for the rest.
#[allow(clippy::too_many_arguments)]
async fn offer_batched(
    ctx: Arc<Ctx>,
    out: Out,
    route: Route,
    old: Arc<File>,
    specs: Vec<BasisSpec>,
    request: Vec<u32>,
    file_id: u64,
    // The bytes of the bases sent and not yet requested.
    mut held: Held,
) {
    let mut batch: Vec<u32> = Vec::new();
    // Chunks a batch requested; the last request has the rest.
    let mut batched: HashSet<u32> = HashSet::new();
    for spec in specs {
        if retired(&route) {
            break;
        }
        let wire = match sign(&ctx, &old, &route, file_id, spec).await {
            Ok(Some(wire)) => wire,
            Ok(None) => continue,
            Err(()) => break,
        };
        let n = basis_wire_len(&wire);
        if batch.len() == BASIS_BATCH || !held.try_take(n) {
            if !batch.is_empty() {
                if !request_chunks(&out, &route, file_id, &batch, &mut held).await {
                    return;
                }
                batch.clear();
            }
            if retired(&route) {
                break;
            }
            // Holding nothing: others free what this waits for.
            held.take(n).await;
        }
        offer(&route, spec.0, &wire);
        out.send_paced(Msg::ChunkBasis(wire)).await;
        ctx.hooks.event("basis", &route.path);
        batch.push(spec.0);
        batched.insert(spec.0);
    }
    #[cfg(feature = "test-hooks")]
    if let Some(h) = &ctx.hooks.after_bases {
        h(&route.path).await;
    }
    if !batch.is_empty() && !request_chunks(&out, &route, file_id, &batch, &mut held).await {
        return;
    }
    // The rest, raw (always sent, even empty), in pieces that fit a frame.
    let rest: Vec<u32> = request
        .into_iter()
        .filter(|i| !batched.contains(i))
        .collect();
    for piece in pieces(&rest, need_piece(&ctx.hooks)) {
        if !request_chunks(&out, &route, file_id, piece, &mut held).await {
            return;
        }
    }
}

/// [`offer_bases`] in place: the one ascending request, in pieces that fit
/// a frame, each after the bases of its chunks. Each request takes every
/// basis the sender holds for the file, so a basis sent before an earlier
/// piece would be dropped unused. A piece's bases are signed once the
/// pieces before it are requested, which is safe: the writes are ordered,
/// so none has reached this piece's first chunk, and a basis region starts
/// at its chunk (`forward_only`).
#[allow(clippy::too_many_arguments)]
async fn offer_in_place(
    ctx: Arc<Ctx>,
    out: Out,
    route: Route,
    old: Arc<File>,
    specs: Vec<BasisSpec>,
    request: Vec<u32>,
    file_id: u64,
    mut held: Held,
) {
    let pieces = pieces(&request, need_piece(&ctx.hooks));
    let last = pieces.len() - 1;
    // The specs follow the request's order (a subsequence of it).
    let mut specs = specs.into_iter().peekable();
    let mut signing = true;
    for (k, piece) in pieces.into_iter().enumerate() {
        for &idx in piece {
            while let Some(spec) = specs.next_if(|s| s.0 == idx) {
                signing = signing && !retired(&route);
                if !signing {
                    continue;
                }
                match sign(&ctx, &old, &route, file_id, spec).await {
                    Ok(Some(wire)) => {
                        // No room: the chunk goes raw. Nothing waits here,
                        // since only this task's own request frees room.
                        if held.try_take(basis_wire_len(&wire)) {
                            offer(&route, idx, &wire);
                            out.send_paced(Msg::ChunkBasis(wire)).await;
                            ctx.hooks.event("basis", &route.path);
                        }
                    }
                    Ok(None) => {}
                    Err(()) => signing = false,
                }
            }
        }
        #[cfg(feature = "test-hooks")]
        if k == last {
            if let Some(h) = &ctx.hooks.after_bases {
                h(&route.path).await;
            }
        }
        #[cfg(not(feature = "test-hooks"))]
        let _ = (k, last);
        if !request_chunks(&out, &route, file_id, piece, &mut held).await {
            return;
        }
    }
}

/// `chunks` in pieces of at most `piece`; none at all as one empty piece
/// (an empty request still goes out).
fn pieces(chunks: &[u32], piece: usize) -> Vec<&[u32]> {
    if chunks.is_empty() {
        return vec![chunks];
    }
    chunks.chunks(piece).collect()
}

/// Signs the basis of chunk `idx` over `len` bytes of the old file at
/// `offset`, as it goes on the wire; `None` for a region without a whole
/// block, `Err` when reading the old file fails (no more bases for it).
async fn sign(
    ctx: &Ctx,
    old: &Arc<File>,
    route: &Route,
    file_id: u64,
    (idx, offset, len): BasisSpec,
) -> Result<Option<ChunkBasis>, ()> {
    let (f, meter) = (old.clone(), ctx.meter.clone());
    let basis = blocking(move || {
        let _timed = meter.start(Activity::Read);
        let mut buf = vec![0u8; len as usize];
        crate::platform::read_exact_at(&f, &mut buf, offset)?;
        meter.add(Counter::DiskRead, u64::from(len));
        Ok(Basis::sign(offset, &buf))
    })
    .await;
    ctx.activity.fetch_add(1, Ordering::Relaxed);
    match basis {
        Ok(b) if b.blocks() > 0 => Ok(Some(b.to_wire(file_id, sender_idx(route.idx_base, idx)))),
        Ok(_) => Ok(None),
        Err(e) => {
            tracing::debug!(path = ?route.path, idx, error = %e, "reading the old file for a basis failed");
            Err(())
        }
    }
}

/// Whether the file's writer was retired: its bases are no longer wanted.
/// Never waits: a slot someone else holds (for local disk work, see
/// [`Slot`]) counts as current, and the request that ends the task checks
/// again (see [`request_chunks`]).
fn retired(route: &Route) -> bool {
    route.slot.try_lock().is_ok_and(|w| w.is_none())
}

/// Queues the request for `chunks` once the writer has room for it, then
/// gives back `held`, the bases it uses: the sender drops them on reading
/// it. A writer retired meanwhile (new chunk list, failure) has nothing to
/// request, so it returns false; if bases are out, an empty request still
/// makes the sender drop them (see `SenderRole::on_need`) before their
/// bytes go back, so the sender never holds more than this side counts.
async fn request_chunks(
    out: &Out,
    route: &Route,
    file_id: u64,
    chunks: &[u32],
    held: &mut Held,
) -> bool {
    let need = out
        .reserve(Msg::Need(NeedChunks {
            file_id,
            chunk_idx: chunks
                .iter()
                .map(|&i| sender_idx(route.idx_base, i))
                .collect(),
            // Chunks with a basis are never partly written (see
            // `open_writer`), nor is a chunk in place; the raw ones go
            // with what is held through `Receiver::send_need`.
            held: Default::default(),
            list: route.list,
        }))
        .await;
    // Checked after the wait for room, and the lock let go before queueing.
    let current = route.slot.lock().await.is_some();
    if current {
        need.send();
    } else if held.bytes() > 0 {
        drop(need);
        out.send_paced(Msg::Need(NeedChunks {
            file_id,
            chunk_idx: Vec::new(),
            held: Default::default(),
            list: route.list,
        }))
        .await;
    }
    held.release();
    current
}

/// Rebuilds chunk `idx` from the sender's operations against the old file.
async fn rebuild(
    route: &Route,
    idx: usize,
    ops: Vec<Op>,
    meter: Arc<Meter>,
) -> io::Result<Vec<u8>> {
    let old = route
        .old
        .clone()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "operations without a basis"))?;
    let len = route
        .digest
        .chunks
        .get(idx)
        .map(|c| c.len as usize)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "chunk index out of range"))?;
    // Only from the blocks this side signed for the chunk.
    let region = route
        .offered
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(idx as u32))
        .copied()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "operations for a chunk no basis was offered for",
            )
        })?;
    region.admit(&ops)?;
    blocking(move || {
        // Rebuilding mixes disk reads with literal bytes; all of it is the read side of the chunk.
        let _timed = meter.start(Activity::Read);
        decode(&ops, len, &mut |off, buf| {
            meter.add(Counter::DiskRead, buf.len() as u64);
            crate::platform::read_exact_at(&old, buf, off)
        })
    })
    .await
}

/// Settles a `DELTA` file whose destination already holds the content:
/// applies the sender's metadata to it in place, discards a leftover
/// `.part`, and records it in the index with the digest the sender gave.
/// Like a placed file, only once the sender has said its source is
/// unchanged (`PlaceVerdict`).
pub(super) async fn settle_identical(
    ctx: Arc<Ctx>,
    file: File,
    path: RelPath,
    entry: FileEntry,
    digest: Arc<FileDigest>,
) -> Result<(), FinalizeError> {
    #[cfg(feature = "test-hooks")]
    if let Some(e) = ctx.hooks.failure(crate::session::Step::Commit, &path) {
        return Err(e.into());
    }
    let apply = ctx.apply_opts(&entry);
    let (base, key, index, pd) = (
        ctx.base.clone(),
        ctx.key(&path),
        ctx.index().clone(),
        ctx.partial_dir_from_base(),
    );
    blocking(move || {
        if let Err(e) = discard_part(&base, &key, pd.as_ref(), &index) {
            tracing::warn!(?key, error = %e, "discarding a stale partial file failed");
        }
        apply_metadata_fd(&file, &entry, &apply)
    })
    .await?;
    record(&ctx, &path, &digest, digest.hash, None).await;
    Ok(())
}

/// Reads `len` bytes at `offset` of `from` (a regular file, never a
/// symlink, and reached through none below its root).
async fn read_local(
    from: crate::fs::safe::Beneath,
    offset: u64,
    len: u32,
    meter: Arc<Meter>,
) -> io::Result<Vec<u8>> {
    blocking(move || {
        let _timed = meter.start(Activity::Read);
        let mut buf = vec![0u8; len as usize];
        crate::platform::read_exact_at(
            &crate::fs::safe::open_regular_beneath(&from.root, &from.rel)?,
            &mut buf,
            offset,
        )?;
        meter.add(Counter::DiskRead, u64::from(len));
        Ok(buf)
    })
    .await
}

/// Fills `local` chunks from the receiver's own files while the sender
/// delivers the rest. Each copy is verified like a network chunk; one that
/// no longer matches stays missing and is re-requested once every unit of
/// the request has ended. Counts as one unit of the file's request.
/// `alone`: the sender delivers none of the file's chunks, so nothing else
/// waits for the writer lock.
pub(super) async fn copy_local_chunks(
    ctx: Arc<Ctx>,
    route: Route,
    local: Vec<LocalChunk>,
    alone: bool,
    events: mpsc::UnboundedSender<Ev>,
    file_id: u64,
) {
    for (idx, from, offset) in local {
        #[cfg(feature = "test-hooks")]
        if let Some(d) = ctx.hooks.slow_local_copy {
            tokio::time::sleep(d).await;
        }
        let Some(len) = route.digest.chunks.get(idx as usize).map(|c| c.len) else {
            continue;
        };
        // Read outside the writer lock while network streams write into
        // the file; alone, read and write in one blocking call under it.
        let data = if alone {
            None
        } else {
            match read_local(from.clone(), offset, len, ctx.meter.clone()).await {
                Ok(d) => Some(d),
                Err(e) => {
                    tracing::debug!(from = ?from, idx, error = %e, "local copy failed");
                    settle(&route, idx);
                    continue;
                }
            }
        };
        if let Some(g) = &route.gate {
            if !g.admit(idx).await {
                break;
            }
        }
        let mut guard = route.slot.lock().await;
        let Some(w) = guard.as_mut() else {
            break; // The writer was retired (new chunk list, failure).
        };
        let res = match &data {
            Some(data) => write_into(&ctx, &route, w, idx, data, false).await,
            None => {
                let was_open = w.is_open();
                let res = w.copy_local(idx, &from, offset).await;
                if !was_open && w.is_open() {
                    ctx.hooks.event("open", &route.path);
                }
                res
            }
        };
        if let Err(e) = res {
            // Stale bytes never verify; any failure leaves the chunk
            // missing for the follow-up request.
            tracing::debug!(from = ?from, idx, error = %e, "local copy rejected");
        }
        settle(&route, idx);
    }
    ctx.hooks.event("copied", &route.path);
    finish_unit(&ctx, &route, &events, file_id, 1).await;
}

/// A chunk index and the indexed file and offset holding it, if any.
type ChunkHit = (u32, Option<(RelPath, u64)>);

/// Indexed files holding a chunk read from the index in one go after the
/// first; they are checked in order up to the first still the indexed file.
/// The first is read alone: it nearly always is.
const SOURCES_PER_PAGE: usize = 16;

/// Where each of the `wanted` chunks (index, hash) can be copied from
/// locally, per the index under `base`. A source file that is gone or was
/// replaced (another inode or size than indexed) is passed over for the
/// next file holding the chunk, and queued to be dropped from the index,
/// so no copy is planned from it; bytes changed in place are still caught
/// when the copied chunk is verified.
fn local_sources(
    index: &IndexHandle,
    base: &Path,
    wanted: &[(u32, [u8; 32])],
) -> io::Result<Vec<ChunkHit>> {
    let mut hits: Vec<_> = wanted.iter().map(|&(i, _)| (i, None)).collect();
    // The chunks still without a source, each with the entry id of the
    // last holder looked at (the index's cursor for the next page).
    let mut todo: Vec<(usize, Option<i64>)> = (0..wanted.len()).map(|k| (k, None)).collect();
    // Whether each source looked at is still the file the index describes,
    // by the inode and size it described (a file this session records at a
    // path judged gone is looked at afresh).
    let mut live: HashMap<(RelPath, u64, u64), bool> = HashMap::new();
    while !todo.is_empty() {
        // On a read connection: the next page of candidates.
        let pages = index
            .read(|r| {
                todo.iter()
                    .map(|(k, after)| {
                        let len = if after.is_some() { SOURCES_PER_PAGE } else { 1 };
                        let page = r.find_chunks(&wanted[*k].1, *after, len)?;
                        Ok((*k, len, page))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(io::Error::other)?;
        todo.clear();
        for (k, len, page) in pages {
            // The candidates in order, up to the first still on disk.
            for h in &page {
                let key = (h.path.clone(), h.inode, h.size);
                let ok = *live.entry(key).or_insert_with(|| {
                    let ok = still_indexed(base, h);
                    if !ok {
                        tracing::debug!(path = ?h.path, "local source gone; dropped from the index");
                        index.queue_removal(h.path.clone(), h.inode, h.size);
                    }
                    ok
                });
                if ok {
                    hits[k].1 = Some((h.path.clone(), h.offset));
                    break;
                }
            }
            // Every candidate on the page is gone: the next page. The
            // cursor only moves forward, so this ends.
            if hits[k].1.is_none() && page.len() == len {
                todo.push((k, page.last().map(|h| h.entry_id)));
            }
        }
    }
    Ok(hits)
}

/// Whether the file at `h.path` under `base` is still the regular file the
/// index describes, by inode and size. No symlink below `base` is followed
/// on the way: a file behind one is not a source.
fn still_indexed(base: &Path, h: &ChunkHolder) -> bool {
    crate::fs::safe::Beneath::new(base, h.path.clone())
        .lstat()
        .is_ok_and(|st| {
            st.kind == crate::platform::Kind::File && st.ino == h.inode && st.size == h.size
        })
}

/// Writes a chunk, from the sender (`remote`) or a local file, into the
/// file's current writer, noting the `.part` open a first write performs.
async fn write_into(
    ctx: &Ctx,
    route: &Route,
    w: &mut FileWriter,
    idx: u32,
    data: &[u8],
    remote: bool,
) -> io::Result<()> {
    let was_open = w.is_open();
    let res = if remote {
        w.write_chunk(idx, data).await
    } else {
        w.write_copied(idx, data).await
    };
    if !was_open && w.is_open() {
        ctx.hooks.event("open", &route.path);
    }
    res
}

/// In place: chunk `idx` is done with (written, rejected or given up).
fn settle(route: &Route, idx: u32) {
    if let Some(g) = &route.gate {
        g.settle(idx);
    }
}

/// Accounts `units` of the file's request as ended, delivered or not, and
/// reports the file ready (every chunk verified on disk) or drained (every
/// unit ended with chunks still missing). Whichever unit ends last makes
/// the report; a retired writer means the file is no longer ours to report.
async fn finish_unit(
    #[cfg_attr(not(feature = "test-hooks"), allow(unused_variables))] ctx: &Ctx,
    route: &Route,
    events: &mpsc::UnboundedSender<Ev>,
    file_id: u64,
    units: usize,
) {
    let before = route
        .pending
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |p| {
            Some(p.saturating_sub(units))
        })
        .unwrap_or(0);
    let drained = before <= units;
    let mut guard = route.slot.lock().await;
    let Some(complete) = guard.as_ref().map(|w| w.missing_chunks().is_empty()) else {
        return;
    };
    if complete {
        if let Some(writer) = guard.take() {
            drop(guard);
            #[cfg(feature = "test-hooks")]
            ctx.hooks
                .held(crate::session::Step::Report, &route.path)
                .await;
            let _ = events.send(Ev::Recv(Done::Ready {
                file_id,
                gen: route.gen,
                writer: Box::new(writer),
                marked: route.marks.all(),
            }));
        }
    } else if drained {
        drop(guard);
        #[cfg(feature = "test-hooks")]
        ctx.hooks
            .held(crate::session::Step::Report, &route.path)
            .await;
        let _ = events.send(Ev::Recv(Done::Drained {
            file_id,
            gen: route.gen,
        }));
    }
}

/// Verifies the file (see [`FileWriter::verify`]); nothing is placed yet.
pub(super) async fn verify(
    ctx: Arc<Ctx>,
    w: FileWriter,
    path: RelPath,
) -> Result<Verified, FinalizeError> {
    #[cfg(feature = "test-hooks")]
    if let Some(e) = ctx.hooks.failure(crate::session::Step::Verify, &path) {
        return Err(e.into());
    }
    #[cfg(feature = "test-hooks")]
    let mut w = w;
    #[cfg(feature = "test-hooks")]
    if let Some(d) = ctx.hooks.slow_finalize {
        w.slow_finalize(d);
    }
    if !w.is_open() {
        // Nothing was ever written (an empty file): verifying opens it.
        ctx.hooks.event("open", &path);
    }
    let v = w.verify().await?;
    if ctx.opts.fsync {
        ctx.hooks.event("fsync", &path);
    }
    Ok(v)
}

/// Places a verified file, then records it (with the digest the sender
/// gave) in the index so later sessions can quick-check and reuse it.
pub(super) async fn commit(
    ctx: Arc<Ctx>,
    v: Verified,
    path: RelPath,
    entry: FileEntry,
    digest: Arc<FileDigest>,
) -> Result<(), FinalizeError> {
    #[cfg(feature = "test-hooks")]
    if let Some(e) = ctx.hooks.failure(crate::session::Step::Commit, &path) {
        return Err(e.into());
    }
    let apply = ctx.apply_opts(&entry);
    let placed = v.commit(&entry, &apply).await?;
    ctx.hooks.event("placed", &path);
    #[cfg(feature = "test-hooks")]
    if let Some(d) = ctx.hooks.slow_place {
        tokio::time::sleep(d).await;
    }
    record(&ctx, &path, &digest, placed.hash, placed.stat).await;
    Ok(())
}

/// Records the placed file in the index with its chunk list and whole-file
/// hash (the sender's, or for an `APPEND` the one folded from the bytes),
/// so later sessions can quick-check and reuse it. `stat` is the file's
/// entry as read when it was placed; without it the path is looked at.
async fn record(
    ctx: &Ctx,
    path: &RelPath,
    digest: &FileDigest,
    hash: [u8; 32],
    stat: Option<(FileEntry, (i64, u32))>,
) {
    let (base, key, index, mut digest) = (
        ctx.base.clone(),
        ctx.key(path),
        ctx.index().clone(),
        digest.clone(),
    );
    digest.hash = hash;
    if let Some(stat) = stat {
        queue_record(&index, key, digest, stat);
        return;
    }
    let rec = blocking(move || {
        let stat = crate::fs::meta::lstat_beneath(&base, &key)?;
        queue_record(&index, key, digest, stat);
        Ok(())
    })
    .await;
    if let Err(e) = rec {
        tracing::warn!(error = %e, "recording received file in the index failed");
    }
}

/// Queues the index entry of a placed file: `stat` with the whole-file
/// hash and chunk list of `digest`, unless the sizes disagree (the file
/// changed since).
fn queue_record(
    index: &IndexHandle,
    key: RelPath,
    digest: FileDigest,
    (mut e, ctime): (FileEntry, (i64, u32)),
) {
    if e.size != digest.size {
        return;
    }
    e.whole_hash = Some(Hash {
        bytes: digest.hash.to_vec(),
    });
    index.queue_entry(NewEntry {
        path: key,
        entry: e,
        ctime,
        digest: Some(digest),
    });
}

/// Chunk count of a data stream's range, if it lines up with the chunk
/// list, and where in its first chunk it starts (bytes the receiver held of
/// it, `NeedChunks.held`).
fn range_len(
    chunks: &[ChunkRecord],
    first: usize,
    offset: u64,
    length: u64,
) -> Option<(usize, u32)> {
    let start = chunks.get(first)?;
    let skip = offset.checked_sub(start.offset)?;
    if skip >= u64::from(start.len) || length == 0 {
        return None;
    }
    // Bytes of the range up to the end of each chunk.
    let mut sum = 0u64;
    for (k, c) in chunks[first..].iter().enumerate() {
        sum += u64::from(c.len) - if k == 0 { skip } else { 0 };
        if sum == length {
            return Some((k + 1, skip as u32));
        }
        if sum > length {
            return None;
        }
    }
    None
}

/// Reads one data stream into the current writer of its file. Chunks are
/// verified one by one; a stream that ends early (EOF or reset) leaves its
/// remaining chunks missing, so the file can never complete from it. Every
/// stream routed to a file is accounted against the file's pending request,
/// whatever way it ends, so the request always drains.
async fn read_stream(
    ctx: Arc<Ctx>,
    routes: Routes,
    events: mpsc::UnboundedSender<Ev>,
    bytes: Arc<AtomicU64>,
    mut s: RecvStream,
) {
    let _open = ctx.meter.hold("irsync_streams_open");
    let tap = ConnTap::of(&ctx.conn).stream(TapStream::Data, u64::from(s.id()));
    let header = {
        let _recv = ctx.meter.start(Activity::Recv);
        read_msg_tapped(&mut s, &tap).await
    };
    // A stream that ends before its header (reset, or cut short) cannot be
    // traced to its file, so its chunks are not accounted here and the
    // file's request does not drain. The sender makes up for it (#655): it
    // ends a stream early only when sending it failed, which leads to a
    // retry (`WithdrawChunkList` and a new chunk list) or a `SourceError`
    // for the file, or when it aborts the send because the receiver already
    // acknowledged the file. A stream dropped any other way would stall its
    // file until the connection times out.
    let header: DataStreamHeader = match header {
        Ok(Some(h)) => {
            ctx.stream_bytes.received(&h);
            h
        }
        Ok(None) => return,
        Err(e) => {
            tracing::debug!(error = %e, "data stream without header");
            return stop(&mut s, 1);
        }
    };
    if header.session_id != ctx.session_id {
        tracing::warn!(file_id = header.file_id, "data stream for another session");
        return stop(&mut s, 1);
    }
    let file_id = header.file_id;
    let route = routes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&file_id)
        .cloned();
    let Some(route) = route else {
        tracing::debug!(file_id, "data stream for a file not being received");
        // Code 0 tells the sender this is no failure (see `data_stream.rs`).
        return stop(&mut s, 0);
    };
    #[cfg(feature = "test-hooks")]
    if let Some(h) = &ctx.hooks.after_stream_header {
        h(&route.path).await;
    }
    let accounted = read_range(&ctx, &route, &events, &bytes, &header, &mut s, &tap).await;
    // This stream's range is accounted for, delivered or not.
    finish_unit(&ctx, &route, &events, file_id, accounted).await;
}

fn stop(s: &mut RecvStream, code: u32) {
    let _ = s.stop(VarInt::from_u32(code));
}

/// Writes the stream's chunks; returns how many requested chunks the stream
/// accounts for (all outstanding ones when its range is unusable).
async fn read_range(
    ctx: &Ctx,
    route: &Route,
    events: &mpsc::UnboundedSender<Ev>,
    bytes: &AtomicU64,
    header: &DataStreamHeader,
    s: &mut RecvStream,
    tap: &StreamTap,
) -> usize {
    let file_id = header.file_id;
    route.marks.streams.fetch_add(1, Ordering::SeqCst);
    let first = header.first_chunk_idx as usize + route.idx_base as usize;
    let Some((n, skip)) = range_len(&route.digest.chunks, first, header.offset, header.length)
    else {
        tracing::warn!(file_id, "data stream range does not match the chunk list");
        stop(s, 1);
        return usize::MAX;
    };
    // Elsewhere than in place, each piece of a chunk goes into the `.part`
    // as it arrives (`FileWriter::write_piece`), so a connection that
    // drops mid-chunk leaves them for the next request to continue from.
    // In place only verified bytes may reach the file: the pieces are
    // gathered and the chunk written once checked, as a whole.
    let pieces = route.gate.is_none();
    if skip > 0 && !pieces {
        tracing::warn!(file_id, "data stream starts inside a chunk in place");
        stop(s, 1);
        return usize::MAX;
    }
    // Chunks whose frames all arrived.
    let mut arrived = 0;
    // The sender broke the protocol: the stream is stopped with code 1.
    let mut broken = false;
    'chunks: for k in 0..n {
        let idx = (first + k) as u32;
        let len = route.digest.chunks[first + k].len;
        let start = if k == 0 { skip } else { 0 };
        let mut at = start;
        // In place: the chunk's bytes, gathered.
        let mut whole: Vec<u8> = Vec::new();
        // Operations instead of bytes: the rebuilt chunk, if the rebuild worked.
        let mut rebuilt: Option<Option<Vec<u8>>> = None;
        // The pieces so far went into the writer (one it rejected is not
        // completed, and the chunk stays missing).
        let mut kept = true;
        while at < len {
            let frame = {
                let _recv = ctx.meter.start(Activity::Recv);
                read_msg_tapped::<DataChunk, _>(s, tap).await
            };
            let frame = match frame {
                Ok(Some(c)) => {
                    ctx.stream_bytes.received(&c);
                    c
                }
                Ok(None) => break 'chunks,
                Err(e) => {
                    tracing::debug!(file_id, error = %e, "data stream failed");
                    break 'chunks;
                }
            };
            if !frame.ops.is_empty() {
                // Operations rebuild a whole chunk, in one frame.
                if at != 0 {
                    tracing::warn!(file_id, idx, "operations for part of a chunk");
                    broken = true;
                    break 'chunks;
                }
                // The chunk's bytes rebuilt from operations against the old
                // file (outside the writer lock), with what they cost on the
                // wire. A rebuild that fails leaves the chunk missing.
                let ops: io::Result<Vec<Op>> = frame.ops.into_iter().map(Op::from_wire).collect();
                let (data, wire) = match ops {
                    Ok(ops) => {
                        let wire = encoded_len(&ops) as u64;
                        (
                            rebuild(route, first + k, ops, ctx.meter.clone()).await,
                            wire,
                        )
                    }
                    Err(e) => (Err(e), 0),
                };
                account(ctx, route, bytes, wire);
                rebuilt = Some(match data {
                    Ok(d) => Some(d),
                    Err(e) => {
                        tracing::debug!(file_id, idx, error = %e, "rebuilding a chunk failed");
                        None
                    }
                });
                break;
            }
            // Counted below as the bytes it brings, as the sender counts
            // it, whatever `-z` saved on the wire.
            let piece = match frame.compression {
                None => frame.data,
                Some(c) => {
                    let room = (len - at).min(irsync_proto::DATA_PIECE as u32) as usize;
                    match unpack(c, &frame.data, room) {
                        Ok(p) => p,
                        Err(e) => {
                            tracing::warn!(file_id, idx, error = %e, "data stream piece does not decompress");
                            broken = true;
                            break 'chunks;
                        }
                    }
                }
            };
            if piece.is_empty() || u64::from(at) + piece.len() as u64 > u64::from(len) {
                tracing::warn!(file_id, idx, "data stream piece does not fit its chunk");
                broken = true;
                break 'chunks;
            }
            account(ctx, route, bytes, piece.len() as u64);
            if pieces {
                let mut guard = route.slot.lock().await;
                let Some(w) = guard.as_mut() else {
                    // The writer was retired (new chunk list, failure): drop the rest.
                    drop(guard);
                    stop(s, 0);
                    return n;
                };
                if kept {
                    let was_open = w.is_open();
                    let res = w.write_piece(idx, at, piece.clone()).await;
                    if !was_open && w.is_open() {
                        ctx.hooks.event("open", &route.path);
                    }
                    match res {
                        Ok(()) => {}
                        // Not where the writer's bytes of the chunk end.
                        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                            tracing::debug!(file_id, idx, error = %e, "rejected piece");
                            kept = false;
                        }
                        Err(e) => {
                            drop(guard);
                            let _ = events.send(Ev::Recv(Done::StreamFailed {
                                file_id,
                                gen: route.gen,
                                msg: e.to_string(),
                            }));
                            stop(s, 0);
                            return n;
                        }
                    }
                }
            } else {
                whole.extend_from_slice(&piece);
            }
            at += piece.len() as u32;
        }
        arrived += 1;
        if rebuilt == Some(None) || !kept {
            settle(route, idx);
            continue;
        }
        if let Some(g) = &route.gate {
            // In place: wait for the chunks before this one.
            if !g.admit(idx).await {
                stop(s, 0);
                return n;
            }
        }
        let mut guard = route.slot.lock().await;
        let Some(w) = guard.as_mut() else {
            // The writer was retired (new chunk list, failure): drop the rest.
            drop(guard);
            stop(s, 0);
            return n;
        };
        let res = match &rebuilt {
            Some(Some(data)) => write_into(ctx, route, w, idx, data, true).await,
            _ if pieces => w.complete_held(idx).await,
            _ => write_into(ctx, route, w, idx, &whole, true).await,
        };
        match res {
            Ok(()) => {
                ctx.hooks.event("chunk", &route.path);
                if rebuilt.is_some() {
                    ctx.hooks.event("ops", &route.path);
                }
            }
            // Stale or corrupt data never verifies; the chunk stays missing.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                tracing::debug!(file_id, idx, error = %e, "rejected chunk");
            }
            Err(e) => {
                drop(guard);
                let _ = events.send(Ev::Recv(Done::StreamFailed {
                    file_id,
                    gen: route.gen,
                    msg: e.to_string(),
                }));
                stop(s, 0);
                return n;
            }
        }
        drop(guard);
        settle(route, idx);
    }
    if arrived < n {
        tracing::debug!(
            file_id,
            arrived,
            promised = n,
            "incomplete range; its missing chunks stay missing"
        );
        if broken {
            stop(s, 1);
        }
        // In place: the cursor must not wait for chunks that will not come.
        for k in arrived..n {
            settle(route, (first + k) as u32);
        }
    } else {
        // Read to the end so the sender sees a clean finish rather than STOP.
        let _recv = ctx.meter.start(Activity::Recv);
        match read_msg_tapped::<DataChunk, _>(s, tap).await {
            Ok(None) => {}
            Ok(Some(c)) if is_mark(&c) => match read_msg_tapped::<DataChunk, _>(s, tap).await {
                Ok(None) => {
                    // A mark for an older list leaves the stream unmarked.
                    if c.unchanged_list == Some(route.list) {
                        route.marks.marked.fetch_add(1, Ordering::SeqCst);
                    }
                }
                Ok(Some(_)) => {
                    tracing::warn!(file_id, "data stream goes on after its mark");
                    stop(s, 1);
                }
                Err(e) => tracing::debug!(file_id, error = %e, "data stream end"),
            },
            Ok(Some(_)) => {
                tracing::warn!(file_id, "data stream carries more chunks than its header");
                stop(s, 1);
            }
            Err(e) => tracing::debug!(file_id, error = %e, "data stream end"),
        }
    }
    n
}

/// The frame that ends a stream with the mark that the source is unchanged
/// (`DataChunk.unchanged_list`): nothing else in it.
fn is_mark(c: &DataChunk) -> bool {
    c.unchanged_list.is_some() && c.data.is_empty() && c.ops.is_empty() && c.compression.is_none()
}

/// A compressed piece's bytes (`DataChunk.compression`), at most `room`:
/// what is left of its chunk, and never more than a piece. A piece that
/// would decompress to more, or names an algorithm this side does not
/// know, is the sender's error.
fn unpack(c: i32, data: &[u8], room: usize) -> io::Result<prost::bytes::Bytes> {
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    match irsync_proto::v1::Compression::try_from(c) {
        Ok(irsync_proto::v1::Compression::Zstd) => zstd::bulk::decompress(data, room)
            .map(prost::bytes::Bytes::from)
            .map_err(|e| bad(format!("zstd: {e}"))),
        Err(_) => Err(bad(format!("unknown compression {c}"))),
    }
}

/// Counts `wire` bytes of a data stream as received: progress for the
/// watchdogs and the display, and the session's byte count.
fn account(ctx: &Ctx, route: &Route, bytes: &AtomicU64, wire: u64) {
    ctx.progress.store(true, Ordering::Relaxed);
    ctx.busy.received.fetch_add(wire, Ordering::Relaxed);
    ctx.activity.fetch_add(1, Ordering::Relaxed);
    ctx.bus
        .emit(crate::session::Event::FileBytes(route.path.clone(), wire));
    ctx.bus.emit(crate::session::Event::Bytes(wire));
    ctx.meter.add(Counter::BytesLiteral, wire);
    let _total = bytes.fetch_add(wire, Ordering::Relaxed) + wire;
    #[cfg(feature = "test-hooks")]
    if let Some(f) = &ctx.fault {
        f.observe(_total, &ctx.conn);
    }
}

pub(super) async fn accept_streams(
    ctx: Arc<Ctx>,
    routes: Routes,
    events: mpsc::UnboundedSender<Ev>,
    bytes: Arc<AtomicU64>,
) {
    while let Ok(s) = ctx.conn.accept_uni().await {
        tokio::spawn(read_stream(
            ctx.clone(),
            routes.clone(),
            events.clone(),
            bytes.clone(),
            s,
        ));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A compressed piece comes back as its bytes; one that would grow
    /// past the room left, or names an algorithm this side does not know,
    /// is refused rather than decompressed.
    #[test]
    fn unpack_keeps_to_its_room() {
        let zstd = irsync_proto::v1::Compression::Zstd as i32;
        let piece = vec![7u8; 60_000];
        let packed = zstd::bulk::compress(&piece, 1).unwrap();
        assert!(packed.len() < 100);
        assert_eq!(&unpack(zstd, &packed, 65_536).unwrap()[..], &piece[..]);
        assert_eq!(&unpack(zstd, &packed, 60_000).unwrap()[..], &piece[..]);
        let e = unpack(zstd, &packed, 59_999).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(unpack(zstd, b"not zstd", 65_536).is_err());
        assert!(unpack(99, &packed, 65_536).is_err());
    }

    fn chunks(lens: &[u32]) -> Vec<ChunkRecord> {
        let mut off = 0;
        lens.iter()
            .map(|&len| {
                let c = ChunkRecord {
                    offset: off,
                    len,
                    hash: [0; 32],
                };
                off += u64::from(len);
                c
            })
            .collect()
    }

    /// A file whose writer was retired (a new chunk list arrived, or it
    /// failed) before its bases went out: none is signed or sent, and no
    /// request either (nothing is held, so nothing needs dropping).
    #[tokio::test]
    async fn a_retired_writer_offers_no_bases() {
        use irsync_proto::v1::ReceiverFrame;
        let t = crate::session::engine::test_ctx().await;
        let ctx = t.ctx.clone();
        const LEN: u32 = 64 * 1024;
        let path = ctx.root.join("old");
        let bytes: Vec<u8> = (0..4 * LEN).map(|i| (i * 7919 % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let old = Arc::new(File::open(&path).unwrap());
        let (send, _) = ctx.conn.open_bi().await.unwrap();
        let (events, _events) = mpsc::unbounded_channel();
        let (out, writer) = crate::session::control::spawn_writer(
            send,
            events,
            Default::default(),
            &ctx.hooks,
            usize::MAX,
            crate::net::tap::StreamTap::off(),
            &crate::session::span_scope::SpanScope::current(),
        );
        let route = Route {
            gen: 1,
            slot: Arc::new(tokio::sync::Mutex::new(None)),
            digest: Arc::new(FileDigest {
                size: bytes.len() as u64,
                hash: [0; 32],
                chunks: chunks(&[LEN; 4]),
            }),
            pending: Arc::default(),
            path: RelPath::new(b"old").unwrap(),
            old: Some(old.clone()),
            offered: Arc::default(),
            gate: None,
            idx_base: 0,
            list: 1,
            marks: Arc::default(),
        };
        let specs = (0..4).map(|i| (i, u64::from(i * LEN), LEN)).collect();
        let budget = Arc::new(ByteBudget::new(1 << 20));
        let read = async {
            let (_, mut recv) = t._peer.accept_bi().await.unwrap();
            let mut frames = Vec::new();
            while let Some(c) = crate::net::frame::read_msg::<ReceiverFrame, _>(&mut recv)
                .await
                .unwrap()
            {
                frames.extend(c.msg);
            }
            frames
        };
        let offer = async {
            offer_bases(
                ctx.clone(),
                out.clone(),
                route,
                old,
                specs,
                vec![0, 1, 2, 3],
                9,
                budget,
            )
            .await;
            out.finish();
            drop(out);
            writer.await.unwrap();
        };
        let (frames, ()) = tokio::join!(read, offer);
        let bases = frames
            .iter()
            .filter(|m| matches!(m, Msg::ChunkBasis(_)))
            .count();
        assert_eq!(bases, 0, "bases signed for a retired writer");
        assert!(frames.is_empty(), "{} frames sent", frames.len());
    }

    /// A sender must not get old content copied that this side did not
    /// sign for the chunk, nor less than a whole block of it: with single
    /// bytes it could find out what the old file holds, one guess at a time.
    #[tokio::test]
    async fn copies_come_only_from_whole_blocks_offered_for_the_chunk() {
        let t = crate::session::engine::test_ctx().await;
        let ctx = t.ctx.clone();
        const LEN: u32 = 64 * 1024;
        let path = ctx.root.join("old");
        let bytes: Vec<u8> = (0..2 * LEN).map(|i| (i * 7919 % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let route = Route {
            gen: 1,
            slot: Arc::new(tokio::sync::Mutex::new(None)),
            digest: Arc::new(FileDigest {
                size: bytes.len() as u64,
                hash: [0; 32],
                chunks: chunks(&[LEN; 2]),
            }),
            pending: Arc::default(),
            path: RelPath::new(b"old").unwrap(),
            old: Some(Arc::new(File::open(&path).unwrap())),
            offered: Arc::default(),
            gate: None,
            idx_base: 0,
            list: 1,
            marks: Arc::default(),
        };
        let whole = |n: u32| {
            let mut ops = vec![Op::Literal(vec![9; (LEN - n) as usize])];
            ops.push(Op::Copy { offset: 0, len: n });
            ops
        };
        let meter = || ctx.meter.clone();
        // No basis offered for the chunk: no copies at all.
        let err = rebuild(&route, 0, whole(1), meter()).await.unwrap_err();
        assert!(err.to_string().contains("no basis"), "{err}");
        assert!(rebuild(&route, 0, whole(4096), meter()).await.is_err());

        // Chunk 0 is offered the first 16 blocks of 4096 bytes.
        let block = 4096;
        route.offered.lock().unwrap().insert(
            0,
            Region {
                offset: 0,
                block,
                blocks: 16,
            },
        );
        let built = rebuild(&route, 0, whole(block), meter()).await.unwrap();
        assert_eq!(built[(LEN - block) as usize..], bytes[..block as usize]);
        // One byte, a part of a block, or a block outside the offer.
        for n in [1, block - 1, block + 1] {
            let err = rebuild(&route, 0, whole(n), meter()).await.unwrap_err();
            assert!(err.to_string().contains("offered blocks"), "{n}: {err}");
        }
        let mut outside = vec![Op::Literal(vec![9; (LEN - block) as usize])];
        outside.push(Op::Copy {
            offset: u64::from(LEN),
            len: block,
        });
        assert!(rebuild(&route, 0, outside, meter()).await.is_err());
        // The offer was for chunk 0 only.
        assert!(rebuild(&route, 1, whole(block), meter()).await.is_err());
    }

    #[test]
    fn bases_cover_the_neighbourhood_of_a_missing_chunk_inside_the_old_file() {
        let c = chunks(&[100_000; 10]);
        let old = 1_000_000;
        // Interior: one chunk before to two after.
        assert_eq!(basis_specs(&c, &[4], old, false), [(4, 300_000, 300_000)]);
        // In place: only from the chunk's own offset on.
        assert_eq!(basis_specs(&c, &[4], old, true), [(4, 400_000, 200_000)]);
        // Clamped at the start and at the old file's end.
        assert_eq!(basis_specs(&c, &[0], old, false), [(0, 0, 200_000)]);
        assert_eq!(basis_specs(&c, &[9], old, false), [(9, 800_000, 200_000)]);
        // A chunk starting at or past the old end (appended data) gets none.
        assert_eq!(
            basis_specs(&c, &[8, 9], 850_000, false),
            [(8, 700_000, 150_000)]
        );
        assert_eq!(basis_specs(&c, &[8, 9], 800_000, false), []);
        // A region too small to sign is not offered.
        assert_eq!(basis_specs(&c, &[0], 600, false), []);
    }

    #[test]
    fn bases_are_withheld_for_a_rewrite_and_capped_at_one_pass_over_the_old_file() {
        let c = chunks(&[100_000; 10]);
        // More than half missing: a rewrite, unless the file is tiny.
        assert_eq!(basis_specs(&c, &[0, 1, 2, 3, 4, 5], 1_000_000, false), []);
        assert_eq!(basis_specs(&c, &[0, 1, 2, 3, 4], 1_000_000, false).len(), 5);
        // A tiny file is covered whole even where every chunk is missing.
        let two = chunks(&[100_000; 2]);
        assert_eq!(basis_specs(&two, &[0, 1], 200_000, false).len(), 2);
        let one = chunks(&[100_000]);
        assert_eq!(basis_specs(&one, &[0], 100_000, false), [(0, 0, 100_000)]);
        // Regions add up to at most the old file's size (once it is larger
        // than a few chunks): 200,000 + 12 * 300,000 fit 4,000,000 bytes.
        let c = chunks(&[100_000; 40]);
        let remote: Vec<u32> = (0..20).collect();
        let specs = basis_specs(&c, &remote, 4_000_000, false);
        let total: u64 = specs.iter().map(|s| u64::from(s.2)).sum();
        assert!(total <= 4_000_000, "{specs:?}");
        assert_eq!(specs.len(), 13, "{specs:?}");
    }

    #[tokio::test]
    async fn gate_admits_in_order_and_skips_settled_chunks() {
        // Chunks 0 and 2 are already there; 1, 3, 4 are to come.
        let g = Arc::new(Gate::new(&[1, 3, 4], 5));
        assert!(g.admit(1).await);
        assert!(g.admit(0).await); // below the cursor: any time
        let g2 = g.clone();
        let waiter = tokio::spawn(async move { g2.admit(3).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiter.is_finished(), "3 admitted before 1 was settled");
        g.settle(1);
        assert!(waiter.await.unwrap());
        // 2 was settled from the start: the cursor is at 3, then 4.
        g.settle(4); // out of order: noted, cursor stays
        let g2 = g.clone();
        let waiter = tokio::spawn(async move { g2.admit(4).await });
        g.settle(3);
        assert!(waiter.await.unwrap());
    }

    #[tokio::test]
    async fn a_closed_gate_releases_its_waiters_with_false() {
        let g = Arc::new(Gate::new(&[0, 1], 2));
        let g2 = g.clone();
        let waiter = tokio::spawn(async move { g2.admit(1).await });
        g.close();
        assert!(!waiter.await.unwrap());
        assert!(!g.admit(0).await);
    }

    #[test]
    fn range_len_requires_exact_chunk_boundaries() {
        let c = chunks(&[10, 20, 30]);
        assert_eq!(range_len(&c, 0, 0, 60), Some((3, 0)));
        assert_eq!(range_len(&c, 1, 10, 20), Some((1, 0)));
        assert_eq!(range_len(&c, 1, 10, 50), Some((2, 0)));
        // Starting inside the first chunk, after bytes the receiver holds.
        assert_eq!(range_len(&c, 1, 17, 13), Some((1, 7)));
        assert_eq!(range_len(&c, 1, 29, 31), Some((2, 19)));
        // Not inside it: before it, or at (or past) its end.
        assert_eq!(range_len(&c, 1, 9, 21), None);
        assert_eq!(range_len(&c, 1, 30, 30), None);
        // Wrong offset, a length ending mid-chunk, past the end, empty.
        assert_eq!(range_len(&c, 1, 0, 20), None);
        assert_eq!(range_len(&c, 0, 0, 15), None);
        assert_eq!(range_len(&c, 0, 0, 61), None);
        assert_eq!(range_len(&c, 3, 60, 1), None);
        assert_eq!(range_len(&c, 0, 0, 0), None);
    }
}
