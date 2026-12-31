//! The sender role: walks and streams its listing, then answers the
//! receiver: `PlanItem` → digest (lookahead) → chunk list in parts; `NeedChunks` →
//! data streams; `MayPlace` → `PlaceVerdict`, whether the source is still
//! as it was hashed. A file counts as done only at `FileAck DONE`. A file
//! that changed while being hashed or sent, or after it was hashed, or
//! whose whole-file hash did not match at the receiver, is re-stat'ed,
//! re-digested and offered once more.
//!
//! Per-file state lives only while a file is in flight: it is dropped at its
//! final ack or when the sender gives up on it.
//!
//! The data streams themselves are opened and filled by [`crate::data_stream`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use irsync_proto::chunk::FileDigest;
use irsync_proto::index::v1::PlanEntry;
use irsync_proto::v1::{
    file_ack::Status, file_entry::Kind, link_changed, receiver_frame::Msg as In, sender_frame::Msg,
    CheckLink, ChunkBasis, FileAck, LinkChanged, LinksChecked, MayPlace, NeedChunks, PlaceVerdict,
    PlanItem, RecheckChanged, RecheckDone, SessionDone, SourceError, SourceStat, WithdrawChunkList,
};
use tokio::sync::{mpsc, OwnedSemaphorePermit};
use tokio::task::JoinHandle;
use tracing::Instrument;

use super::control::{
    capped_errors, is_own_temp, spawn_listing, walk_errors, wire_entry, ListedFiles, ListingSpec,
    Persister, SenderEv as Ev, SenderOut as Out,
};
use super::engine::{blocking, Ctx, PeerError, TransferPhase, TransportError};
use super::limits::{
    basis_budget, basis_wire_len, link_backlog, link_wire_len, list_budget, NEED_PIECE,
};
use super::listing_stream::ListingOut;
use super::parts::{records_at_most, split, ListCredit, ListStat, PART_RECORDS};
use super::receiver::planner::MAX_INFLIGHT;
use super::Outcome;

/// What the sender's main loop takes its own completions from.
type Events = super::engine::Events<In>;
/// What the sender's main loop takes the receiver's frames from.
type PeerEvents = super::engine::PeerEvents<In>;
use crate::data_stream::{SendProgress, Sender, StreamEnd, DEFAULT_SPLIT_THRESHOLD};
use crate::delta::Basis;
use crate::filter::{FilterSet, Verdict as FilterVerdict};
use crate::fs::paths::RelPath;
use crate::hasher::{freshness_of_entry, Freshness, Hashed};
use crate::part_file::MAX_HELD_CHUNKS;
use crate::platform::clone::{Cloned, Clones};
use crate::scan::{ScanItem, ScanSummary};
use crate::telemetry::meter::Counter;
use crate::telemetry::PhaseKind;
use irsync_proto::v1::plan_item::Action;

mod machine;

use machine::session::{Frame, Mode, SendSession, Step as SessionStep};
use machine::{
    AckEnd, Event as FileEvent, HashEnd, Retry, SendEnd, SendFile, St as FileSt, Step as FileStep,
};

/// Re-offers per file after a change or a hash mismatch.
pub(super) const MAX_RETRIES: u32 = 1;

/// The longest path the receiver may name in a `PlanItem` or a `CheckLink`.
/// Such a path is kept for the life of the session, so the 16 MiB a frame
/// allows is too much. Far above `PATH_MAX` (4 KiB), because a walk can
/// list a tree deeper than that.
const MAX_PLAN_PATH: usize = 64 * 1024;
/// How long to wait for in-flight data streams after `SessionDone`.
const DRAIN_SENDS: Duration = Duration::from_secs(10);

/// Completions of the sender's tasks, delivered to its main loop.
pub(super) enum Done {
    Digested {
        file_id: u64,
        gen: u32,
        /// With the permits the digest took (see `ListCredit`), and the
        /// clone hashed instead of the file, if one was (`--paranoid`).
        result: io::Result<(Hashed, OwnedSemaphorePermit, Option<Arc<Cloned>>)>,
    },
    Sent {
        file_id: u64,
        gen: u32,
        /// The task's id in [`SendTasks`].
        task: u64,
        /// Bytes sent on success.
        result: io::Result<u64>,
    },
    /// The final re-check (see [`recheck`]) is over; its `RecheckDone` goes
    /// out right after.
    Rechecked {
        vanished: Vec<RelPath>,
        errors: Vec<(RelPath, String)>,
    },
    /// The link checker took this many bytes of waiting checks off its
    /// queue (see `limits::LINK_BACKLOG`).
    LinksTaken(usize),
    /// The link checker has answered every name; its `LinksChecked` goes
    /// out right after.
    LinksChecked,
    /// The checks before placing (see [`SenderRole::verdict`]) are done.
    Verdict {
        file_id: u64,
        /// The file's generation the checks ran for.
        gen: u32,
        /// The chunk list the receiver asked about (`MayPlace.gen`).
        list: u32,
        verdict: Verdict,
    },
}

/// The send tasks running. A file has at most one (see `SFile::pending`),
/// and it is aborted when the file leaves `files` (`remove_file`): a
/// receiver that acknowledges a file early cannot leave its task behind,
/// so there are never more than files in flight.
#[derive(Default)]
struct SendTasks {
    next: u64,
    /// By task id: how to abort it, and the bytes it has put on the wire.
    live: HashMap<u64, (tokio::task::AbortHandle, Arc<std::sync::atomic::AtomicU64>)>,
}

impl SendTasks {
    /// Spawns the task `make` builds from its id and its byte counter.
    fn start<F>(&mut self, make: impl FnOnce(u64, Arc<std::sync::atomic::AtomicU64>) -> F) -> u64
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let id = self.next;
        self.next += 1;
        let sent = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let task = tokio::spawn(make(id, sent.clone()));
        self.live.insert(id, (task.abort_handle(), sent));
        id
    }

    /// The task reported back. False if it no longer counts: it was
    /// aborted (with its file) after it reported, and its bytes were
    /// counted then.
    fn finished(&mut self, id: u64) -> bool {
        self.live.remove(&id).is_some()
    }

    /// Aborts the task; returns the bytes it had put on the wire.
    fn abort(&mut self, id: u64) -> u64 {
        self.live.remove(&id).map_or(0, |(task, sent)| {
            task.abort();
            sent.load(std::sync::atomic::Ordering::SeqCst)
        })
    }

    fn len(&self) -> usize {
        self.live.len()
    }
}

/// The answer to a receiver's `MayPlace` (see [`SenderRole::verdict`]).
pub(super) enum Verdict {
    /// The source is as it was hashed: the receiver may place the file.
    Place,
    /// The source changed since (why): the receiver drops the file, and
    /// it is retried.
    Changed(String),
    /// The answer needs work off the main loop (`Done::Verdict`).
    Later,
}

/// A file's chunks requested while its send task runs (see `SFile::pending`).
#[derive(Default)]
struct Pending {
    idxs: BTreeSet<u32>,
    /// Bases for some of `idxs`. They left the basis budget when the
    /// request that brought them arrived (the receiver counts them free
    /// once it has sent it), so pending bases sit outside the budget,
    /// bounded by the file's chunk count.
    bases: HashMap<u32, Basis>,
    /// Bytes the receiver holds of some of `idxs` (see `NeedChunks.held`),
    /// from the latest request that named each.
    held: BTreeMap<u32, u32>,
}

struct SFile {
    path: RelPath,
    /// Where the file stands: its generation, its retry, the lists sent.
    m: SendFile,
    /// `APPEND`: only the tail from here is digested and sent.
    append_from: Option<u64>,
    /// The digest behind the chunk list last sent (none while re-digesting).
    digest: Option<Arc<FileDigest>>,
    /// The stat of the source file `digest` was taken under.
    hash_stat: Option<Freshness>,
    /// `--paranoid`: the clone `digest` was taken of, and chunks are read
    /// from (`hash_stat` is the source's at cloning). It cannot change, so
    /// it needs no checks before placing. Removed with the file, or when a
    /// retry hashes again.
    cloned: Option<Arc<Cloned>>,
    /// Bases the receiver offered for chunks it is about to request, by
    /// chunk index, with their size against the basis budget; each is used
    /// for one request and dropped.
    bases: HashMap<u32, (Basis, usize)>,
    /// The summed size of `bases`.
    bases_held: usize,
    /// Chunk indices the receiver asked for so far under this digest: the
    /// rest of the file is matched (`FileMatched`). A request may come in
    /// several parts (chunks without a basis first, then those with one).
    requested: HashSet<u32>,
    /// Send tasks of this generation started and not yet finished;
    /// `FileSent` when the last one finishes with nothing pending.
    streams: u32,
    /// The file's send task, while it runs (of this generation or an older
    /// one): there is at most one, see `pending`.
    task: Option<u64>,
    /// The file's digest task, while it runs: aborted with the file (see
    /// `remove_file`), or when a retry starts another.
    digesting: Option<tokio::task::AbortHandle>,
    /// The checks before placing, while they run, and the chunk list the
    /// receiver asked about. Its `MayPlace` is answered exactly once: by
    /// the checks, or (they are aborted) by a retry or the file's removal.
    verdicting: Option<(tokio::task::AbortHandle, u32)>,
    /// Chunks requested while the send task runs, sent once it is done.
    pending: Option<Pending>,
    /// When the receiver first asked for data; for the transfer histogram.
    started: Option<std::time::Instant>,
    #[cfg(feature = "test-hooks")]
    hooked: bool,
    /// The `file` span (debug level); its `hash` and `send` spans hang off it.
    span: tracing::Span,
}

/// Whether this side walks and streams its listing.
enum Listing {
    Running(JoinHandle<ScanSummary>),
    /// Resumed: the receiver's first frame decides. A listing from it means
    /// it plans afresh (we list too); a `PlanItem` means it resumes its
    /// stored plan. The two travel on different streams, but in a fresh
    /// listing `PeerListing` still comes first: the receiver's first
    /// `PlanItem` needs our entries, and we start walking only at
    /// `PeerListing`. Holds the listing stream until then.
    Undecided(ListingOut),
    /// Resumed from the receiver's stored plan: no walk; every requested
    /// path is checked the way the walk would have admitted it.
    FromPlan,
}

struct SenderRole {
    ctx: Arc<Ctx>,
    out: Out,
    events: mpsc::UnboundedSender<Ev>,
    sender: Arc<Sender>,
    listed: ListedFiles,
    listing: Listing,
    /// Summed size of the files acknowledged placed.
    placed_size: u64,
    /// Items the receiver reported creating.
    created: u64,
    /// What the receiver counted in our listing (`SessionDone`): reported
    /// when this connection resumed its stored plan and listed nothing.
    peer_listed: Option<crate::scan::ListStats>,
    /// What the receiver warned about (`SessionDone.warnings`).
    peer_warnings: Vec<String>,
    /// Files in flight (no final ack yet, not given up). Leave through
    /// [`SenderRole::remove_file`].
    files: HashMap<u64, SFile>,
    /// `--paranoid`: where the files sent are cloned, if anywhere.
    clones: Option<Arc<Clones>>,
    /// Bytes of chunk bases held for all files (see `limits::BASIS_BUDGET`).
    basis_held: usize,
    /// More than this fails the session.
    basis_budget: usize,
    /// Chunk lists waiting for room the receiver grants, and that room.
    /// Fresh for every connection, as the receiver's budget is.
    lists: ListCredit,
    /// The room a connection starts with: a longer list can never be sent.
    list_budget: u64,
    /// Every file id ever planned (duplicate detection).
    seen: HashSet<u64>,
    /// Files the receiver acknowledged placed.
    files_placed: u64,
    bytes: u64,
    /// Send tasks not yet reported back, one per file in flight at most.
    tasks: SendTasks,
    errors: Vec<(RelPath, String)>,
    persist: Persister,
    transfer: TransferPhase,
    /// What the receiver deleted (or would have, on a dry run).
    deleted: Vec<RelPath>,
    deleted_omitted: u64,
    would_delete: Vec<RelPath>,
    would_delete_omitted: u64,
    max_delete_reached: bool,
    /// `--paranoid` (see `RoleOpts::settle`): per path, the stat to compare
    /// at the final re-check. Every listed regular file's walk stat goes in
    /// when it is planned (the rest of `listed` joins at the re-check), and
    /// each send's hash stat overwrites it; a file given up leaves. Without
    /// a listing (resumed from the receiver's plan) only the files sent.
    final_stats: HashMap<RelPath, Freshness>,
    /// The names of the owners and groups chunk lists are sent with.
    names: crate::fs::ids::IdNames,
    /// Paths the final re-check sent a `RecheckChanged` for: each may be planned
    /// once more, though no longer in `listed`.
    replanned: Arc<std::sync::Mutex<HashSet<RelPath>>>,
    /// The final re-check, while it runs.
    rechecking: Option<JoinHandle<()>>,
    /// Where the session stands: listing or not, the re-check, the link
    /// check.
    session: SendSession,
    /// Listed files the final re-check found gone.
    vanished: Vec<RelPath>,
    /// `-H`'s link check (see `CheckLink`): the way to the checker task
    /// while the receiver's `CheckLink`s come in, and the task.
    link_tx: Option<mpsc::UnboundedSender<(RelPath, Freshness)>>,
    /// Bytes of link checks handed to the checker that it has not taken
    /// yet, and the most that may wait (see `limits::LINK_BACKLOG`): at
    /// the limit the main loop reads no more peer events.
    link_backlog: usize,
    link_backlog_limit: usize,
    link_task: Option<JoinHandle<()>>,
}

/// Records per chunk list part (a test hook may shrink it).
fn part_records(ctx: &Ctx) -> usize {
    #[cfg(feature = "test-hooks")]
    if let Some(n) = ctx.hooks.chunk_list_part_records {
        return n;
    }
    let _ = ctx;
    PART_RECORDS
}

impl SenderRole {
    /// Leaves `Listing::Undecided`: walk and list (`fresh`), or resume from
    /// the receiver's stored plan with no walk.
    fn decide(&mut self, fresh: bool) {
        let Listing::Undecided(listing) = std::mem::replace(&mut self.listing, Listing::FromPlan)
        else {
            return;
        };
        if fresh {
            self.start_listing(listing);
        } else {
            tracing::info!("the receiver resumes its stored plan");
            // No listing: our half of the listing stream ends empty.
            listing.finish();
        }
    }

    fn start_listing(&mut self, listing: ListingOut) {
        tracing::debug!("listing the source");
        self.listing = Listing::Running(spawn_listing(
            ListingSpec {
                phase: self.ctx.phase(PhaseKind::List),
                root: self.ctx.root.clone(),
                base: self.ctx.base.clone(),
                filters: self.ctx.filters.clone(),
                hasher: self.ctx.hasher.clone(),
                scope: self.ctx.scope.clone(),
                skip: None,
                hard_links: self.ctx.opts.preserve.hard_links,
                recursive: self.ctx.opts.preserve.recursive,
                dirs: self.ctx.opts.preserve.dirs,
                bus: Some(self.ctx.bus.clone()),
                cold: None,
                busy: Some(self.ctx.busy.clone()),
                activity: Some(self.ctx.activity.clone()),
                meter: Some(self.ctx.meter.clone()),
                single: self.ctx.single.clone(),
                families: self.ctx.families,
                source: true,
                hash_listing: self.ctx.opts.hash_listing,
                #[cfg(feature = "test-hooks")]
                inject: self.ctx.hooks.inject_listing.clone(),
                #[cfg(feature = "test-hooks")]
                drop_after: self
                    .ctx
                    .hooks
                    .drop_after_listing
                    .clone()
                    .map(|f| (f, self.ctx.conn.clone())),
                #[cfg(feature = "test-hooks")]
                cut_after: self.ctx.hooks.cut_listing_after,
            },
            self.out.clone(),
            listing,
            None,
            Some(self.listed.clone()),
        ));
    }

    /// `check`: admit the path only if the walk would have listed it as a
    /// regular file (a resumed plan has no listing of this connection).
    /// `walked`: this connection's walk stat of the file, which spares the
    /// re-stat; a retry passes none, so it describes the file as it is now.
    fn spawn_digest(
        &mut self,
        file_id: u64,
        gen: u32,
        path: RelPath,
        force: bool,
        check: bool,
        walked: Option<Freshness>,
    ) {
        let (ctx, sender, events) = (self.ctx.clone(), self.sender.clone(), self.events.clone());
        let clones = self.clones.clone();
        let append_from = self.files.get(&file_id).and_then(|f| f.append_from);
        let (ahead, most) = self.lists.ahead();
        let hash = self.files.get(&file_id).map_or_else(
            tracing::Span::none,
            |f| tracing::debug_span!(parent: &f.span, "hash"),
        );
        let task = tokio::spawn(
            async move {
                let result = async {
                    if check {
                        let c = ctx.clone();
                        let p = path.clone();
                        if !blocking(move || Ok(admits(&c, &p))).await? {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "not a listed regular file",
                            ));
                        }
                    }
                    // Hashing works on index keys under the index root.
                    let key = ctx.key(&path);
                    // The walk saw a regular file (the opens below refuse
                    // anything else now); without it, re-stat: the digest
                    // must describe the file as it is now.
                    let (size, item) = match walked {
                        Some(walked) => (walked.size, None),
                        None => {
                            let (base, rel) = (ctx.base.clone(), key.clone());
                            let (entry, ctime) =
                                blocking(move || crate::fs::meta::lstat_beneath(&base, &rel))
                                    .await?;
                            if entry.kind() != Kind::Regular {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "no longer a regular file",
                                ));
                            }
                            let item = ScanItem {
                                path: key.clone(),
                                entry,
                                ctime,
                            };
                            (item.entry.size, Some(item))
                        }
                    };
                    #[cfg(feature = "test-hooks")]
                    {
                        ctx.hooks.held(super::Step::Hash, &path).await;
                        if let Some(e) = ctx.hooks.failure(super::Step::Hash, &path) {
                            return Err(e);
                        }
                    }
                    // Only as far ahead of the room as it holds.
                    let size = size.saturating_sub(append_from.unwrap_or(0));
                    let held = ahead
                        .acquire_many_owned(records_at_most(size, most))
                        .await
                        .map_err(|_| io::Error::other("the session ended"))?;
                    if let Some(c) = clone_of(clones, &ctx, &key).await {
                        // Hash and send the clone: it holds the file as it
                        // was at one moment, whatever happens to it after.
                        let since = super::wait_start(&ctx.meter);
                        let digest = match append_from {
                            Some(from) => {
                                let (f, k) = (c.file.try_clone()?, key.clone());
                                ctx.hasher
                                    .bounded_read(size, move || tail_digest_of(f, &k, from))
                                    .await
                                    .map(|h| h.digest)
                            }
                            None => ctx.hasher.digest_file(&c.file, &key).await,
                        };
                        super::record_hash_wait(&ctx.meter, since);
                        let stat = c.stat;
                        return Ok((
                            Hashed {
                                digest: digest?,
                                stat,
                            },
                            held,
                            Some(c),
                        ));
                    }
                    let digest = if let Some(from) = append_from {
                        // Only the tail: the receiver trusts its prefix.
                        let (base, local) = (ctx.base.clone(), ctx.local_key(&key));
                        let check = !ctx.hooks.no_change_checks();
                        // Under the hasher's limits, like a whole-file
                        // digest: a receiver must not start more reads at
                        // once by planning files as appends.
                        ctx.hasher
                            .bounded_read(size, move || {
                                tail_digest(&base, &local, &key, from, check)
                            })
                            .await
                    } else {
                        let since = super::wait_start(&ctx.meter);
                        let digest = match (walked, item) {
                            (Some(walked), _) => sender.lookahead_digest_walked(key, walked).await,
                            (None, Some(item)) if force => ctx.forced.digest(&item).await,
                            (None, Some(item)) => sender.lookahead_digest(&item).await,
                            (None, None) => unreachable!("no walk without a re-stat"),
                        };
                        super::record_hash_wait(&ctx.meter, since);
                        digest
                    };
                    Ok((digest?, held, None))
                }
                .await;
                #[cfg(feature = "test-hooks")]
                if gen > 0 {
                    if let Some(h) = &ctx.hooks.before_relist {
                        h(&path).await;
                    }
                }
                let _ = events.send(Ev::Send(Done::Digested {
                    file_id,
                    gen,
                    result,
                }));
            }
            .instrument(hash),
        );
        match self.files.get_mut(&file_id) {
            Some(f) => {
                if let Some(old) = f.digesting.replace(task.abort_handle()) {
                    old.abort();
                }
            }
            None => task.abort(),
        }
    }

    /// Takes a file out of `files`, with what it held of the basis budget.
    fn remove_file(&mut self, file_id: u64) -> Option<SFile> {
        let mut f = self.files.remove(&file_id)?;
        drop_bases(&mut self.basis_held, &mut f);
        // Placed, failed or given up: its clone goes (a send task still
        // holding it lets go when aborted).
        f.cloned = None;
        // Done with or given up: its tasks go too. What it sent counts.
        if let Some(task) = f.task.take() {
            self.bytes += self.tasks.abort(task);
        }
        if let Some(task) = f.digesting.take() {
            task.abort();
        }
        self.cancel_verdict(file_id, f.verdicting.take());
        self.lists.cancel(file_id);
        Some(f)
    }

    /// Gives up on the file and tells the receiver to stop waiting for it.
    fn source_error(&mut self, file_id: u64, msg: String) {
        let Some(f) = self.remove_file(file_id) else {
            return;
        };
        tracing::info!(path = ?f.path, error = %msg, "cannot send file");
        // Given up and reported: not checked again at the end.
        self.final_stats.remove(&f.path);
        self.ctx
            .bus
            .emit(super::Event::Failed(f.path.clone(), msg.clone()));
        self.errors.push((f.path.clone(), msg.clone()));
        self.out.send(Msg::SourceError(SourceError {
            file_id,
            message: msg,
        }));
    }

    /// Offers the file again with a fresh stat and a forced re-read, or gives
    /// up once the retry is spent, as its machine decided (`why`: what
    /// changed).
    fn retried(&mut self, file_id: u64, r: Retry, why: String) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        // A verdict still being worked out is moot now.
        let checks = f.verdicting.take();
        self.cancel_verdict(file_id, checks);
        let listed = match r {
            Retry::Rehash { listed } => listed,
            Retry::GiveUp => {
                self.source_error(file_id, format!("{why} (after retry)"));
                return;
            }
        };
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        tracing::info!(path = ?f.path, reason = %why, "re-sending file");
        self.ctx.hooks.report(
            super::super::file_report::ReportEvent::Retried,
            &f.path,
            &why,
        );
        debug_assert_eq!(listed, f.digest.is_some());
        f.digest = None;
        f.hash_stat = None;
        f.cloned = None;
        drop_bases(&mut self.basis_held, f);
        f.requested.clear();
        f.streams = 0;
        // Requested under the old digest. (A task still running for it
        // stays the file's one task until it ends.)
        f.pending = None;
        let (gen, path) = (f.m.gen(), f.path.clone());
        if listed && !self.lists.cancel(file_id) {
            // The old list went out, and the receiver holds it until a new
            // one replaces it. The new one may have to wait for room, which
            // the old one may be taking: withdraw the old one now, so the
            // receiver drops it and frees its room. No room needed, so it
            // goes out at once.
            self.out
                .send(Msg::WithdrawChunkList(WithdrawChunkList { file_id }));
        }
        self.spawn_digest(file_id, gen, path, true, false, None);
    }

    /// A frame about a file id the receiver never planned on this
    /// connection is a protocol error. (One about a file no longer in
    /// flight is late, and the caller ignores it.)
    fn planned(&self, what: &str, file_id: u64) -> anyhow::Result<()> {
        if !self.seen.contains(&file_id) {
            bail!("protocol error: {what} for file id {file_id}, which was never planned");
        }
        Ok(())
    }

    fn on_plan(&mut self, p: PlanItem) -> anyhow::Result<()> {
        let file_id = p.file_id;
        if !self.seen.insert(file_id) {
            bail!("protocol error: duplicate file id {file_id}");
        }
        // The receiver's planner holds a slot per file until it has queued
        // the file's final ack (see `on_finalized`), so an honest receiver
        // never has more in flight than the window.
        if self.files.len() >= MAX_INFLIGHT {
            bail!("protocol error: more than {MAX_INFLIGHT} files in flight");
        }
        // The path is kept for the life of the session (the stored plan,
        // the errors): one this side could never have listed is refused
        // before it is.
        if p.path.len() > MAX_PLAN_PATH {
            bail!(
                "protocol error: PlanItem for file id {file_id} has a path of {} bytes",
                p.path.len()
            );
        }
        let path = match receiver_path(&p.path) {
            Ok(path) => path,
            Err(Some(why)) => {
                bail!("protocol error: PlanItem for file id {file_id} has an invalid path: {why}")
            }
            Err(None) => {
                bail!("protocol error: PlanItem for file id {file_id} has an invalid path")
            }
        };
        // Only paths this side listed as regular files are ever read: a peer
        // cannot ask for something outside the walk (e.g. through a symlink).
        // With a listing of this connection, a receiver plans each listed
        // regular file once (a retry keeps its id and sends no new plan;
        // `-H` names after the first are linked on its side, never planned):
        // anything else is a protocol error, refused before the file costs
        // anything. Taking the path out of `listed` catches a second plan.
        // Resumed from the receiver's stored plan, nothing was listed: each
        // path is checked as the walk would have admitted it, and one gone
        // since is an honest source error.
        // The root is never sent as a file, even when it is one and was listed.
        // Planned again after the final re-check (`RecheckChanged`): no longer in
        // `listed`, so re-stat'ed and checked as the walk would have
        // admitted it. The re-check found it changed: that was its retry.
        let again = self
            .replanned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&path);
        let walked = match self.session.mode() {
            _ if path.as_bytes().is_empty() => None,
            Mode::FromPlan => None,
            _ if again => None,
            Mode::Listing | Mode::Undecided => {
                let walked = self
                    .listed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&path);
                match walked {
                    Some(w) => Some(w),
                    None => bail!(
                        "protocol error: PlanItem for file id {file_id} names a path this side \
                         did not list as a regular file, or one already planned"
                    ),
                }
            }
        };
        let append_from = (p.action == Action::Append as i32).then_some(p.append_from);
        let kind = if p.action == Action::Whole as i32 {
            "new"
        } else {
            "delta"
        };
        let span = tracing::debug_span!(
            parent: self.transfer.span(&self.ctx),
            "file",
            path = ?path,
            size = tracing::field::Empty,
            kind,
        );
        self.files.insert(
            file_id,
            SFile {
                path: path.clone(),
                m: SendFile::new(again),
                append_from,
                digest: None,
                hash_stat: None,
                cloned: None,
                bases: HashMap::new(),
                bases_held: 0,
                requested: HashSet::new(),
                streams: 0,
                task: None,
                digesting: None,
                verdicting: None,
                pending: None,
                started: None,
                #[cfg(feature = "test-hooks")]
                hooked: false,
                span,
            },
        );
        self.persist.plan(PlanEntry {
            file_id,
            path: p.path,
            action: p.action,
            ..PlanEntry::default()
        });
        if let (true, Some(walked)) = (self.ctx.opts.settle, walked) {
            self.final_stats.insert(path.clone(), walked);
        }
        match walked {
            Some(walked) => self.spawn_digest(file_id, 0, path, false, false, Some(walked)),
            None if path.as_bytes().is_empty() => {
                self.source_error(file_id, "not a listed regular file".into());
            }
            None => self.spawn_digest(file_id, 0, path, false, true, None),
        }
        Ok(())
    }

    /// The receiver's itemize code for a path, shown from the sender's side
    /// (`>` received becomes `<` sent).
    fn on_itemized(&mut self, i: irsync_proto::v1::Itemized) {
        let Ok(path) = RelPath::new(&i.path) else {
            return;
        };
        // `-n -v` lists the files that would be transferred.
        if self.ctx.opts.dry_run && i.code.starts_with('>') && i.code[1..].starts_with('f') {
            self.ctx.bus.emit(super::Event::WouldTransfer(path.clone()));
        }
        let code = match i.code.strip_prefix('>') {
            Some(rest) => format!("<{rest}"),
            None => i.code,
        };
        self.ctx
            .bus
            .emit(super::Event::Itemized(path.clone(), code));
        // `-v` lists a link the receiver would make, or made, with its
        // target.
        if !i.link_target.is_empty() {
            self.ctx.bus.emit(if self.ctx.opts.dry_run {
                super::Event::WouldLink(path, i.link_target)
            } else {
                super::Event::Linked(path, i.link_target)
            });
        }
    }

    fn on_digested(
        &mut self,
        file_id: u64,
        gen: u32,
        result: io::Result<(Hashed, OwnedSemaphorePermit, Option<Arc<Cloned>>)>,
    ) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        let end = match &result {
            Ok((h, _, _)) if h.digest.chunks.len() as u64 > self.list_budget => HashEnd::TooLong,
            Ok(_) => HashEnd::Hashed,
            // A write during the hash pass: the digest may be torn.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => HashEnd::Changed,
            Err(_) => HashEnd::Failed,
        };
        let step = f.m.step(FileEvent::Hashed { gen, end });
        if step == FileStep::Nothing {
            return; // Of an older generation.
        }
        f.digesting = None;
        match (step, result) {
            (FileStep::GiveUp, Ok((h, _, _))) => {
                let msg = format!(
                    "chunk list of {} chunks, beyond the session's room of {}",
                    h.digest.chunks.len(),
                    self.list_budget
                );
                self.source_error(file_id, msg);
            }
            (FileStep::Queue, Ok((Hashed { digest: d, stat }, held, cloned))) => {
                f.hash_stat = Some(stat);
                if self.ctx.opts.settle {
                    self.final_stats.insert(f.path.clone(), stat);
                }
                f.cloned = cloned;
                let with_hash = f.append_from.is_none();
                // Sent once the receiver has room for it (`pump_lists`),
                // with the stat the file was hashed under (an `APPEND`
                // tail's stat is the whole file's too): the file is placed
                // with its mtime, mode and ids, never the walk's.
                // As the listing reports it (see `Families::stat_out`).
                let families = self.ctx.families;
                let mut source_stat = SourceStat {
                    size: d.size,
                    mtime_sec: stat.mtime.0,
                    mtime_nsec: stat.mtime.1,
                    ctime_sec: stat.ctime.0,
                    ctime_nsec: stat.ctime.1,
                    inode: stat.inode,
                    mode: stat.mode,
                    uid: stat.uid,
                    gid: stat.gid,
                };
                families.stat_out(&mut source_stat);
                let (user, group) = if families.owners() {
                    (
                        self.names.user(stat.uid).to_string(),
                        self.names.group(stat.gid).to_string(),
                    )
                } else {
                    Default::default()
                };
                let list_stat = ListStat {
                    stat: source_stat,
                    user,
                    group,
                };
                let parts = split(file_id, &d, list_stat, part_records(&self.ctx), with_hash);
                self.lists.push(file_id, parts, Some(held));
                #[cfg(feature = "test-hooks")]
                if let Some(p) = &self.ctx.hooks.lists_ahead_peak {
                    p.fetch_max(self.lists.queued(), std::sync::atomic::Ordering::SeqCst);
                }
                f.span.record("size", d.size);
                f.digest = Some(Arc::new(d));
            }
            (FileStep::Retry(r), _) => {
                self.retried(file_id, r, "changed while it was hashed".into())
            }
            (FileStep::GiveUp, Err(e)) => self.source_error(file_id, e.to_string()),
            (step, _) => unreachable!("{step:?} after a hash"),
        }
    }

    /// Sends the chunk lists that fit in the room the receiver has granted.
    /// Runs on the main loop, so it never waits (see the deadlock invariant
    /// at `run_role`): the parts are queued with `Out::send`, not paced.
    /// They are bounded already, by the room granted.
    fn pump_lists(&mut self) {
        for p in self.lists.ready() {
            // A list's start: counted as the receiver does.
            if let Msg::ChunkListStart(s) = &p {
                if let Some(f) = self.files.get_mut(&s.file_id) {
                    f.m.step(FileEvent::ListSent);
                }
            }
            self.out.send(p);
            #[cfg(feature = "test-hooks")]
            if let Some(h) = &self.ctx.hooks.drop_after_parts {
                if h.queued() {
                    tracing::warn!("fault injection: dropping the connection between parts");
                    self.ctx.conn.close(99u32.into(), b"fault");
                }
            }
        }
    }

    /// A basis for one chunk of a file in flight: kept for the request
    /// that follows. A malformed or misplaced basis is dropped (the chunk
    /// then goes raw); it is not a protocol error. One for a file never
    /// planned is, and so is holding more than the basis budget: an honest
    /// receiver requests its bases in batches under the same budget (see
    /// `offer_bases`).
    fn on_basis(&mut self, b: ChunkBasis) -> anyhow::Result<()> {
        self.planned("ChunkBasis", b.file_id)?;
        let Some(f) = self.files.get_mut(&b.file_id) else {
            return Ok(());
        };
        let Some(d) = &f.digest else {
            return Ok(());
        };
        let idx = b.chunk_idx;
        if (idx as usize) >= d.chunks.len()
            || (f.bases.len() >= d.chunks.len() && !f.bases.contains_key(&idx))
        {
            return Ok(());
        }
        let n = basis_wire_len(&b);
        match Basis::from_wire(b) {
            Ok(basis) => {
                let replaced = f.bases.insert(idx, (basis, n)).map_or(0, |(_, m)| m);
                f.bases_held = f.bases_held + n - replaced;
                self.basis_held = self.basis_held + n - replaced;
            }
            Err(e) => {
                tracing::debug!(path = ?f.path, idx, error = %e, "ignoring a chunk basis");
                return Ok(());
            }
        }
        #[cfg(feature = "test-hooks")]
        if let Some(p) = &self.ctx.hooks.basis_peak {
            p.fetch_max(self.basis_held, std::sync::atomic::Ordering::SeqCst);
        }
        // As the receiver's budget, a single basis larger than the budget
        // passes alone.
        if self.basis_held > self.basis_budget && self.basis_held > n {
            bail!("protocol error: chunk bases above the budget");
        }
        Ok(())
    }

    /// A request for chunks of a file. One that names more chunks than a
    /// receiver puts in one `NeedChunks` (`NEED_PIECE`), or more held
    /// chunks than it keeps (`MAX_HELD_CHUNKS`), is a protocol error.
    fn on_need(&mut self, n: NeedChunks) -> anyhow::Result<()> {
        let file_id = n.file_id;
        if n.chunk_idx.len() > NEED_PIECE {
            bail!(
                "protocol error: NeedChunks for file id {file_id} names {} chunks (at most {NEED_PIECE})",
                n.chunk_idx.len()
            );
        }
        if n.held.len() > MAX_HELD_CHUNKS {
            bail!(
                "protocol error: NeedChunks for file id {file_id} holds {} partial chunks (at most {MAX_HELD_CHUNKS})",
                n.held.len()
            );
        }
        self.planned("NeedChunks", file_id)?;
        let Some(f) = self.files.get_mut(&file_id) else {
            tracing::debug!(file_id, "NeedChunks for a file no longer in flight");
            return Ok(());
        };
        // Any request, empty or not, takes the file's bases: those of its
        // chunks are used, the rest dropped. A basis serves only the
        // request that follows it; one left over is stale (its writer was
        // retired before requesting, and the receiver sent an empty
        // request so that we drop it before it reuses the bytes). They
        // leave the basis budget here, even if the request waits below:
        // the receiver counts them free once it has sent the request.
        let mut held = std::mem::take(&mut f.bases);
        self.basis_held -= std::mem::take(&mut f.bases_held);
        match f.m.step(FileEvent::Need { list: n.list }) {
            FileStep::Unsent => bail!(
                "protocol error: NeedChunks for chunk list {} of file id {file_id}, which has had {} lists",
                n.list,
                f.m.lists_sent()
            ),
            FileStep::Serve => {}
            // A request about another list than the latest names that
            // list's chunks, which are not ours: an older list, or the
            // latest while a retry is under way (its new list not sent
            // yet). The receiver asks anew once it has the newer list;
            // answering with ours would send chunks it did not ask for,
            // against a route it may still hold for the old list, which
            // refuses the stream (#620).
            _ => {
                tracing::debug!(
                    file_id,
                    list = n.list,
                    latest = f.m.lists_sent(),
                    "NeedChunks about an older chunk list"
                );
                return Ok(());
            }
        }
        // The receiver may ask again for chunks its streams did not deliver.
        let Some(digest) = f.digest.clone() else {
            // Served only about the latest list of the current generation,
            // whose digest went out with it; a retry drops the digest and
            // starts a new generation.
            unreachable!("a file serving its latest list has its digest")
        };
        let idxs: Vec<u32> = n
            .chunk_idx
            .into_iter()
            .filter(|&i| (i as usize) < digest.chunks.len())
            .collect();
        // What the receiver holds of the chunks it asks for: those start
        // there (`data_stream::split_ranges` ignores a count that is not less
        // than the chunk).
        let from: BTreeMap<u32, u32> = if n.held.is_empty() {
            BTreeMap::new()
        } else {
            let asked: HashSet<u32> = idxs.iter().copied().collect();
            n.held
                .into_iter()
                .filter(|(i, n)| *n > 0 && asked.contains(i))
                .collect()
        };
        // Everything not requested so far is matched. An empty request says
        // nothing (it may be "nothing for now", with chunks that have a
        // basis still to come), so it reports nothing: a file the receiver
        // needs nothing of is accounted for by its `FileDone`.
        if !idxs.is_empty() {
            f.requested.extend(idxs.iter().copied());
            let needed: u64 = f
                .requested
                .iter()
                .map(|&i| digest.chunks[i as usize].len as u64)
                .sum();
            // Shown as matched now; counted from the receiver's DONE, which
            // knows what it really reused.
            let matched = digest.size.saturating_sub(needed);
            if f.started.is_none() {
                f.started = super::wait_start(&self.ctx.meter);
            }
            self.ctx
                .bus
                .emit(super::Event::FileMatched(f.path.clone(), matched));
        }
        if idxs.is_empty() {
            return Ok(()); // The receiver has everything; wait for its ack.
        }
        let bases: HashMap<u32, Basis> = idxs
            .iter()
            .filter_map(|i| held.remove_entry(i))
            .map(|(i, (b, _))| (i, b))
            .collect();
        drop(held);
        if f.task.is_some() {
            // At most one send task per file: a request that arrives while
            // one runs (a batch, a re-request, a repeat) joins the file's
            // pending request, sent when the running task is done. A chunk
            // is in it once (with the basis of its latest request), so it
            // never holds more than the file's chunks.
            let p = f.pending.get_or_insert_with(Pending::default);
            for i in &idxs {
                p.bases.remove(i);
                p.held.remove(i);
            }
            p.idxs.extend(idxs);
            p.bases.extend(bases);
            p.held.extend(from);
            return Ok(());
        }
        self.spawn_send(file_id, idxs, bases, from);
        Ok(())
    }

    /// Starts the file's send task for `idxs` (the file is in flight, with
    /// a digest, and has no send task running).
    #[cfg_attr(not(feature = "test-hooks"), allow(unused_mut))]
    fn spawn_send(
        &mut self,
        file_id: u64,
        idxs: Vec<u32>,
        mut bases: HashMap<u32, Basis>,
        held: BTreeMap<u32, u32>,
    ) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        let Some(digest) = f.digest.clone() else {
            return;
        };
        #[cfg(feature = "test-hooks")]
        let hook = if f.hooked {
            None
        } else {
            f.hooked = true;
            self.ctx.hooks.on_first_chunk_sent.clone()
        };
        let (gen, key, sender, events, clone) = (
            f.m.gen(),
            self.ctx.key(&f.path),
            self.sender.clone(),
            self.events.clone(),
            f.cloned.clone(),
        );
        // Each stream ends with the mark that the source is unchanged, so
        // the receiver need not ask with `MayPlace`; not from a clone or
        // with `--paranoid`, whose checks before placing hash again.
        #[cfg(feature = "test-hooks")]
        let compare_stat = !self.ctx.hooks.skip_place_stat && !self.ctx.hooks.no_change_checks();
        #[cfg(not(feature = "test-hooks"))]
        let compare_stat = !self.ctx.hooks.no_change_checks();
        #[cfg(feature = "test-hooks")]
        let marks = !self.ctx.hooks.no_stream_marks;
        #[cfg(not(feature = "test-hooks"))]
        let marks = true;
        let end = match f.hash_stat {
            Some(hashed) if marks && clone.is_none() && !self.ctx.opts.paranoid => {
                Some(StreamEnd {
                    list: f.m.lists_sent(),
                    hashed: compare_stat.then_some(hashed),
                })
            }
            _ => None,
        };
        if let Some(e) = end {
            f.m.step(FileEvent::Marked { list: e.list });
        }
        #[cfg(feature = "test-hooks")]
        let (path, hooks_ctx) = (f.path.clone(), self.ctx.clone());
        f.streams += 1;
        let send_span = tracing::debug_span!(parent: &f.span, "send");
        let task = self.tasks.start(|task, sent| {
            async move {
                #[cfg(feature = "test-hooks")]
                hooks_ctx.hooks.held(super::Step::Send, &path).await;
                #[cfg(feature = "test-hooks")]
                let failed = hooks_ctx.hooks.failure(super::Step::Send, &path);
                #[cfg(feature = "test-hooks")]
                let result = match hook {
                    _ if failed.is_some() => Err(failed.expect("a failure")),
                    Some(h) if idxs.len() > 1 => {
                        let first: HashMap<u32, Basis> =
                            bases.remove_entry(&idxs[0]).into_iter().collect();
                        match sender
                            .send_chunks_counted(
                                file_id,
                                &key,
                                &digest,
                                &idxs[..1],
                                first,
                                &held,
                                &sent,
                                clone.clone(),
                                end,
                            )
                            .await
                        {
                            Ok(n) => {
                                h(&path).await;
                                sender
                                    .send_chunks_counted(
                                        file_id,
                                        &key,
                                        &digest,
                                        &idxs[1..],
                                        bases,
                                        &held,
                                        &sent,
                                        clone,
                                        end,
                                    )
                                    .await
                                    .map(|m| n + m)
                            }
                            Err(e) => Err(e),
                        }
                    }
                    _ => {
                        sender
                            .send_chunks_counted(
                                file_id, &key, &digest, &idxs, bases, &held, &sent, clone, end,
                            )
                            .await
                    }
                };
                #[cfg(not(feature = "test-hooks"))]
                let result = sender
                    .send_chunks_counted(
                        file_id, &key, &digest, &idxs, bases, &held, &sent, clone, end,
                    )
                    .await;
                let _ = events.send(Ev::Send(Done::Sent {
                    file_id,
                    gen,
                    task,
                    result,
                }));
            }
            .instrument(send_span)
        });
        f.task = Some(task);
        #[cfg(feature = "test-hooks")]
        if let Some(p) = &self.ctx.hooks.send_tasks_peak {
            p.fetch_max(self.tasks.len(), std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn on_sent(&mut self, file_id: u64, gen: u32, task: u64, result: io::Result<u64>) {
        if !self.tasks.finished(task) {
            return; // Aborted with its file, its bytes counted then.
        }
        if let Some(f) = self.files.get_mut(&file_id) {
            // The file's only send task (of this generation or an older one).
            if f.task == Some(task) {
                f.task = None;
            }
            // The last send of the current generation: only the ack is left.
            // (A superseded send must not mark the re-offered file sent.)
            if f.m.gen() == gen {
                f.streams = f.streams.saturating_sub(1);
                if f.streams == 0 && f.pending.is_none() && result.is_ok() {
                    self.ctx.bus.emit(super::Event::FileSent(f.path.clone()));
                }
            }
        }
        match result {
            // Counted even if the file was acknowledged meanwhile.
            Ok(b) => {
                self.bytes += b;
                self.ctx
                    .progress
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            // A late send's error (of an older generation, or once the
            // receiver may place the file and has every chunk verified)
            // changes nothing.
            Err(e) => {
                // The file changed under us: never send stale data.
                let end = if e.kind() == io::ErrorKind::InvalidData {
                    SendEnd::Changed
                } else {
                    SendEnd::Failed
                };
                let step = self
                    .files
                    .get_mut(&file_id)
                    .map(|f| f.m.step(FileEvent::SendFailed { gen, end }));
                match step {
                    Some(FileStep::Retry(r)) => self.retried(file_id, r, e.to_string()),
                    Some(FileStep::GiveUp) => self.source_error(file_id, e.to_string()),
                    // Nothing to tell: a newer chunk list replaced this one,
                    // or the receiver has every chunk verified. Any other
                    // failed send must end in one of the two above, since the
                    // receiver may not know which file its stream was for
                    // (#655, see `read_stream` in `receiver/file_io.rs`).
                    _ => {}
                }
            }
        }
        // What was requested while the task ran (a retry dropped it).
        if let Some(p) = self.files.get_mut(&file_id).and_then(|f| f.pending.take()) {
            self.spawn_send(file_id, p.idxs.into_iter().collect(), p.bases, p.held);
        }
    }

    /// The receiver has verified the file and asks whether to place it.
    fn on_may_place(&mut self, m: MayPlace) -> anyhow::Result<()> {
        let file_id = m.file_id;
        self.planned("MayPlace", file_id)?;
        #[cfg(feature = "test-hooks")]
        if let Some(h) = &self.ctx.hooks.drop_before_verdict {
            if h.queued() {
                tracing::warn!("fault injection: dropping the connection before a verdict");
                self.ctx.conn.close(99u32.into(), b"fault");
                return Ok(());
            }
        }
        let gen = m.gen;
        let answer = |changed| {
            Msg::PlaceVerdict(PlaceVerdict {
                file_id,
                changed,
                gen,
            })
        };
        // Given up: our `SourceError` is on its way, or there already.
        let Some(f) = self.files.get_mut(&file_id) else {
            self.out.send(answer(true));
            return Ok(());
        };
        match f.m.step(FileEvent::MayPlace { list: gen }) {
            FileStep::Unsent => bail!(
                "protocol error: MayPlace for chunk list {gen} of file id {file_id}, \
                 which has had {} lists",
                f.m.lists_sent()
            ),
            // The receiver asks once per list, whether the verdict was
            // given already or the checks still run: a repeat is not a
            // second check (a re-hash under `--paranoid`) or a retry of a
            // file being placed.
            FileStep::Repeated => {
                bail!("protocol error: a second MayPlace for chunk list {gen} of file id {file_id}")
            }
            // Not about the latest digest: a list older than the last sent,
            // or the last sent while a retry is under way (re-digesting, or
            // its new list waiting for room). The receiver holds a stale
            // file; `changed` makes it drop it (it would otherwise wait for
            // a verdict), and the retry already under way needs no other.
            FileStep::Stale => {
                self.out.send(answer(true));
                return Ok(());
            }
            // No checks run: the machine takes a list up for checks once,
            // and the retry before a newer list cancels those for an older
            // one.
            FileStep::Check => debug_assert!(f.verdicting.is_none(), "checks run unanswered"),
            step => unreachable!("{step:?} for a MayPlace"),
        }
        let verdict = self.verdict(file_id, gen);
        self.give_verdict(file_id, gen, verdict);
        Ok(())
    }

    /// Answers the receiver's `MayPlace` about chunk list `list` (the file
    /// is in flight and the list its latest), unless the answer comes
    /// later.
    fn give_verdict(&mut self, file_id: u64, list: u32, verdict: Verdict) {
        let answer = |changed| {
            Msg::PlaceVerdict(PlaceVerdict {
                file_id,
                changed,
                gen: list,
            })
        };
        let unchanged = match verdict {
            Verdict::Later => return,
            Verdict::Place => true,
            Verdict::Changed(_) => false,
        };
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        match f.m.step(FileEvent::Checked { list, unchanged }) {
            FileStep::Place => self.out.send(answer(false)),
            FileStep::Changed(r) => {
                // The verdict first: the receiver drops what it verified,
                // then takes the new list (or our give-up).
                self.out.send(answer(true));
                let Verdict::Changed(why) = verdict else {
                    unreachable!("changed")
                };
                self.retried(file_id, r, why);
            }
            _ => {}
        }
    }

    /// The checks before placing are done (see [`SenderRole::verdict`]).
    fn on_verdict(&mut self, file_id: u64, gen: u32, list: u32, verdict: Verdict) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return; // Removed meanwhile, and answered then.
        };
        match f.verdicting {
            Some((_, l)) if l == list => f.verdicting = None,
            // Answered already, by a retry.
            _ => return,
        }
        // Still about the latest digest: only a retry makes a newer one, and
        // it takes `verdicting` first.
        debug_assert!(
            f.m.gen() == gen && f.m.st() == FileSt::Checking { list },
            "a stale verdict"
        );
        self.give_verdict(file_id, list, verdict);
    }

    /// Aborts a file's checks before placing (taken from its `verdicting`),
    /// if they ran, and answers the `MayPlace` they were for: the file is
    /// retried or given up.
    fn cancel_verdict(&self, file_id: u64, checks: Option<(tokio::task::AbortHandle, u32)>) {
        if let Some((task, list)) = checks {
            task.abort();
            self.out.send(Msg::PlaceVerdict(PlaceVerdict {
                file_id,
                changed: true,
                gen: list,
            }));
        }
    }

    /// Whether the receiver may place the file (which is in flight, with a
    /// hash stat), about chunk list `list`: its source must still be as it
    /// was hashed. The checks run off the main loop (a slow filesystem must
    /// not stall it) and answer through `Done::Verdict`: they stat the
    /// source again and compare it with the hash stat, and with
    /// `--paranoid` hash it again and compare that with the digest sent.
    fn verdict(&mut self, file_id: u64, list: u32) -> Verdict {
        let Some(f) = self.files.get_mut(&file_id) else {
            unreachable!("checks start only for a file in flight")
        };
        // Taken up only about the latest list of the current generation:
        // hashed, and its digest sent (see `on_need`).
        let (Some(hashed), Some(digest)) = (f.hash_stat, f.digest.clone()) else {
            unreachable!("a file checked before placing has its hash stat and digest")
        };
        #[cfg(feature = "test-hooks")]
        let compare_stat = !self.ctx.hooks.skip_place_stat;
        #[cfg(not(feature = "test-hooks"))]
        let compare_stat = true;
        let check = PlaceCheck {
            path: f.path.clone(),
            cloned: f.cloned.is_some(),
            key: self.ctx.key(&f.path),
            hashed,
            digest,
            append_from: f.append_from,
            compare_stat,
            rehash: self.ctx.opts.paranoid,
        };
        let (ctx, events, gen) = (self.ctx.clone(), self.events.clone(), f.m.gen());
        let span = tracing::debug_span!(parent: &f.span, "verdict");
        let task = tokio::spawn(
            async move {
                #[cfg(feature = "test-hooks")]
                ctx.hooks.held(super::Step::Check, &check.path).await;
                let verdict = check.run(&ctx).await;
                let _ = events.send(Ev::Send(Done::Verdict {
                    file_id,
                    gen,
                    list,
                    verdict,
                }));
            }
            .instrument(span),
        );
        f.verdicting = Some((task.abort_handle(), list));
        Verdict::Later
    }

    /// How a file ended on the receiver. One without a status it can send
    /// is a protocol error.
    fn on_ack(&mut self, a: FileAck) -> anyhow::Result<()> {
        let file_id = a.file_id;
        let status = match Status::try_from(a.status) {
            Ok(Status::Unspecified) | Err(_) => {
                bail!(
                    "protocol error: FileAck for file id {file_id} with status {}",
                    a.status
                )
            }
            Ok(s) => s,
        };
        self.planned("FileAck", file_id)?;
        let Some(f) = self.files.get_mut(&file_id) else {
            // Late: a file given up is never placed (the receiver places
            // only on our verdict, see `FileStep::Unplaced`), so this ack
            // changes nothing.
            tracing::debug!(file_id, "FileAck for a file no longer in flight");
            return Ok(());
        };
        let end = match status {
            Status::Done => AckEnd::Done,
            Status::HashMismatch => AckEnd::HashMismatch,
            Status::WriteError => AckEnd::WriteError,
            Status::Unspecified => unreachable!("refused above"),
        };
        match f.m.step(FileEvent::Ack(end)) {
            FileStep::Placed => {
                self.ctx
                    .progress
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                self.ctx.meter.add(Counter::BytesMatched, a.matched);
                if let Some(f) = self.remove_file(file_id) {
                    let size = f.digest.as_ref().map_or(0, |d| d.size);
                    // A file left in place is not a transfer: the receiver
                    // leaves it out of these too.
                    if a.in_place {
                        self.ctx.bus.emit(super::Event::FileInPlace(f.path));
                    } else {
                        super::record_file(&self.ctx.meter, f.started, size);
                        self.placed_size += size;
                        self.ctx.bus.emit(super::Event::FileDone(f.path, size));
                    }
                }
                self.files_placed += 1;
                // `SessionDone` leaves such a file out of its count too.
                if !a.in_place {
                    self.ctx
                        .tally
                        .files_placed
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                self.persist.done(file_id);
                #[cfg(feature = "test-hooks")]
                if let Some(f) = &self.ctx.fault {
                    f.observe_placed(self.files_placed, &self.ctx.conn);
                }
            }
            FileStep::Retry(r) => self.retried(file_id, r, "whole-file hash mismatch".into()),
            FileStep::Failed => {
                if let Some(f) = self.remove_file(file_id) {
                    self.final_stats.remove(&f.path);
                    let msg = format!("receiver: {}", a.message);
                    tracing::info!(path = ?f.path, error = %msg, "file failed");
                    self.ctx
                        .bus
                        .emit(super::Event::Failed(f.path.clone(), msg.clone()));
                    self.errors.push((f.path, msg));
                }
            }
            FileStep::Unplaced => {
                bail!("protocol error: FileAck DONE for file id {file_id} before PlaceVerdict")
            }
            step => unreachable!("{step:?} for an ack"),
        }
        Ok(())
    }

    /// The receiver has planned every path and has nothing in flight:
    /// `--paranoid`'s final re-check (see [`recheck`]) starts.
    fn on_settle(&mut self) -> anyhow::Result<()> {
        let mut stats = std::mem::take(&mut self.final_stats);
        // The walk is over (the receiver had our ListingEnd): what is left
        // in `listed` was never planned, and is checked against its walk stat.
        for (path, walked) in self
            .listed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
        {
            stats.entry(path).or_insert(walked);
        }
        let mut stats: Vec<(RelPath, Freshness)> = stats.into_iter().collect();
        if self.ctx.hooks.no_change_checks() {
            stats.clear();
        }
        stats.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        tracing::debug!(files = stats.len(), "final re-check");
        self.rechecking = Some(tokio::spawn(
            recheck(
                self.ctx.clone(),
                self.out.clone(),
                self.events.clone(),
                stats,
                self.replanned.clone(),
            )
            .instrument(tracing::Span::current()),
        ));
        Ok(())
    }

    /// One name the receiver is about to link (`-H`, see `CheckLink`):
    /// handed to the checker task.
    fn on_check_link(&mut self, c: CheckLink) -> anyhow::Result<()> {
        refuse_long_link_path(&c)?;
        let path = match receiver_path(&c.path) {
            Err(Some(why)) => bail!("protocol error: CheckLink with an invalid path: {why}"),
            r => r.ok(),
        };
        let (Some(path), Some(want)) = (path, c.want) else {
            bail!("protocol error: CheckLink without a path or a stat");
        };
        let want = super::parts::freshness_of(&want);
        self.link_backlog += link_wire_len(&path);
        #[cfg(feature = "test-hooks")]
        if let Some(p) = &self.ctx.hooks.link_backlog_peak {
            p.fetch_max(self.link_backlog, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = self.link_checker().send((path, want));
        Ok(())
    }

    /// The way to the checker task, started on first use.
    fn link_checker(&mut self) -> &mpsc::UnboundedSender<(RelPath, Freshness)> {
        let (ctx, out, replanned) = (&self.ctx, &self.out, &self.replanned);
        let (task, events) = (&mut self.link_task, &self.events);
        self.link_tx.get_or_insert_with(|| {
            // Unbounded, but the main loop stops reading the receiver's
            // frames while `link_backlog` is at its limit.
            let (tx, rx) = mpsc::unbounded_channel();
            *task = Some(tokio::spawn(
                check_links(
                    ctx.clone(),
                    out.clone(),
                    events.clone(),
                    rx,
                    replanned.clone(),
                )
                .instrument(tracing::Span::current()),
            ));
            tx
        })
    }

    /// The receiver has sent every `CheckLink`: the checker answers the
    /// last of them, then `LinksChecked`.
    fn on_check_links_end(&mut self) -> anyhow::Result<()> {
        self.link_checker();
        // Closing the way in ends the checker once it has drained it.
        self.link_tx = None;
        Ok(())
    }

    /// The final re-check is over: what it found counts in the outcome.
    fn on_rechecked(&mut self, vanished: Vec<RelPath>, errors: Vec<(RelPath, String)>) {
        for (path, msg) in &errors {
            self.ctx
                .bus
                .emit(super::Event::Failed(path.clone(), msg.clone()));
        }
        self.errors.extend(errors);
        self.vanished = vanished;
    }

    /// Folds the receiver's own per-path errors in: not for a path this side
    /// failed itself (the receiver only echoes it), nor one already known
    /// from a file ack. The receiver may give one path more than one: a
    /// directory that failed, then how many entries below it went with it.
    fn on_session_done(&mut self, d: SessionDone) {
        tracing::debug!(
            files = d.files_placed,
            bytes = d.bytes_received,
            "receiver done"
        );
        for e in d.errors {
            let path = RelPath::new(&e.path).unwrap_or_default();
            let msg = format!("receiver: {}", e.message);
            let known = self
                .errors
                .iter()
                .any(|(p, m)| *p == path && (*m == msg || !m.starts_with("receiver: ")));
            if !known {
                self.errors.push((path, msg));
            }
        }
        let paths = |v: &[Vec<u8>]| -> Vec<RelPath> {
            v.iter().filter_map(|p| RelPath::new(p).ok()).collect()
        };
        self.deleted = paths(&d.deleted_paths);
        self.deleted_omitted = d.deleted_omitted;
        self.would_delete = paths(&d.would_delete_paths);
        self.would_delete_omitted = d.would_delete_omitted;
        for p in &self.deleted {
            self.ctx.bus.emit(super::Event::Itemized(
                p.clone(),
                crate::plan::DELETING.into(),
            ));
            self.ctx.bus.emit(super::Event::Deleted(p.clone()));
        }
        for p in &self.would_delete {
            self.ctx.bus.emit(super::Event::WouldDelete(p.clone()));
        }
        self.created = d.created;
        self.peer_listed = d.listed.as_ref().map(crate::scan::ListStats::from_wire);
        self.peer_warnings = d.warnings.clone();
        // The receiver knows what it placed: a file whose content was
        // already there is acknowledged DONE but settled in place, a
        // metadata-only update rather than a transfer.
        self.files_placed = d.files_placed;
        self.placed_size = d.placed_size;
        self.max_delete_reached = d.max_delete_reached;
        if d.deleted_omitted + d.would_delete_omitted > 0 {
            tracing::info!(
                deleted = d.deleted_omitted,
                would_delete = d.would_delete_omitted,
                "the receiver reported more deleted paths than listed"
            );
        }
    }
}

/// A `CheckLink` whose path is longer than any `PlanItem` may name is a
/// protocol error, before anything else about it is looked at.
fn refuse_long_link_path(c: &CheckLink) -> anyhow::Result<()> {
    if c.path.len() > MAX_PLAN_PATH {
        bail!(
            "protocol error: CheckLink with a path of {} bytes",
            c.path.len()
        );
    }
    Ok(())
}

/// Drops the file's bases, and their bytes from the session's count.
fn drop_bases(basis_held: &mut usize, f: &mut SFile) {
    f.bases.clear();
    *basis_held -= std::mem::take(&mut f.bases_held);
}

/// The checks before the receiver may place a file (see
/// [`SenderRole::verdict`]).
struct PlaceCheck {
    /// The file, for messages.
    path: RelPath,
    /// Sent from a clone (`--paranoid`), which cannot have changed: placed
    /// whatever the source did since, which is only worth a note.
    cloned: bool,
    key: RelPath,
    /// The stat the digest was taken under.
    hashed: Freshness,
    /// The digest whose chunk list was sent.
    digest: Arc<FileDigest>,
    append_from: Option<u64>,
    /// Compare the source's stat with `hashed` (off only in tests).
    compare_stat: bool,
    /// `--paranoid`: hash the source again and compare it with `digest`.
    rehash: bool,
}

impl PlaceCheck {
    /// The source of a file sent from its clone changed since it was
    /// cloned. Not an error: the clone is a state the source really held.
    fn note_outdated(&self, ctx: &Ctx) {
        tracing::info!(
            "{}: source changed after it was cloned; sent the clone",
            crate::fs::paths::escape_path(self.path.as_bytes())
        );
        ctx.hooks.event("clone-outdated", &self.path);
    }

    async fn run(self, ctx: &Ctx) -> Verdict {
        if ctx.hooks.no_change_checks() {
            return Verdict::Place;
        }
        let (base, rel) = (ctx.base.clone(), self.key.clone());
        let (entry, ctime) = match blocking(move || crate::fs::meta::lstat_beneath(&base, &rel))
            .await
        {
            Ok(s) => s,
            Err(e) if self.cloned => {
                tracing::debug!(path = ?self.key, error = %e, "source not found before placing");
                self.note_outdated(ctx);
                return Verdict::Place;
            }
            Err(e) => {
                tracing::debug!(path = ?self.key, error = %e, "source not found before placing");
                return Verdict::Changed("changed after it was hashed".into());
            }
        };
        if self.cloned {
            if freshness_of_entry(&entry, ctime) != self.hashed {
                self.note_outdated(ctx);
            }
            return Verdict::Place;
        }
        if self.compare_stat && freshness_of_entry(&entry, ctime) != self.hashed {
            return Verdict::Changed("changed after it was hashed".into());
        }
        if !self.rehash {
            return Verdict::Place;
        }
        // A second, full read on the verifying hasher's workers: the hash
        // index is not asked (it always re-reads).
        let again = if entry.kind() != Kind::Regular {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no longer a regular file",
            ))
        } else if let Some(from) = self.append_from {
            let (base, local, key) = (ctx.base.clone(), ctx.local_key(&self.key), self.key.clone());
            ctx.verify
                .bounded_read(entry.size, move || {
                    tail_digest(&base, &local, &key, from, true)
                })
                .await
        } else {
            let item = ScanItem {
                path: self.key.clone(),
                entry,
                ctime,
            };
            ctx.verify.digest(&item).await
        };
        match again {
            // The whole digest: an `APPEND` tail's has no whole-file hash,
            // only its chunks' hashes.
            Ok(h) if h.digest == *self.digest => Verdict::Place,
            Ok(_) => Verdict::Changed("changed after it was sent".into()),
            Err(e) => {
                tracing::debug!(path = ?self.key, error = %e, "second hash before placing failed");
                Verdict::Changed("changed after it was sent".into())
            }
        }
    }
}

/// The chunk list of `full` (index key `key`) from `from` on (an `APPEND`
/// tail): chunked from that offset, records at absolute offsets, no
/// whole-file hash. Like [`crate::hasher::Hasher::digest`], it fails if the
/// file changes while it is read.
fn tail_digest(
    base: &std::path::Path,
    local: &RelPath,
    key: &RelPath,
    from: u64,
    check: bool,
) -> io::Result<Hashed> {
    // The open's type check already took the file's stat. No symlink is
    // followed on the way from the base.
    let (file, st) = crate::fs::safe::open_regular_beneath_stat(base, local)?;
    tail_digest_at(file, &st, key, from, check)
}

/// [`tail_digest`] of the open `file` (a clone, `--paranoid`).
fn tail_digest_of(file: std::fs::File, key: &RelPath, from: u64) -> io::Result<Hashed> {
    let st = crate::platform::fstat(&file)?;
    tail_digest_at(file, &st, key, from, true)
}

/// [`tail_digest`] of the open `file`, whose stat is `st`.
fn tail_digest_at(
    mut file: std::fs::File,
    st: &crate::platform::Stat,
    key: &RelPath,
    from: u64,
    check: bool,
) -> io::Result<Hashed> {
    use std::io::{Read, Seek, SeekFrom};
    let (entry, ctime) = crate::fs::meta::stat_entry_with_ctime(st, key);
    let opened = freshness_of_entry(&entry, ctime);
    let size = opened.size;
    if size < from {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "shorter than the receiver's copy; not an append",
        ));
    }
    file.seek(SeekFrom::Start(from))?;
    let mut tail = irsync_proto::chunk::digest_reader((&mut file).take(size - from))?;
    if check {
        crate::hasher::check_unchanged(&file, key, opened)?;
    }
    for c in &mut tail.chunks {
        c.offset += from;
    }
    Ok(Hashed {
        digest: FileDigest {
            size,
            hash: [0; 32],
            chunks: tail.chunks,
        },
        stat: opened,
    })
}

/// `--paranoid`: the session's clones, named after it.
fn clones_for(ctx: &Ctx) -> Option<Arc<Clones>> {
    if !ctx.opts.paranoid || ctx.hooks.no_change_checks() {
        return None;
    }
    let clones = Clones::new(&super::control::hex(&ctx.session_id));
    // A test build makes clone folders only where a test allows them.
    #[cfg(feature = "test-hooks")]
    let clones = clones.within(ctx.hooks.clones_within.clone()?);
    Some(Arc::new(clones))
}

/// Closes the session's clones when dropped.
struct CloseClones(Arc<Clones>);

impl Drop for CloseClones {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// A clone of the file at index key `key`, if `clones` can make one. Where
/// none can be made the file itself is hashed (and, before placing, hashed
/// again): never an error.
async fn clone_of(clones: Option<Arc<Clones>>, ctx: &Ctx, key: &RelPath) -> Option<Arc<Cloned>> {
    let (clones, base, rel) = (clones?, ctx.base.clone(), ctx.local_key(key));
    match blocking(move || {
        clones.clone_file_beneath(&base, &rel, || {
            crate::fs::safe::open_regular_beneath_stat(&base, &rel)
        })
    })
    .await
    {
        Ok(c) => c.map(Arc::new),
        Err(e) => {
            tracing::debug!(path = ?key, error = %e, "no clone; hashing the file itself");
            None
        }
    }
}

/// What the final re-check found for one listed file.
enum Rechecked {
    Same,
    /// Changed: its entry as it is now.
    Changed(Box<irsync_proto::v1::FileEntry>),
    /// Gone, or no longer a regular file.
    Vanished,
    /// Could not be stat'ed.
    Failed(String),
}

/// Paths the final re-check stats per blocking task.
const RECHECK_BATCH: usize = 256;

/// `--paranoid`'s final re-check: stats every path in `stats` again and
/// compares it with the stat it was listed or last hashed under. A changed
/// regular file goes to the receiver as a `RecheckChanged` (and into `replanned`,
/// so its new `PlanItem` is admitted), then the receiver gets `RecheckDone`
/// with the files gone and those that could not be stat'ed. The frames are
/// paced: their number is that of the files listed, not bounded by the
/// files in flight.
async fn recheck(
    ctx: Arc<Ctx>,
    out: Out,
    events: mpsc::UnboundedSender<Ev>,
    stats: Vec<(RelPath, Freshness)>,
    replanned: Arc<std::sync::Mutex<HashSet<RelPath>>>,
) {
    let (mut vanished, mut errors) = (Vec::new(), Vec::new());
    let mut names = crate::fs::ids::IdNames::new();
    for batch in stats.chunks(RECHECK_BATCH) {
        let (c, batch) = (ctx.clone(), batch.to_vec());
        let found = blocking(move || {
            Ok(batch
                .into_iter()
                .map(|(path, before)| {
                    c.activity
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let found = match crate::fs::meta::lstat_beneath(&c.base, &c.key(&path)) {
                        Ok((entry, _)) if entry.kind() != Kind::Regular => Rechecked::Vanished,
                        Ok((entry, ctime)) if freshness_of_entry(&entry, ctime) == before => {
                            Rechecked::Same
                        }
                        Ok((entry, _)) => Rechecked::Changed(Box::new(entry)),
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                            ) =>
                        {
                            Rechecked::Vanished
                        }
                        Err(e) => Rechecked::Failed(format!("final re-check: {e}")),
                    };
                    (path, found)
                })
                .collect::<Vec<_>>())
        })
        .await;
        let found = match found {
            Ok(f) => f,
            Err(e) => {
                errors.push((RelPath::root(), format!("final re-check: {e}")));
                break;
            }
        };
        for (path, found) in found {
            match found {
                Rechecked::Same => {}
                Rechecked::Changed(mut entry) => {
                    tracing::info!(?path, "changed during the sync; sending it again");
                    entry.path = path.as_bytes().to_vec();
                    names.attach(&mut entry);
                    ctx.families.entry_out(&mut entry);
                    replanned
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(path.clone());
                    out.send_paced(Msg::RecheckChanged(RecheckChanged {
                        entry: Some(wire_entry(*entry)),
                    }))
                    .await;
                }
                Rechecked::Vanished => {
                    tracing::info!(
                        "{}: vanished during the sync",
                        crate::fs::paths::escape_path(path.as_bytes())
                    );
                    vanished.push(path);
                }
                Rechecked::Failed(msg) => {
                    tracing::info!(?path, error = %msg, "final re-check");
                    errors.push((path, msg));
                }
            }
        }
    }
    let (capped, vanished_omitted) = super::receiver::capped_paths(&vanished);
    let settled = RecheckDone {
        vanished: capped,
        errors: capped_errors(&errors),
        vanished_omitted,
    };
    // Known to the main loop before the receiver can end the session.
    let _ = events.send(Ev::Send(Done::Rechecked { vanished, errors }));
    out.send_paced(Msg::RecheckDone(settled)).await;
}

/// `-H`'s link check (see `CheckLink`): each name the receiver is about to
/// link must still be exactly the file its target was hashed as (`want`):
/// a regular file the walk would list, with an equal stat. The change time
/// moves whenever a name is added to or removed from a file, and on every
/// write, so an equal stat means the name has held that content since the
/// target was hashed. Any other name goes back as `LinkChanged`: with its
/// entry as it is now when the walk would list it as a regular file (it is
/// then admitted to be planned once more, its retry used, as a re-planned
/// file is), without one when it is gone or of another kind. Ends, with
/// `LinksChecked`, once `rx` is closed and drained. Its frames are paced:
/// one per name, not bounded by the files in flight. It tells the main
/// loop what it takes off `rx` (`Done::LinksTaken`), which lets that many
/// more checks in.
async fn check_links(
    ctx: Arc<Ctx>,
    out: Out,
    events: mpsc::UnboundedSender<Ev>,
    mut rx: mpsc::UnboundedReceiver<(RelPath, Freshness)>,
    replanned: Arc<std::sync::Mutex<HashSet<RelPath>>>,
) {
    let mut names = crate::fs::ids::IdNames::new();
    let mut batch = Vec::with_capacity(RECHECK_BATCH);
    while rx.recv_many(&mut batch, RECHECK_BATCH).await > 0 {
        let todo = std::mem::take(&mut batch);
        let taken = todo.iter().map(|(p, _)| link_wire_len(p)).sum();
        let _ = events.send(Ev::Send(Done::LinksTaken(taken)));
        let paths: Vec<RelPath> = todo.iter().map(|(p, _)| p.clone()).collect();
        let c = ctx.clone();
        let found = blocking(move || {
            Ok(todo
                .into_iter()
                .filter_map(|(path, want)| {
                    c.activity
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if c.hooks.no_change_checks() {
                        return None;
                    }
                    if !admits(&c, &path) {
                        return Some((path, None));
                    }
                    match crate::fs::meta::lstat_beneath(&c.base, &c.key(&path)) {
                        // `want` is the stat as it was sent (`Families::stat_out`).
                        Ok((e, ctime)) if freshness_of_entry(&sent(&c, &e), ctime) == want => None,
                        Ok((e, _)) if e.kind() == Kind::Regular => Some((path, Some(e))),
                        _ => Some((path, None)),
                    }
                })
                .collect::<Vec<_>>())
        })
        .await;
        let unlinked = found.unwrap_or_else(|e| {
            // Not checked: not linked either.
            tracing::warn!(error = %e, "link check failed");
            paths.into_iter().map(|p| (p, None)).collect()
        });
        for (path, entry) in unlinked {
            let entry = entry.map(|mut e| {
                tracing::info!(
                    "{}: no longer the file it was a hard link to; sending it as a file",
                    crate::fs::paths::escape_path(path.as_bytes())
                );
                e.path = path.as_bytes().to_vec();
                names.attach(&mut e);
                ctx.families.entry_out(&mut e);
                replanned
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(path.clone());
                e
            });
            if entry.is_none() {
                tracing::info!(
                    "{}: no longer the file it was a hard link to, nor a regular file; not linked",
                    crate::fs::paths::escape_path(path.as_bytes())
                );
            }
            let name = match entry {
                Some(e) => link_changed::Name::Entry(wire_entry(e)),
                None => link_changed::Name::Failed(path.as_bytes().to_vec()),
            };
            out.send_paced(Msg::LinkChanged(LinkChanged { name: Some(name) }))
                .await;
        }
    }
    // Known to the main loop before the receiver can end the session.
    let _ = events.send(Ev::Send(Done::LinksChecked));
    out.send_paced(Msg::LinksChecked(LinksChecked {})).await;
}

/// `e` as this side's listing reported it to the peer (see
/// `Families::entry_out`).
fn sent(ctx: &Ctx, e: &irsync_proto::v1::FileEntry) -> irsync_proto::v1::FileEntry {
    let mut e = e.clone();
    ctx.families.entry_out(&mut e);
    e
}

/// A path the receiver names (`PlanItem`, `CheckLink`) as a path inside
/// the tree: a canonical [`RelPath`] (else `Err(None)`) whose every
/// component the name rule of [`crate::fs::names`] lets this system hold
/// (else `Err(Some(why))`; never on Unix, where that rule refuses
/// nothing). Checked where the path enters, before it is kept or looked
/// at: on Windows a component such as `..\x` or `C:\x` must never reach
/// anything that could read it as a path.
fn receiver_path(bytes: &[u8]) -> Result<RelPath, Option<&'static str>> {
    let path = RelPath::new(bytes).map_err(|_| None)?;
    match crate::fs::names::refused_path(&path, crate::platform::Platform::CURRENT) {
        Some(why) => Err(Some(why)),
        None => Ok(path),
    }
}

/// Whether this side's listing would hold `path` as a regular file: in a
/// single-file session only the file's wire name, checked under its local
/// name; else as [`walk_admits`] says.
fn admits(ctx: &Ctx, path: &RelPath) -> bool {
    if ctx.single.as_ref().is_some_and(|s| *path != s.wire) {
        return false;
    }
    walk_admits(&ctx.root, ctx.local(path), &ctx.filters, ctx.volume_top)
}

/// Whether the walk (from `root`, with `filters`) would list `path` as a
/// regular file: no component is a symlink or excluded, the file is regular
/// and is not one of irsync's own temporary files, nor below a name the
/// system keeps for itself when `root` is the top of a volume
/// (`volume_top`, see `engine::system_keeps`).
///
/// `path` comes from the receiver. It is never made into a path of this
/// system: `root` is opened by name (a link in it is followed: a name this
/// side trusts), and each component is
/// looked at (`Dir::stat`, no link followed) in the directory held open
/// above it, then opened from there (`Dir::open_dir`, no link followed).
/// So a component is only ever one name in one directory (on Windows one
/// holding `\` or `:` is refused by `Dir`, never read as a path), and a
/// directory swapped for a link meanwhile ends the walk.
///
/// Opening a directory needs read permission on it, where looking a name
/// up by path needed only search permission. So on Unix a directory on
/// the way that the daemon may search but not read (`--x`) now makes the
/// path not admitted, where a path-based walk admitted it and the read
/// that followed failed ("Permission denied"). Either way the file is not
/// sent and the session goes on; only the message differs. The walk could
/// never have listed such a path.
fn walk_admits(root: &Path, path: &RelPath, filters: &FilterSet, volume_top: bool) -> bool {
    use crate::platform::{Dir, Kind as FsKind};
    if path.as_bytes().is_empty()
        || is_own_temp(path)
        || super::engine::system_keeps(volume_top, path)
    {
        return false;
    }
    let comps: Vec<&[u8]> = path.components().collect();
    let Ok(mut dir) = Dir::open_root(root) else {
        return false;
    };
    let mut rel = Vec::new();
    for (i, c) in comps.iter().enumerate() {
        if i > 0 {
            rel.push(b'/');
        }
        rel.extend_from_slice(c);
        let last = i + 1 == comps.len();
        let Ok(r) = RelPath::new(&rel) else {
            return false;
        };
        let Ok(st) = dir.stat(c) else {
            return false;
        };
        let kind_ok = if last {
            st.kind == FsKind::File
        } else {
            st.kind == FsKind::Dir && !crate::platform::is_clone_dir(c)
        };
        if !kind_ok || filters.matches(&r, !last) == FilterVerdict::Exclude {
            return false;
        }
        if !last {
            let Ok(next) = dir.open_dir(c) else {
                return false;
            };
            dir = next;
        }
    }
    true
}

/// Runs the sender role until the receiver's `SessionDone`.
pub(super) async fn run(
    ctx: Arc<Ctx>,
    out: Out,
    listing_out: ListingOut,
    events_tx: mpsc::UnboundedSender<Ev>,
    mut events: Events,
    mut peer: PeerEvents,
) -> anyhow::Result<Outcome> {
    let hashed_before = ctx.files_hashed();
    let root = ctx.root.clone();
    let root_ok = blocking(move || {
        Ok(crate::platform::native_path(&root)
            .and_then(std::fs::metadata)
            .is_ok_and(|m| m.is_dir()))
    })
    .await
    .unwrap_or(false);
    if !root_ok {
        bail!("source {} is not a directory", ctx.root.display());
    }
    let persist = Persister::start(&ctx).await;
    let sender = Arc::new(Sender::new(
        ctx.conn.clone(),
        ctx.session_id,
        ctx.base.clone(),
        ctx.hasher.clone(),
        ctx.opts.parallel,
        DEFAULT_SPLIT_THRESHOLD,
        ctx.opts.bwlimit,
    ));
    sender.set_meter(ctx.meter.clone());
    sender.set_stream_bytes(ctx.stream_bytes.clone());
    if let Some(c) = ctx.opts.compress {
        sender.set_compress(c);
    }
    {
        let (bus, activity) = (ctx.bus.clone(), ctx.activity.clone());
        #[cfg(feature = "test-hooks")]
        let (fault, conn, wire) = (
            ctx.fault.clone(),
            ctx.conn.clone(),
            std::sync::atomic::AtomicU64::new(0),
        );
        sender.set_progress(Arc::new(move |path, p| {
            activity.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            match p {
                SendProgress::Opened { size } => {
                    bus.emit(super::Event::FileStart(path.clone(), size))
                }
                SendProgress::Sent(n) => {
                    bus.emit(super::Event::FileBytes(path.clone(), n));
                    bus.emit(super::Event::Bytes(n));
                    // The fault counts bytes as they go on the wire, chunk by
                    // chunk, like the receiver's; a per-send count would fire
                    // only after every parallel stream had already left.
                    #[cfg(feature = "test-hooks")]
                    if let Some(f) = &fault {
                        let total = wire.fetch_add(n, std::sync::atomic::Ordering::Relaxed) + n;
                        f.observe(total, &conn);
                    }
                }
            }
        }));
    }
    #[cfg(feature = "test-hooks")]
    if let Some(t) = ctx.hooks.truncate_streams.clone() {
        sender.set_truncate(t);
    }
    #[cfg(feature = "test-hooks")]
    if let Some(h) = ctx.hooks.before_stream_reset.clone() {
        sender.set_before_reset(h);
    }
    #[cfg(feature = "test-hooks")]
    if let Some(h) = ctx.hooks.before_stream_mark.clone() {
        sender.set_before_mark(h);
    }
    let clones = clones_for(&ctx);
    // However the session ends, its clones go with it.
    let _clones = clones.clone().map(CloseClones);
    let mut s = SenderRole {
        ctx: ctx.clone(),
        out: out.clone(),
        events: events_tx,
        sender,
        listed: Arc::default(),
        listing: Listing::Undecided(listing_out),
        files: HashMap::new(),
        clones,
        basis_held: 0,
        basis_budget: basis_budget(&ctx.hooks),
        lists: ListCredit::new(list_budget(&ctx.hooks)),
        list_budget: list_budget(&ctx.hooks),
        seen: HashSet::new(),
        files_placed: 0,
        bytes: 0,
        placed_size: 0,
        created: 0,
        peer_listed: None,
        peer_warnings: Vec::new(),
        tasks: SendTasks::default(),
        errors: Vec::new(),
        persist,
        transfer: TransferPhase::default(),
        deleted: Vec::new(),
        deleted_omitted: 0,
        would_delete: Vec::new(),
        would_delete_omitted: 0,
        max_delete_reached: false,
        final_stats: HashMap::new(),
        names: crate::fs::ids::IdNames::new(),
        replanned: Arc::default(),
        rechecking: None,
        link_tx: None,
        link_backlog: 0,
        link_backlog_limit: link_backlog(&ctx.hooks),
        link_task: None,
        session: SendSession::new(ctx.resumed, ctx.opts.settle, ctx.opts.check_links),
        vanished: Vec::new(),
    };
    if !ctx.resumed {
        s.decide(true);
    }
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let res: anyhow::Result<()> = loop {
        // Own completions before peer events (see `run_role`).
        let ev = tokio::select! {
            biased;
            _ = tick.tick() => {
                s.persist.bytes(s.bytes);
                s.persist.maybe_flush().await;
                continue;
            }
            Some(ev) = events.recv() => ev,
            // Not while too many link checks wait for the checker: the
            // receiver's frames then wait on its side (see `LINK_BACKLOG`).
            Some(ev) = peer.recv(), if s.link_backlog < s.link_backlog_limit => {
                #[cfg(feature = "test-hooks")]
                if let Some(d) = ctx.hooks.slow_peer_events {
                    tokio::time::sleep(d).await;
                }
                #[cfg(feature = "test-hooks")]
                if let (Some(gate), Ev::Ctrl(In::Itemized(_))) = (&ctx.hooks.hold_itemized, &ev) {
                    let _ = gate.clone().wait_for(|open| *open).await;
                }
                ev
            }
            else => break Err(anyhow::anyhow!("event channel closed")),
        };
        let frame = match &ev {
            Ev::PeerListing | Ev::PeerListingEnd(..) => Some(Frame::Listing),
            Ev::Ctrl(In::Plan(_)) => Some(Frame::Plan),
            Ev::Ctrl(In::Recheck(_)) => Some(Frame::Recheck),
            Ev::Ctrl(In::CheckLink(_)) => Some(Frame::CheckLink),
            Ev::Ctrl(In::CheckLinksEnd(_)) => Some(Frame::CheckLinksEnd),
            Ev::Ctrl(In::Done(_)) => Some(Frame::SessionDone {
                idle: s.files.is_empty(),
            }),
            Ev::Send(Done::Rechecked { .. }) => Some(Frame::RecheckDone),
            Ev::Send(Done::LinksChecked) => Some(Frame::LinksChecked),
            _ => None,
        };
        if let Ev::Ctrl(In::CheckLink(c)) = &ev {
            if let Err(e) = refuse_long_link_path(c) {
                break Err(e);
            }
        }
        match frame.map(|f| s.session.step(f)) {
            Some(SessionStep::ProtocolError(why)) => {
                break Err(anyhow::anyhow!("protocol error: {why}"))
            }
            Some(SessionStep::List) => s.decide(true),
            // A resumed plan with nothing left to request asks for the
            // final re-check first.
            Some(SessionStep::Take { resume: true }) => s.decide(false),
            _ => {}
        }
        #[cfg(feature = "test-hooks")]
        let counter = match &ev {
            Ev::Ctrl(_) => ctx.hooks.ctrl_handled.clone(),
            Ev::Send(Done::Sent { .. }) => ctx.hooks.sends_handled.clone(),
            _ => None,
        };
        let step = match ev {
            Ev::Send(Done::Digested {
                file_id,
                gen,
                result,
            }) => {
                s.on_digested(file_id, gen, result);
                Ok(())
            }
            Ev::Send(Done::Sent {
                file_id,
                gen,
                task,
                result,
            }) => {
                s.on_sent(file_id, gen, task, result);
                Ok(())
            }
            Ev::Send(Done::Verdict {
                file_id,
                gen,
                list,
                verdict,
            }) => {
                s.on_verdict(file_id, gen, list, verdict);
                Ok(())
            }
            Ev::Ctrl(In::Plan(p)) => s.on_plan(p),
            Ev::Ctrl(In::Recheck(_)) => s.on_settle(),
            Ev::Ctrl(In::CheckLink(c)) => s.on_check_link(c),
            Ev::Ctrl(In::CheckLinksEnd(_)) => s.on_check_links_end(),
            Ev::Send(Done::Rechecked { vanished, errors }) => {
                s.on_rechecked(vanished, errors);
                Ok(())
            }
            Ev::Send(Done::LinksTaken(n)) => {
                s.link_backlog = s.link_backlog.saturating_sub(n);
                Ok(())
            }
            Ev::Send(Done::LinksChecked) => Ok(()),
            Ev::Ctrl(In::Itemized(i)) => {
                s.on_itemized(i);
                Ok(())
            }
            Ev::Ctrl(In::ChunkBasis(b)) => s.on_basis(b),
            Ev::Ctrl(In::MayPlace(m)) => s.on_may_place(m),
            Ev::Ctrl(In::Need(n)) => s.on_need(n),
            Ev::Ctrl(In::Ack(a)) => s.on_ack(a),
            Ev::Ctrl(In::ListRoom(r)) => s
                .lists
                .grant(r.records)
                .map_err(|e| anyhow::anyhow!("protocol error: list room beyond the budget: {e}")),
            Ev::PeerListingEnd(e, _) => {
                if e.incomplete {
                    let msg = "the receiver's listing is incomplete".to_string();
                    // The session's errors report it, as an `irsync:` line.
                    tracing::debug!("{msg}");
                    s.errors.push((RelPath::root(), msg));
                }
                Ok(())
            }
            Ev::Ctrl(In::Done(d)) => {
                s.on_session_done(d);
                break Ok(());
            }
            Ev::Ctrl(In::Error(e)) => Err(PeerError(e.message).into()),
            Ev::Ctrl(In::Heartbeat(_) | In::ResumeTotals(_)) => {
                unreachable!("the control reader takes them (`side_info`)")
            }
            Ev::PeerEof => Err(TransportError(
                "the receiver closed the control stream before the session ended".into(),
            )
            .into()),
            Ev::PeerFailed(e) | Ev::WriterFailed(e) => Err(TransportError(e).into()),
            Ev::ProtocolError(e) => Err(anyhow::anyhow!("protocol error: {e}")),
            Ev::Crashed(e) => Err(anyhow::anyhow!("internal error: {e}")),
            Ev::PeerListing | Ev::Recv(_) => Ok(()),
        };
        if let Err(e) = step {
            break Err(e);
        }
        // Lists digested or room granted (or a file at the front given up).
        s.pump_lists();
        #[cfg(feature = "test-hooks")]
        if let Some(c) = counter {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    };
    s.transfer.end();
    if let Some(t) = s.rechecking.take() {
        t.abort();
    }
    if let Some(t) = s.link_task.take() {
        t.abort();
    }
    if res.is_ok() {
        // The receiver can finish before our last streams report back (it
        // has the data; we wait for the transport's acknowledgement): collect
        // those results so the byte count is complete.
        let _ = tokio::time::timeout(DRAIN_SENDS, async {
            while s.tasks.len() > 0 {
                match events.recv().await {
                    Some(Ev::Send(Done::Sent {
                        file_id,
                        gen,
                        task,
                        result,
                    })) => s.on_sent(file_id, gen, task, result),
                    Some(_) => {}
                    None => break,
                }
            }
        })
        .await;
    }
    s.persist.bytes(s.bytes);
    let listing = std::mem::replace(&mut s.listing, Listing::FromPlan);
    if let Err(e) = res {
        s.persist.flush().await;
        if let Listing::Running(l) = listing {
            l.abort();
        }
        return Err(e);
    }
    // Finished: a later run with the same key starts a new session.
    s.persist.finish().await;
    out.finish();
    // The receiver cannot finish before our ListingEnd, so the walk is over.
    let mut listed = crate::scan::ListStats::default();
    let mut warnings = Vec::new();
    let mut errors = match listing {
        Listing::Running(l) => match l.await {
            Ok(summary) => {
                listed = summary.listed;
                walk_errors(&summary)
            }
            Err(e) => vec![(RelPath::root(), format!("listing failed: {e}"))],
        },
        // No walk of ours: the receiver kept the totals of the listing it
        // planned from (none from a receiver older than the field).
        Listing::Undecided(_) | Listing::FromPlan => {
            listed = s.peer_listed.unwrap_or_default();
            Vec::new()
        }
    };
    errors.append(&mut s.errors);
    // The links this side's walk left out (on a resumed plan, as the
    // receiver stored them), then what the receiver warned about.
    if let Some(w) = crate::session::outcome::skipped_links(listed.foreign_links) {
        super::outcome::log_warning(ctx.meter.side(), &w);
        warnings.push(w);
    }
    warnings.append(&mut s.peer_warnings);
    Ok(Outcome {
        session_id: ctx.session_id,
        resumed: ctx.resumed,
        files_transferred: s.files_placed,
        bytes_transferred: s.bytes,
        files_skipped: 0,
        listed,
        created: s.created,
        transferred_size: s.placed_size,
        bytes_sent: ctx.stream_bytes.sent_total(),
        bytes_received: ctx.stream_bytes.received_total(),
        wire_sent: ctx.conn.stats().udp_tx.bytes,
        wire_received: ctx.conn.stats().udp_rx.bytes,
        files_hashed: ctx.files_hashed() - hashed_before,
        errors,
        deleted: s.deleted,
        deleted_omitted: s.deleted_omitted,
        would_delete: s.would_delete,
        would_delete_omitted: s.would_delete_omitted,
        max_delete_reached: s.max_delete_reached,
        vanished: s.vanished,
        // This side knows every vanished path.
        vanished_omitted: 0,
        warnings,
        usage: Default::default(),
        reconnects: 0,
        conn: None,
        key_exchange: None,
        #[cfg(feature = "test-hooks")]
        retained_files: s.files.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::meta::lstat_entry_with_ctime;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

    /// Sets its flag when dropped: the task holding it has ended.
    struct Ended(Arc<AtomicBool>);

    impl Drop for Ended {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }

    /// A task that has sent `bytes` and then waits forever, like a send
    /// waiting for the peer.
    fn stuck(
        tasks: &mut SendTasks,
        bytes: u64,
    ) -> (u64, Arc<AtomicBool>, Arc<tokio::sync::Notify>) {
        let (ended, started) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(tokio::sync::Notify::new()),
        );
        let (e, s) = (ended.clone(), started.clone());
        let id = tasks.start(move |_, sent: Arc<AtomicU64>| async move {
            let _ended = Ended(e);
            sent.fetch_add(bytes, SeqCst);
            s.notify_one();
            std::future::pending::<()>().await;
        });
        (id, ended, started)
    }

    /// A file's task ends with the file: aborting it stops it, gives its
    /// bytes, and a report it sent before is no longer counted.
    #[tokio::test]
    async fn an_aborted_send_task_ends_and_no_longer_counts() {
        let mut tasks = SendTasks::default();
        let (a, a_ended, a_started) = stuck(&mut tasks, 100);
        let (b, b_ended, b_started) = stuck(&mut tasks, 7);
        a_started.notified().await;
        b_started.notified().await;
        assert_eq!(tasks.len(), 2);

        assert_eq!(tasks.abort(a), 100, "the bytes it had sent");
        assert_eq!(tasks.len(), 1);
        for _ in 0..100 {
            if a_ended.load(SeqCst) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(a_ended.load(SeqCst), "the aborted task still runs");
        assert!(!b_ended.load(SeqCst));
        // A report from before the abort, read after it: not counted again.
        assert!(!tasks.finished(a));
        assert_eq!(tasks.abort(a), 0);

        assert!(tasks.finished(b));
        assert_eq!(tasks.len(), 0);
    }

    /// A sender role over a loopback connection, resumed from a plan (no
    /// listing), and what keeps it alive.
    async fn role() -> (SenderRole, crate::session::engine::TestCtx) {
        let (s, t, _) = role_with_events().await;
        (s, t)
    }

    /// [`role`], with the channel its tasks report back on.
    async fn role_with_events() -> (
        SenderRole,
        crate::session::engine::TestCtx,
        mpsc::UnboundedReceiver<Ev>,
    ) {
        let t = crate::session::engine::test_ctx().await;
        let ctx = t.ctx.clone();
        let (send, _) = ctx.conn.open_bi().await.unwrap();
        let (events, done) = mpsc::unbounded_channel();
        let (out, _) = crate::session::control::spawn_writer(
            send,
            events.clone(),
            Default::default(),
            &ctx.hooks,
            usize::MAX,
            crate::net::tap::StreamTap::off(),
            &crate::session::span_scope::SpanScope::current(),
        );
        let sender = Arc::new(Sender::new(
            ctx.conn.clone(),
            ctx.session_id,
            ctx.base.clone(),
            ctx.hasher.clone(),
            1,
            DEFAULT_SPLIT_THRESHOLD,
            None,
        ));
        let s = SenderRole {
            ctx: ctx.clone(),
            out,
            events,
            sender,
            listed: Arc::default(),
            listing: Listing::FromPlan,
            files: HashMap::new(),
            clones: None,
            basis_held: 0,
            basis_budget: 1 << 20,
            lists: ListCredit::new(1000),
            list_budget: 1000,
            seen: HashSet::new(),
            files_placed: 0,
            bytes: 0,
            placed_size: 0,
            created: 0,
            peer_listed: None,
            peer_warnings: Vec::new(),
            tasks: SendTasks::default(),
            errors: Vec::new(),
            persist: Persister::start(&ctx).await,
            transfer: TransferPhase::default(),
            deleted: Vec::new(),
            deleted_omitted: 0,
            would_delete: Vec::new(),
            would_delete_omitted: 0,
            max_delete_reached: false,
            final_stats: HashMap::new(),
            names: crate::fs::ids::IdNames::new(),
            replanned: Arc::default(),
            rechecking: None,
            link_tx: None,
            link_backlog: 0,
            link_backlog_limit: crate::session::limits::LINK_BACKLOG,
            link_task: None,
            session: {
                // Resumed from the receiver's plan, as `listing` says.
                let mut m = SendSession::new(true, false, false);
                m.step(Frame::Plan);
                m
            },
            vanished: Vec::new(),
        };
        (s, t, done)
    }

    /// Waits for the file's checks before placing and hands their result
    /// to the role.
    async fn settle(s: &mut SenderRole, done: &mut mpsc::UnboundedReceiver<Ev>) {
        loop {
            match done.recv().await {
                Some(Ev::Send(Done::Verdict {
                    file_id,
                    gen,
                    list,
                    verdict,
                })) => return s.on_verdict(file_id, gen, list, verdict),
                Some(_) => {}
                None => panic!("the events channel closed"),
            }
        }
    }

    /// The machine `m`, hashing, once its hash is done and its list sent.
    fn hashed_and_listed(mut m: SendFile) -> SendFile {
        let gen = m.gen();
        assert_eq!(
            m.step(FileEvent::Hashed {
                gen,
                end: HashEnd::Hashed
            }),
            FileStep::Queue
        );
        m.step(FileEvent::ListSent);
        m
    }

    /// Retries file `file_id` as a send that found it changed does.
    fn retry(s: &mut SenderRole, file_id: u64) {
        let f = s.files.get_mut(&file_id).unwrap();
        let gen = f.m.gen();
        let step = f.m.step(FileEvent::SendFailed {
            gen,
            end: SendEnd::Changed,
        });
        let FileStep::Retry(r) = step else {
            panic!("{step:?}");
        };
        s.retried(file_id, r, "changed".into());
    }

    fn placing(s: &SenderRole, file_id: u64) -> bool {
        s.files[&file_id].m.st() == FileSt::Placing
    }

    /// A file in flight at `path`, with `digest` as its chunk list sent.
    /// Puts `f` in flight as file `id`, planned as a `PlanItem` would.
    fn plan(s: &mut SenderRole, id: u64, f: SFile) {
        s.seen.insert(id);
        s.files.insert(id, f);
    }

    fn in_flight(path: &str, digest: Option<FileDigest>) -> SFile {
        SFile {
            path: RelPath::new(path.as_bytes()).unwrap(),
            // A file with a digest has had its list sent: number 1.
            m: if digest.is_some() {
                hashed_and_listed(SendFile::new(false))
            } else {
                SendFile::new(false)
            },
            append_from: None,
            digest: digest.map(Arc::new),
            hash_stat: None,
            cloned: None,
            bases: HashMap::new(),
            bases_held: 0,
            requested: HashSet::new(),
            streams: 0,
            task: None,
            digesting: None,
            verdicting: None,
            pending: None,
            started: None,
            #[cfg(feature = "test-hooks")]
            hooked: false,
            span: tracing::Span::none(),
        }
    }

    /// A file the receiver fails while its digest still runs: the digest
    /// task ends with the file, as its send task does.
    #[tokio::test]
    async fn a_file_failed_early_takes_its_digest_task_with_it() {
        let (mut s, _t) = role().await;
        let (ended, started) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(tokio::sync::Notify::new()),
        );
        let task = tokio::spawn({
            let (e, s) = (ended.clone(), started.clone());
            async move {
                let _ended = Ended(e);
                s.notify_one();
                std::future::pending::<()>().await;
            }
        });
        started.notified().await;
        let mut f = in_flight("a", None);
        f.digesting = Some(task.abort_handle());
        plan(&mut s, 1, f);
        s.on_ack(FileAck {
            file_id: 1,
            status: Status::WriteError as i32,
            ..FileAck::default()
        })
        .unwrap();
        assert!(s.files.is_empty());
        for _ in 0..100 {
            if ended.load(SeqCst) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(ended.load(SeqCst), "the digest task still runs");
    }

    /// A receiver whose writer was retired after it offered bases, before
    /// it requested them, sends an empty request: the sender drops the
    /// file's bases, and their bytes leave the budget.
    #[tokio::test]
    async fn an_empty_need_drops_the_bases_offered() {
        let (mut s, _t) = role().await;
        let chunks = (0..4u32)
            .map(|i| irsync_proto::chunk::ChunkRecord {
                offset: u64::from(i) * 65536,
                len: 65536,
                hash: [0; 32],
            })
            .collect();
        let digest = FileDigest {
            size: 4 * 65536,
            hash: [0; 32],
            chunks,
        };
        plan(&mut s, 1, in_flight("a", Some(digest)));
        let block: Vec<u8> = (0..65536u32).map(|i| (i * 7919 % 251) as u8).collect();
        for idx in 0..2 {
            s.on_basis(Basis::sign(0, &block).to_wire(1, idx)).unwrap();
        }
        assert!(s.basis_held > 0, "no basis was held");
        assert_eq!(s.files[&1].bases.len(), 2);
        s.on_need(NeedChunks {
            file_id: 1,
            ..NeedChunks::default()
        })
        .unwrap();
        assert_eq!(s.basis_held, 0);
        assert_eq!(s.files[&1].bases_held, 0);
        assert!(s.files[&1].bases.is_empty());
        assert_eq!(s.tasks.len(), 0, "an empty request sends nothing");
    }

    /// An ack without a status (an empty `FileAck`) is a protocol error,
    /// never a success.
    #[tokio::test]
    async fn an_ack_without_a_status_is_a_protocol_error() {
        let (mut s, _t) = role().await;
        plan(&mut s, 1, in_flight("a", Some(empty_digest())));
        let e = s
            .on_ack(FileAck {
                file_id: 1,
                ..FileAck::default()
            })
            .unwrap_err();
        assert!(e.to_string().starts_with("protocol error"), "{e:#}");
        assert!(s.files.contains_key(&1), "the file was taken as done");
    }

    /// A `NeedChunks` beyond what a receiver ever sends in one, by chunks or
    /// by held chunks, is a protocol error; one at the limits is served.
    #[tokio::test]
    async fn an_oversized_need_is_a_protocol_error() {
        let (mut s, _t) = role().await;
        plan(&mut s, 1, in_flight("a", Some(empty_digest())));
        let too_many = NeedChunks {
            file_id: 1,
            chunk_idx: (0..=NEED_PIECE as u32).collect(),
            ..NeedChunks::default()
        };
        let e = s.on_need(too_many).unwrap_err();
        assert!(e.to_string().starts_with("protocol error"), "{e:#}");
        let held = NeedChunks {
            file_id: 1,
            chunk_idx: (0..=MAX_HELD_CHUNKS as u32).collect(),
            held: (0..=MAX_HELD_CHUNKS as u32).map(|i| (i, 1)).collect(),
            list: 1,
        };
        let e = s.on_need(held).unwrap_err();
        assert!(e.to_string().starts_with("protocol error"), "{e:#}");
        let at_limits = NeedChunks {
            file_id: 1,
            chunk_idx: (0..NEED_PIECE as u32).collect(),
            held: (0..MAX_HELD_CHUNKS as u32).map(|i| (i, 1)).collect(),
            list: 1,
        };
        s.on_need(at_limits).unwrap();
    }

    /// A `NeedChunks` is about one chunk list. One about an older list
    /// than the latest sent, or about the latest while a retry's new list
    /// waits, is dropped with the bases before it: its indices name
    /// another list's chunks (#620). One about the latest is served; one
    /// about a list never sent is a protocol error.
    #[tokio::test]
    async fn a_need_about_an_older_list_is_dropped() {
        let (mut s, _t) = role().await;
        let chunks = (0..4u64)
            .map(|i| irsync_proto::chunk::ChunkRecord {
                offset: i * 65536,
                len: 65536,
                hash: [0; 32],
            })
            .collect();
        let digest = FileDigest {
            size: 4 * 65536,
            hash: [0; 32],
            chunks,
        };
        plan(&mut s, 1, in_flight("a", Some(digest.clone())));
        // Retried once: generation 1 is hashed, its list (2) waits for room.
        retry(&mut s, 1);
        let f = s.files.get_mut(&1).unwrap();
        if let Some(task) = f.digesting.take() {
            task.abort();
        }
        f.digest = Some(Arc::new(digest));
        f.m.step(FileEvent::Hashed {
            gen: 1,
            end: HashEnd::Hashed,
        });
        let need = |list| NeedChunks {
            file_id: 1,
            chunk_idx: vec![0, 1],
            list,
            ..NeedChunks::default()
        };
        let block: Vec<u8> = (0..65536u32).map(|i| (i * 7919 % 251) as u8).collect();
        s.on_basis(Basis::sign(0, &block).to_wire(1, 0)).unwrap();
        s.on_need(need(1)).unwrap();
        assert_eq!(s.tasks.len(), 0, "a request about list 1 was served");
        assert!(s.files[&1].bases.is_empty(), "its basis was kept");
        assert_eq!(s.basis_held, 0);
        let e = s.on_need(need(2)).unwrap_err();
        assert!(e.to_string().starts_with("protocol error"), "{e:#}");
        // List 2 goes out: list 1 is older, and list 3 never sent.
        s.files.get_mut(&1).unwrap().m.step(FileEvent::ListSent);
        s.on_need(need(1)).unwrap();
        assert_eq!(s.tasks.len(), 0, "a request about list 1 was served");
        let e = s.on_need(need(3)).unwrap_err();
        assert!(e.to_string().starts_with("protocol error"), "{e:#}");
        s.on_need(need(2)).unwrap();
        assert_eq!(
            s.tasks.len(),
            1,
            "a request about the latest list was not served"
        );
    }

    /// A `MayPlace` is about one chunk list. One about a list older than
    /// the file's latest digest (a retry under way) never lets the
    /// receiver place the file, even with the source unchanged since that
    /// newer digest; one about the latest list does.
    #[tokio::test]
    async fn a_stale_may_place_never_sets_placing() {
        let (mut s, _t, mut done) = role_with_events().await;
        let rel = RelPath::new(b"a").unwrap();
        let key = s.ctx.key(&rel);
        std::fs::write(s.ctx.full_key(&key), b"content").unwrap();
        let (entry, ctime) = lstat_entry_with_ctime(&s.ctx.base, &key).unwrap();
        s.seen.insert(1);
        plan(&mut s, 1, in_flight("a", Some(empty_digest())));
        // Retried once: generation 1 is digested (its stat is the source's
        // now), and its list waits for room; list 1 (generation 0) went out.
        retry(&mut s, 1);
        let f = s.files.get_mut(&1).unwrap();
        if let Some(task) = f.digesting.take() {
            task.abort();
        }
        f.digest = Some(Arc::new(empty_digest()));
        f.hash_stat = Some(freshness_of_entry(&entry, ctime));
        f.m.step(FileEvent::Hashed {
            gen: 1,
            end: HashEnd::Hashed,
        });
        s.on_may_place(MayPlace { file_id: 1, gen: 1 }).unwrap();
        assert!(!placing(&s, 1), "placed on a verdict for an old list");
        assert_eq!(s.files[&1].m.gen(), 1, "a stale MayPlace started a retry");
        // Generation 1's list goes out as list 2: list 1 is stale still.
        s.files.get_mut(&1).unwrap().m.step(FileEvent::ListSent);
        s.on_may_place(MayPlace { file_id: 1, gen: 1 }).unwrap();
        assert!(!placing(&s, 1), "placed on a verdict for an old list");
        // List 2 is the latest: unchanged source, placed (once the stat,
        // off the main loop, is done).
        s.on_may_place(MayPlace { file_id: 1, gen: 2 }).unwrap();
        assert!(!placing(&s, 1), "placed before the source was checked");
        settle(&mut s, &mut done).await;
        assert!(placing(&s, 1));
        // A list never sent is a protocol error.
        assert!(s.on_may_place(MayPlace { file_id: 1, gen: 3 }).is_err());
    }

    /// A `MayPlace` repeated after its verdict was given is a protocol
    /// error: it neither checks the source again (a re-hash under
    /// `--paranoid`) nor retries a file the receiver is placing.
    #[tokio::test]
    async fn a_repeated_may_place_after_its_verdict_is_refused() {
        let (mut s, _t, mut done) = role_with_events().await;
        let f = listed(&s, "a");
        s.seen.insert(1);
        plan(&mut s, 1, f);
        s.on_may_place(MayPlace { file_id: 1, gen: 1 }).unwrap();
        settle(&mut s, &mut done).await;
        assert!(placing(&s, 1));
        assert!(s.on_may_place(MayPlace { file_id: 1, gen: 1 }).is_err());
        assert!(s.files[&1].verdicting.is_none(), "a repeat started checks");
        assert_eq!(s.files[&1].m.gen(), 0, "a repeat started a retry");
        assert!(placing(&s, 1));
    }

    /// A file the receiver left in place is acknowledged `DONE` but is not a
    /// transfer: it stays out of the count a failed session adds to the
    /// metrics, as `SessionDone` leaves it out of its own (#1202), and out
    /// of the transferred size and the file histograms (#1213).
    #[tokio::test]
    async fn a_file_left_in_place_is_not_counted_as_transferred() {
        use metrics_util::debugging::{DebugValue, DebuggingRecorder};
        let recorder = DebuggingRecorder::new();
        let snapshotter = recorder.snapshotter();
        let (mut s, _t, mut done) = role_with_events().await;
        for (id, name, in_place) in [(1, "a", false), (2, "b", true)] {
            let mut f = listed(&s, name);
            f.started = Some(std::time::Instant::now());
            f.digest = Some(Arc::new(FileDigest {
                size: 7,
                ..empty_digest()
            }));
            plan(&mut s, id, f);
            s.on_may_place(MayPlace {
                file_id: id,
                gen: 1,
            })
            .unwrap();
            settle(&mut s, &mut done).await;
            assert!(placing(&s, id));
            let ack = FileAck {
                file_id: id,
                status: Status::Done as i32,
                in_place,
                ..FileAck::default()
            };
            metrics::with_local_recorder(&recorder, || s.on_ack(ack)).unwrap();
        }
        assert_eq!(s.files_placed, 2, "both are acknowledged");
        let counted = &s.ctx.tally.files_placed;
        assert_eq!(counted.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(s.placed_size, 7, "the size of the transferred file alone");
        let mut samples: Vec<(String, usize)> = snapshotter
            .snapshot()
            .into_vec()
            .into_iter()
            .filter_map(|(k, _, _, v)| match v {
                DebugValue::Histogram(h) => Some((k.key().name().to_owned(), h.len())),
                _ => None,
            })
            .collect();
        samples.sort();
        assert_eq!(
            samples,
            [
                ("irsync_file_size_bytes".to_owned(), 1),
                ("irsync_file_transfer_duration_seconds".to_owned(), 1),
            ]
        );
    }

    /// The digest of an empty file.
    fn empty_digest() -> FileDigest {
        FileDigest {
            size: 0,
            hash: [0; 32],
            chunks: Vec::new(),
        }
    }

    /// A file in flight at `path` (a regular file under the role's base),
    /// hashed under its current stat, with list 1 of generation 0 sent.
    fn listed(s: &SenderRole, path: &str) -> SFile {
        let rel = RelPath::new(path.as_bytes()).unwrap();
        let key = s.ctx.key(&rel);
        std::fs::write(s.ctx.full_key(&key), b"content").unwrap();
        let (entry, ctime) = lstat_entry_with_ctime(&s.ctx.base, &key).unwrap();
        let mut f = in_flight(path, Some(empty_digest()));
        f.hash_stat = Some(freshness_of_entry(&entry, ctime));
        f
    }

    /// The checks of an older list report back after a retry answered
    /// their `MayPlace` and a new list went out: the result changes
    /// nothing, neither placing the file nor starting another retry.
    #[tokio::test]
    async fn a_verdict_overtaken_by_a_retry_is_dropped() {
        let (mut s, _t, mut done) = role_with_events().await;
        let f = listed(&s, "a");
        s.seen.insert(1);
        plan(&mut s, 1, f);
        s.on_may_place(MayPlace { file_id: 1, gen: 1 }).unwrap();
        assert!(s.files[&1].verdicting.is_some());
        // A retry meanwhile (e.g. a send task saw the file change).
        retry(&mut s, 1);
        assert!(s.files[&1].verdicting.is_none(), "the checks still run");
        assert_eq!(s.files[&1].m.gen(), 1);
        // Generation 1 is digested (its own digest task is not under test)
        // and its list goes out; the old checks' result arrives late.
        let stat = listed(&s, "a").hash_stat;
        let f = s.files.get_mut(&1).unwrap();
        if let Some(task) = f.digesting.take() {
            task.abort();
        }
        f.digest = Some(Arc::new(empty_digest()));
        f.hash_stat = stat;
        f.m = hashed_and_listed(f.m.clone());
        s.on_verdict(1, 0, 1, Verdict::Place);
        assert!(!placing(&s, 1), "placed on an old list's verdict");
        s.on_verdict(1, 0, 1, Verdict::Changed("changed".into()));
        assert_eq!(s.files[&1].m.gen(), 1, "a late verdict retried again");
        // The new list's own checks still place it.
        s.on_may_place(MayPlace { file_id: 1, gen: 2 }).unwrap();
        settle(&mut s, &mut done).await;
        assert!(placing(&s, 1));
    }

    /// A file given up while its checks before placing run takes them with
    /// it; a second `MayPlace` for a list being checked is refused.
    #[tokio::test]
    async fn a_file_given_up_takes_its_verdict_task_with_it() {
        let (mut s, _t, _done) = role_with_events().await;
        let f = listed(&s, "a");
        s.seen.insert(1);
        plan(&mut s, 1, f);
        s.on_may_place(MayPlace { file_id: 1, gen: 1 }).unwrap();
        assert!(s.on_may_place(MayPlace { file_id: 1, gen: 1 }).is_err());
        let (ended, started) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(tokio::sync::Notify::new()),
        );
        let task = tokio::spawn({
            let (e, s) = (ended.clone(), started.clone());
            async move {
                let _ended = Ended(e);
                s.notify_one();
                std::future::pending::<()>().await;
            }
        });
        started.notified().await;
        if let Some((old, _)) = s
            .files
            .get_mut(&1)
            .unwrap()
            .verdicting
            .replace((task.abort_handle(), 1))
        {
            old.abort();
        }
        s.source_error(1, "gone".into());
        assert!(s.files.is_empty());
        for _ in 0..100 {
            if ended.load(SeqCst) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(ended.load(SeqCst), "the verdict task still runs");
        // A result that got out before the abort changes nothing.
        s.on_verdict(1, 0, 1, Verdict::Place);
        assert!(s.files.is_empty());
    }

    /// Files that come and go, each leaving a task that would never end on
    /// its own: none of them stays behind.
    #[tokio::test]
    async fn tasks_of_removed_files_do_not_accumulate() {
        let mut tasks = SendTasks::default();
        let mut ended = Vec::new();
        for _ in 0..1000 {
            let (id, e, started) = stuck(&mut tasks, 1);
            started.notified().await;
            // The file is acknowledged early, before its send is done.
            tasks.abort(id);
            ended.push(e);
            assert!(tasks.len() <= 1);
        }
        tokio::task::yield_now().await;
        for _ in 0..100 {
            if ended.iter().all(|e| e.load(SeqCst)) {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            ended.iter().all(|e| e.load(SeqCst)),
            "aborted tasks still run"
        );
        assert_eq!(tasks.len(), 0);
    }

    fn plan_item(file_id: u64, path: &[u8]) -> PlanItem {
        PlanItem {
            file_id,
            path: path.to_vec(),
            ..PlanItem::default()
        }
    }

    /// A path this side could never have listed is a protocol error: it
    /// must not be stored in the plan and the errors for the session's life.
    #[tokio::test]
    async fn plan_item_with_an_invalid_path_is_refused() {
        let (mut s, _t) = role().await;
        for (id, bad) in [&b"/abs"[..], b"a/../b", b"a//b", b"a\0b"]
            .iter()
            .enumerate()
        {
            let err = s.on_plan(plan_item(id as u64, bad)).unwrap_err();
            assert!(format!("{err:#}").contains("invalid path"), "{err:#}");
        }
        assert!(s.files.is_empty());
        assert!(s.errors.is_empty());
    }

    #[tokio::test]
    async fn plan_item_with_an_oversized_path_is_refused() {
        let (mut s, _t) = role().await;
        let long = vec![b'p'; MAX_PLAN_PATH + 1];
        let err = s.on_plan(plan_item(1, &long)).unwrap_err();
        assert!(format!("{err:#}").contains("bytes"), "{err:#}");
        assert!(s.files.is_empty());
        assert!(s.errors.is_empty());
    }

    #[tokio::test]
    async fn check_link_with_an_oversized_path_is_refused() {
        let (mut s, _t) = role().await;
        let c = CheckLink {
            path: vec![b'p'; MAX_PLAN_PATH + 1],
            want: Some(Default::default()),
        };
        let err = s.on_check_link(c).unwrap_err();
        assert!(format!("{err:#}").contains("bytes"), "{err:#}");
    }

    /// A file is listed, then a directory on the way to it is swapped for
    /// a link out of the tree, to a file of the same name. The tail of
    /// the file out there is not read for `--append`.
    #[test]
    fn an_append_tail_is_not_read_through_a_swapped_directory() {
        let (root, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(root.path().join("d")).unwrap();
        std::fs::write(root.path().join("d/log"), b"inside, growing").unwrap();
        std::fs::write(outside.path().join("log"), b"secret, growing").unwrap();
        let path = RelPath::new(b"d/log").unwrap();
        assert!(tail_digest(root.path(), &path, &path, 4, true).is_ok());

        std::fs::remove_dir_all(root.path().join("d")).unwrap();
        crate::platform::testutil::symlink(outside.path(), &root.path().join("d")).unwrap();
        let Err(err) = tail_digest(root.path(), &path, &path, 4, true) else {
            panic!("the tail was read through the link");
        };
        assert!(err.to_string().contains("symlink"), "{err}");
    }

    /// What `walk_admits` answers for each kind of path the receiver can
    /// name: only a regular file the walk would list, below directories
    /// that are neither links, nor excluded, nor clone folders.
    #[test]
    fn the_walk_admits_only_a_regular_file_it_would_list() {
        use crate::filter::Rule;
        use crate::platform::testutil::symlink;
        let (root, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let r = root.path();
        std::fs::write(r.join("f"), b"f").unwrap();
        std::fs::create_dir_all(r.join("d/sub")).unwrap();
        std::fs::write(r.join("d/f"), b"f").unwrap();
        std::fs::write(r.join("d/sub/f"), b"f").unwrap();
        std::fs::create_dir(r.join("ex")).unwrap();
        std::fs::write(r.join("ex/f"), b"f").unwrap();
        std::fs::write(r.join("d/f.skip"), b"f").unwrap();
        std::fs::create_dir(r.join(".irsync-clones-1000")).unwrap();
        std::fs::write(r.join(".irsync-clones-1000/f"), b"f").unwrap();
        std::fs::write(r.join(".irsync.f.part"), b"f").unwrap();
        std::fs::create_dir(r.join("up")).unwrap();
        std::fs::write(r.join("up/.IRSYNC.g.PART"), b"g").unwrap();
        std::fs::write(outside.path().join("f"), b"outside").unwrap();
        symlink(outside.path(), &r.join("out")).unwrap();
        symlink(&r.join("d"), &r.join("dlink")).unwrap();
        symlink(&r.join("f"), &r.join("flink")).unwrap();
        let filters = FilterSet::new(vec![
            Rule::from_parts(false, b"ex/"),
            Rule::from_parts(false, b"*.skip"),
        ]);
        let admits =
            |p: &str| walk_admits(r, &RelPath::new(p.as_bytes()).unwrap(), &filters, false);
        for yes in ["f", "d/f", "d/sub/f"] {
            assert!(admits(yes), "{yes}");
        }
        for (no, why) in [
            ("", "the root"),
            ("missing", "a missing file"),
            ("d/missing", "a missing file in a directory"),
            ("missing/f", "a missing directory on the way"),
            ("out/f", "a symlink on the way, out of the tree"),
            ("dlink/f", "a symlink on the way, inside the tree"),
            ("flink", "a symlink as the final name"),
            ("f/x", "a file in the middle"),
            ("d", "a directory as the final name"),
            ("d/sub", "a directory below one"),
            ("ex/f", "below an excluded directory"),
            ("d/f.skip", "an excluded file"),
            (".irsync-clones-1000/f", "inside a clone folder"),
            (".irsync.f.part", "irsync's own temporary file"),
            // Where case is ignored this names the file above (#1233).
            (
                ".IRSYNC.f.PART",
                "a temporary file, asked for in another case",
            ),
            ("up/.IRSYNC.g.PART", "a temporary name in another case"),
            (".Irsync.d.Tmp/f", "below a temporary name in another case"),
        ] {
            assert!(!admits(no), "{no}: {why}");
        }
        // A root that is not there admits nothing.
        let gone = r.join("gone");
        assert!(!walk_admits(
            &gone,
            &RelPath::new(b"f").unwrap(),
            &FilterSet::default(),
            false
        ));
    }

    /// At the top of a volume the walk lists nothing of the names the
    /// system keeps there, so a path the receiver names in or below one is
    /// not admitted, in any case of its letters; below the top, and where
    /// the root is a folder, the names are ordinary.
    #[cfg(windows)]
    #[test]
    fn the_walk_admits_nothing_the_system_keeps_at_a_volume_top() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        for d in [
            "$RECYCLE.BIN",
            "$RECYCLE.BIN/sub",
            "System Volume Information",
            "d/$RECYCLE.BIN",
        ] {
            std::fs::create_dir_all(r.join(d)).unwrap();
            std::fs::write(r.join(d).join("f"), b"f").unwrap();
        }
        let filters = FilterSet::default();
        let admits =
            |p: &str, top| walk_admits(r, &RelPath::new(p.as_bytes()).unwrap(), &filters, top);
        for kept in [
            "$RECYCLE.BIN/f",
            "$Recycle.Bin/f",
            "$RECYCLE.BIN/sub/f",
            "System Volume Information/f",
            "system volume information/f",
        ] {
            assert!(!admits(kept, true), "{kept}");
            assert!(admits(kept, false), "{kept} in a folder");
        }
        assert!(admits("d/$RECYCLE.BIN/f", true));
    }

    /// On Windows a single component a receiver names can hold `\` and
    /// `:`; the walk never reads it as a path: a file outside the root,
    /// a climb with `..` and a network path are all not admitted, with
    /// the same answer as a missing file inside, and the network path is
    /// never opened.
    #[cfg(windows)]
    #[test]
    fn the_walk_never_reads_a_component_as_a_path_on_windows() {
        let (root, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(root.path().join("d")).unwrap();
        std::fs::write(outside.path().join("x"), b"outside").unwrap();
        let out_file = outside.path().join("x");
        let up = format!(
            r"..\..\{}\x",
            outside.path().file_name().unwrap().to_string_lossy()
        );
        let filters = FilterSet::default();
        let admits =
            |p: &[u8]| walk_admits(root.path(), &RelPath::new(p).unwrap(), &filters, false);
        assert!(!admits(b"missing"));
        for p in [
            out_file.to_string_lossy().into_owned(),
            format!("d/{}", out_file.display()),
            up.clone(),
            format!("d/{up}"),
        ] {
            assert!(!admits(p.as_bytes()), "{p}");
        }
        let start = std::time::Instant::now();
        assert!(!admits(br"\\127.0.0.1\nosuchshare\x"));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "a network path was opened: {:?}",
            start.elapsed()
        );
    }

    /// The same through a network path that exists: a temporary file seen
    /// through this machine's administrative share. The walk does not
    /// admit it (as a missing file inside), and a `PlanItem` naming it is
    /// refused by the name rule, as any other path outside.
    #[cfg(windows)]
    #[tokio::test]
    async fn an_existing_network_path_is_neither_admitted_nor_planned() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("x"), b"outside").unwrap();
        let local = outside.path().join("x").to_string_lossy().into_owned();
        let (drive, rest) = local.split_at(2);
        let share = format!(
            r"\\127.0.0.1\{}${rest}",
            drive.trim_end_matches(':').to_ascii_uppercase()
        );
        if std::fs::metadata(&share).is_err() {
            eprintln!("skipping: the administrative share is not reachable for this user");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let filters = FilterSet::default();
        let admits =
            |p: &[u8]| walk_admits(root.path(), &RelPath::new(p).unwrap(), &filters, false);
        assert_eq!(admits(share.as_bytes()), admits(b"missing"));
        assert!(!admits(share.as_bytes()));
        let (mut s, _t) = role().await;
        let err = s.on_plan(plan_item(1, share.as_bytes())).unwrap_err();
        assert_eq!(
            format!("{err:#}"),
            format!(
                "protocol error: PlanItem for file id 1 has an invalid path: {}",
                crate::fs::names::NOT_ALLOWED
            )
        );
        assert!(s.files.is_empty());
    }

    /// On Windows a `PlanItem` path the name rule refuses (`..\x`, a
    /// drive, a network path) is a protocol error, before any file is
    /// looked at.
    #[cfg(windows)]
    #[tokio::test]
    async fn plan_item_with_a_path_windows_reads_as_more_than_one_name_is_refused() {
        let (mut s, _t) = role().await;
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("x"), b"outside").unwrap();
        let cases = [
            br"..\..\x".to_vec(),
            outside
                .path()
                .join("x")
                .to_string_lossy()
                .as_bytes()
                .to_vec(),
            br"\\127.0.0.1\nosuchshare\x".to_vec(),
        ];
        for (id, bad) in cases.iter().enumerate() {
            let start = std::time::Instant::now();
            let err = s.on_plan(plan_item(id as u64, bad)).unwrap_err();
            assert_eq!(
                format!("{err:#}"),
                format!(
                    "protocol error: PlanItem for file id {id} has an invalid path: {}",
                    crate::fs::names::NOT_ALLOWED
                )
            );
            assert!(start.elapsed() < std::time::Duration::from_secs(1));
        }
        assert!(s.files.is_empty());
        assert!(s.errors.is_empty());
    }

    /// The way the sender makes a clone: `clone_file_beneath` with the real
    /// opener. A symlinked directory on the way is refused, and nothing is
    /// made outside the tree.
    #[cfg(unix)]
    #[test]
    fn a_clone_is_refused_through_a_symlinked_directory() {
        use crate::platform::clone::Clones;
        let (base, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(outside.path().join("f"), b"x").unwrap();
        crate::platform::testutil::symlink(outside.path(), &base.path().join("d")).unwrap();
        let rel = RelPath::new(b"d/f").unwrap();
        let clones = Clones::new("me").within(base.path().to_path_buf());
        let got = clones.clone_file_beneath(base.path(), &rel, || {
            crate::fs::safe::open_regular_beneath_stat(base.path(), &rel)
        });
        assert!(got.is_err(), "a clone was made through a symlink");
        clones.close();
        let left: Vec<_> = std::fs::read_dir(outside.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("f")]);
        assert_eq!(std::fs::read(outside.path().join("f")).unwrap(), b"x");
    }
}
