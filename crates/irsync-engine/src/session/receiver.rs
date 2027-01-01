//! The receiver role: walks its own tree and feeds both listings to the
//! planner ([`planner`]), which merge-joins them, decides per path
//! (rsync-generator style) and applies directories, symlinks, specials and
//! metadata. The regular files it requests with `PlanItem` are opened as verified `.part` writers when their
//! chunk list arrives, filled from local copies and data streams, and
//! verified; then the sender is asked whether the source is unchanged
//! (`MayPlace`), and only on its `PlaceVerdict` saying so is the file
//! renamed into place and acknowledged.
//!
//! Deletions (`--delete*`) run here too: before the transfers (asked for by
//! the planner once both listings have ended) or after them, before the
//! directory metadata pass. A dry run plans and reports but changes nothing.
//!
//! The parts: [`planner`] (the merge-join and the per-path decisions),
//! [`file_io`] (opening, filling and finalizing `.part` writers, and routing
//! data streams into them), `delete` (the deletion passes), `links` (hard
//! links, placed last) and `resume` (restarting from a stored plan). The
//! `.part` writer itself is [`crate::part_file`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use irsync_proto::chunk::FileDigest;
use irsync_proto::index::v1::PlanEntry;
use irsync_proto::v1::{
    file_ack::Status, file_entry::Kind, listing_frame::Frame, plan_item::Action,
    receiver_frame::Msg, sender_frame::Msg as In, ChunkListMore, ChunkListStart, FileAck,
    FileEntry, Itemized, ListRoom, ListingEnd, MayPlace, NeedChunks, PathError, PlaceVerdict,
    PlanItem, Recheck, RecheckChanged, RecheckDone, SessionDone, SourceStat, WithdrawChunkList,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::task::TaskTracker;
use tracing::Instrument;

use super::control::{
    capped_errors, spawn_listing, walk_errors, Listed, ListingSpec, Persister, ReceiverEv as Ev,
    ReceiverOut as Out,
};
use super::engine::{blocking, Ctx, PeerError, TransferPhase, TransportError};

/// What the receiver's main loop takes its own completions from.
type Events = super::engine::Events<In>;
/// What the receiver's main loop takes the sender's frames from.
type PeerEvents = super::engine::PeerEvents<In>;
use super::counts::Counts;
use super::limits::{
    basis_budget, list_budget, need_piece, need_pieces, ByteBudget, LISTING_QUEUE,
};
use super::listing_stream::ListingOut;
use super::parts::{self, Assembled, Assembly, ListBudget};
use super::Outcome;
use crate::delete::DeletePass;
use crate::filter::FilterSet;
use crate::fs::paths::RelPath;
use crate::options::DeleteMode;
use crate::part_file::{FileWriter, FinalizeError, Verified};
use crate::platform::LinkKind;
use crate::side::Side;
use crate::telemetry::meter::Counter;
use crate::telemetry::PhaseKind;
pub(super) use delete::capped_paths;
use file_io::{
    accept_streams, commit, copy_local_chunks, offer_bases, open_writer, sender_idx,
    settle_identical, verify, Fill, Opened, Route, Routes,
};
use machine::file::{Event as FileEvent, Open, OpenEnd, RecvFile, St, Step as FileStep, VerifyEnd};
use machine::session::{
    begin, Begin, Event as SessionEvent, RecvSession, St as SessionSt, Step as SessionStep,
};
use machine::Event as EndEvent;
use planner::{apply_metadata_beneath, link_kind, place_via_temp};
use planner::{
    inflight_cap, parent_of, plan, replan, Deferred, Itemize, Linked, Planned, PlannerReport, Prior,
};

mod delete;
pub(super) mod file_io;
mod links;
mod machine;
pub(super) mod planner;
mod resume;

/// How long to wait for the sender to close its end after `SessionDone`.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// A file is given up after this many whole-file hash mismatches.
const MAX_MISMATCHES: u32 = 2;
/// Re-requests per file and connection for chunks its data streams did not deliver.
pub(super) const MAX_REREQUESTS: u32 = 3;
/// Chunk lists a sender starts per file and connection: the first list,
/// and per retry a `WithdrawChunkList` and the new list (see
/// `SenderRole::retry`).
const MAX_LIST_STARTS: u32 = 1 + 2 * super::sender::MAX_RETRIES;
/// How long a failed session waits for its own file tasks to stop.
const TASK_DRAIN: Duration = Duration::from_secs(10);

/// Completions of the receiver's tasks, delivered to its main loop.
pub(super) enum Done {
    Planned(Box<Planned>),
    /// A hard link to place once every regular file is placed.
    Linked(Box<Linked>),
    /// The planner made an item the destination did not have.
    Created,
    PlannerFinished(Box<PlannerReport>),
    /// `--delete-before`: every candidate is known; delete once both
    /// listings have ended and reply with what was deleted.
    DeleteBefore(Box<DeletePass>, oneshot::Sender<Vec<RelPath>>),
    /// `--delete-during`: the candidates the merge has left behind; delete
    /// now (`incomplete`: a listing has a gap so far) and reply with what
    /// was deleted.
    DeleteDuring {
        pass: Box<DeletePass>,
        incomplete: bool,
        reply: oneshot::Sender<Vec<RelPath>>,
    },
    Opened {
        file_id: u64,
        gen: u32,
        result: io::Result<Opened>,
    },
    /// Every chunk of the file is verified on disk.
    Ready {
        file_id: u64,
        gen: u32,
        writer: Box<FileWriter>,
        /// Every data stream ended with the mark that the source is
        /// unchanged (`Marks::all`).
        marked: bool,
    },
    /// The file's `.part` is verified (or failed to be).
    Verified {
        file_id: u64,
        gen: u32,
        /// Bytes the file's writer took from the sender.
        received: u64,
        result: Result<Box<Verified>, FinalizeError>,
    },
    /// The file is placed (or settled in place), or failed to be.
    Finalized {
        file_id: u64,
        gen: u32,
        /// Bytes the file's writer took from the sender (none when settled
        /// in place).
        received: u64,
        result: Result<(), FinalizeError>,
    },
    /// Writing a received chunk failed for a reason other than verification.
    StreamFailed {
        file_id: u64,
        gen: u32,
        msg: String,
    },
    /// Every data stream for the requested chunks has ended, and some
    /// chunks are still missing.
    Drained {
        file_id: u64,
        gen: u32,
    },
}

/// What a file in [`St::Confirming`] holds until the sender's verdict.
enum Held {
    /// The verified `.part`, with the bytes its writer took from the sender.
    Writer(Box<Verified>, u64),
    /// The destination already holds the content: settled in place on
    /// the verdict.
    Identical(std::fs::File),
}

struct RFile {
    path: RelPath,
    entry: FileEntry,
    action: Action,
    /// `APPEND`: the trusted prefix, where the sender's list starts; 0
    /// otherwise.
    append_from: u64,
    /// `DELTA`: the planner's early hash of the old file, handed to the
    /// first `open_writer` so it waits instead of reading the file again,
    /// and the itemize line, emitted once the chunk list is resolved.
    deferred: Deferred,
    /// The destination already held the content: settled in place, not placed.
    identical: bool,
    /// Where the file stands, and what decides its next move.
    m: RecvFile<Arc<FileDigest>>,
    /// Bytes the sender delivered to this file's earlier writers in this
    /// session (retired, or failing the whole-file hash): not matched,
    /// though the writer that places the file did not receive them.
    received_before: u64,
    /// When the file was requested; for the transfer histogram.
    started: Option<std::time::Instant>,
    /// A chunk list arriving in parts, until its last part.
    assembly: Option<Assembly>,
    /// The sender's stat behind the latest complete chunk list, as sent
    /// (ids not mapped): `-H`'s link check compares names with it.
    hashed: Option<SourceStat>,
    /// In [`St::Confirming`]: what to place on the sender's verdict.
    held: Option<Held>,
    /// From `Done::Ready` to the end of verifying: every data stream ended
    /// with the sender's mark that the source is unchanged.
    marked: bool,
    /// The current chunk list as native records (set once opened).
    digest: Option<Arc<FileDigest>>,
    /// The planner's in-flight slot (none for a resumed plan), released
    /// when the file leaves `files`.
    _slot: Option<tokio::sync::OwnedSemaphorePermit>,
    /// The `file` span (debug level); `recv` and `place` hang off it.
    span: tracing::Span,
    /// The `recv` span, open while chunks are being received.
    recv: Option<tracing::Span>,
}

/// Itemizes a file from the receiver: to the sending client when this is
/// a daemon asked for `-i`, and on the local bus.
fn emit_itemized(ctx: &Ctx, out: &Out, path: &RelPath, code: String) {
    if ctx.opts.itemize && ctx.meter.side() == Side::Daemon {
        out.send(Msg::Itemized(Itemized {
            path: path.as_bytes().to_vec(),
            code: code.clone(),
            link_target: Vec::new(),
        }));
    }
    ctx.bus.emit(super::Event::Itemized(path.clone(), code));
}

struct Receiver {
    ctx: Arc<Ctx>,
    out: Out,
    events: mpsc::UnboundedSender<Ev>,
    routes: Routes,
    files: HashMap<u64, RFile>,
    /// Files in flight (entries in `files`). A file leaves `files` when it is
    /// placed or has failed, so no chunk list outlives its file.
    active: usize,
    report: Option<PlannerReport>,
    peer_listing_incomplete: bool,
    /// The paths the sender's walk could not list, and why
    /// (`Ev::PeerListingEnd`, or the stored plan): named in this side's
    /// errors at the end.
    peer_gaps: Vec<(RelPath, String)>,
    /// Links of a kind irsync does not copy the sender's walk left out
    /// (`ListingEnd.foreign_links`), kept with the listing's totals.
    peer_foreign_links: u64,
    /// This side's walk (absent when a resumed session reuses its plan).
    listing: Option<JoinHandle<crate::scan::ScanSummary>>,
    /// Problems of this side's walk, known once it ended.
    walk_errors: Vec<(RelPath, String)>,
    /// This side's walk was incomplete (known once it ended).
    local_listing_incomplete: bool,
    /// A `--delete-before` pass waiting for the sender's `ListingEnd`.
    pending_before: Option<(DeletePass, oneshot::Sender<Vec<RelPath>>)>,
    /// A deletion pass was refused (reported once, however many passes follow).
    delete_refused: bool,
    deleted: Vec<RelPath>,
    would_delete: Vec<RelPath>,
    max_delete_reached: bool,
    files_placed: u64,
    /// Summed size of the files placed.
    placed_size: u64,
    errors: Vec<(RelPath, String)>,
    persist: Persister,
    transfer: TransferPhase,
    /// Open and finalize tasks, waited for when the session fails.
    tasks: TaskTracker,
    /// Hard links waiting for the final pass.
    links: Vec<Linked>,
    /// Files that failed this session (never linked to).
    failed: HashSet<RelPath>,
    /// A resumed plan's files not yet requested (see `pump`), and files
    /// the sender's final re-check re-planned (with their itemize line).
    queued: VecDeque<(u64, RelPath, FileEntry, Action, u64, Deferred)>,
    /// At most this many files in flight.
    inflight_cap: usize,
    /// Bytes of chunk bases sent and not yet requested, across files (see
    /// `offer_bases`). Only the basis tasks wait on it, never the main loop.
    basis_budget: Arc<ByteBudget>,
    /// Chunk records of the files' lists held, against the room granted to
    /// the sender (see `parts::ListBudget`). Fresh for every connection, as
    /// the sender's room is.
    lists: ListBudget,
    /// Every file id requested on this connection, with the chunk lists the
    /// sender has started or withdrawn for it: a chunk list part for any
    /// other id is a protocol error, one for a file that has left `files`
    /// is late and ignored, and more than [`MAX_LIST_STARTS`] lists for a
    /// file are a protocol error (each would make us grant room again).
    planned: HashMap<u64, u32>,
    /// Records of list room freed and not yet granted back: sent as one
    /// `ListRoom` after each main-loop event (see `grant_room`).
    freed: u64,
    /// Where the session stands, the end-of-session checks included.
    session: RecvSession,
    /// The highest file id the session has used: re-planned files take
    /// new ones above it.
    max_id: u64,
    /// Source regular files planned under a verified parent (see
    /// `PlannerReport::regular`), known once the plan is: the paths a
    /// `RecheckChanged` may name.
    regular: HashSet<RelPath>,
    /// Paths the sender re-planned (each at most once).
    replanned: HashSet<RelPath>,
    /// Listed source files the sender's final re-check found gone.
    vanished: Vec<RelPath>,
    /// ... and how many more it found than it listed (see `RecheckDone`).
    vanished_omitted: u64,
    /// `-H`: the destination's names kept linked to each target at
    /// planning (see `PlannerReport::kept_links`), to link again to a
    /// target the final re-check sends again. `None` when the plan was not
    /// made on this connection (resumed from the stored plan): unknown.
    kept_links: Option<HashMap<RelPath, Vec<(RelPath, FileEntry)>>>,
    /// `-H`: where the link check stands.
    /// `-H`: the files placed in this session (on any connection) that had
    /// more than one name when listed, with the stat each was hashed under.
    placed_from: HashMap<RelPath, SourceStat>,
    /// `-H`: names the sender found are no longer their target's file
    /// (`LinkChanged`): not linked.
    unlinked: HashSet<RelPath>,
    /// The task sending the `CheckLink`s.
    link_asker: Option<JoinHandle<()>>,
    /// Owner and group names for the destination entries `replan` reads.
    names: crate::fs::ids::IdNames,
    /// This side's ids for the owner and group names the sender sends with
    /// a chunk list or a `RecheckChanged` (none with `--numeric-ids`), as for the
    /// listing's entries.
    ids: Option<crate::fs::ids::IdMap>,
}

impl Receiver {
    /// Whether the session is over: every path planned, nothing in flight
    /// or waiting, and the end-of-session checks done. Asks for each check,
    /// once, when it is due.
    fn finished(&mut self) -> bool {
        if self.active != 0 || !self.queued.is_empty() {
            return false;
        }
        match self.session.step(SessionEvent::Idle) {
            SessionStep::SendRecheck => {
                tracing::debug!("asking the sender for its final re-check");
                self.out.send(Msg::Recheck(Recheck {}));
                false
            }
            SessionStep::AskLinks => {
                self.ask_link_check();
                false
            }
            SessionStep::Finish => true,
            _ => false,
        }
    }

    /// Acts on a session step for the listings and the planner.
    async fn act(&mut self, step: SessionStep) {
        if let SessionStep::Run {
            delete_before,
            mark_complete,
        } = step
        {
            if delete_before {
                self.delete_before().await;
            }
            if mark_complete {
                self.mark_complete().await;
            }
        }
    }

    /// The sender found a listed file changed at its final re-check: plan
    /// it again, under a new file id. A path this side did not plan as a
    /// regular file (refused, failed, or of another kind here) is left
    /// alone; the file placed earlier, if any, stays placed.
    async fn on_replan(&mut self, r: RecheckChanged) -> anyhow::Result<()> {
        self.session.take(EndEvent::RecheckChanged)?;
        let Some(entry) = r.entry.filter(|e| e.kind() == Kind::Regular) else {
            anyhow::bail!("protocol error: RecheckChanged without a regular file's entry");
        };
        let Ok(path) = RelPath::new(&entry.path) else {
            anyhow::bail!("protocol error: RecheckChanged with an invalid path");
        };
        if !self.regular.contains(&path) || self.failed.contains(&path) {
            tracing::debug!(
                ?path,
                "RecheckChanged for a path not planned as a regular file; ignored"
            );
            return Ok(());
        }
        // Bounded by `regular`: only paths checked above get in.
        if !self.replanned.insert(path.clone()) {
            anyhow::bail!("protocol error: a second RecheckChanged for one path");
        }
        self.plan_again(path, entry).await;
        Ok(())
    }

    /// Plans a file the sender found changed (`RecheckChanged`, or a hard-link name
    /// sent as a file of its own, `LinkChanged`) under a new file id.
    pub(super) async fn plan_again(&mut self, path: RelPath, mut entry: FileEntry) {
        entry.path = path.as_bytes().to_vec();
        // The sender's owner and group names become this side's ids.
        if let Some(map) = self.ids.as_mut() {
            map.localize(&mut entry);
        }
        self.ctx.families.entry_in(&mut entry);
        let links_known = self.kept_links.is_some();
        let again = match replan(&self.ctx, &mut self.names, &path, &entry, links_known).await {
            Ok(a) => a,
            Err(e) => {
                let msg = format!("re-planning: {e}");
                tracing::info!(?path, error = %msg, "receiver");
                self.ctx
                    .bus
                    .emit(super::Event::Failed(path.clone(), msg.clone()));
                self.errors.push((path, msg));
                return;
            }
        };
        if let Some(report) = &mut self.report {
            report.created += u64::from(again.created && again.request.is_some());
            if self.session.st() != SessionSt::Planning {
                self.persist.created(report.created);
            }
            // Its directory's mtime moves: applied again in the directory pass.
            report.touched.insert(parent_of(&path));
        }
        let Some((action, append_from)) = again.request else {
            // A metadata change only (rare: `--append` with a destination
            // not shorter). On the local bus only: a `RecheckChanged` costs the
            // sender a paced frame, and this side must not answer each with
            // a frame it cannot pace.
            if let Some(code) = again.itemize {
                self.ctx
                    .bus
                    .emit(super::Event::Itemized(path.clone(), code));
            }
            return;
        };
        tracing::info!(?path, "re-planned: changed during the sync");
        self.max_id += 1;
        let file_id = self.max_id;
        self.persist.plan(PlanEntry {
            file_id,
            path: path.as_bytes().to_vec(),
            action: action as i32,
            entry: Some(entry.clone()),
            append_from,
            created: again.created,
        });
        // Requested as the files of a resumed plan are, within the cap, and
        // itemized once its chunk list is resolved (bounded by the files in
        // flight, as the planner's deferred lines are).
        let deferred = Deferred {
            prehash: None,
            itemize: again.itemize.map(|planned| Itemize {
                planned,
                meta: None,
            }),
        };
        // `-H`: names the destination shares with it are linked to the new
        // file in the link pass, which runs once it is placed.
        let kept = self
            .kept_links
            .as_mut()
            .and_then(|k| k.remove(&path))
            .unwrap_or_default();
        for (name, link) in kept {
            self.max_id += 1;
            self.on_linked(Linked {
                file_id: self.max_id,
                path: name,
                entry: link,
                target: path.clone(),
                // Kept at the destination: linked again, not created.
                created: false,
            });
        }
        self.queued
            .push_back((file_id, path, entry, action, append_from, deferred));
    }

    /// The sender's final re-check is over.
    fn on_settled(&mut self, s: RecheckDone) -> anyhow::Result<()> {
        self.session.take(EndEvent::RecheckDone)?;
        self.vanished = s
            .vanished
            .iter()
            .filter_map(|p| RelPath::new(p).ok())
            .collect();
        self.vanished_omitted = s.vanished_omitted;
        if s.vanished_omitted > 0 {
            tracing::info!(
                omitted = s.vanished_omitted,
                "the sender reported more vanished files than listed"
            );
        }
        for e in s.errors {
            let path = RelPath::new(&e.path).unwrap_or_default();
            self.errors.push((path, format!("sender: {}", e.message)));
        }
        Ok(())
    }

    /// The sender's listing has ended and every path is planned: the plan
    /// is stored as complete, so a resumed session needs no listings.
    async fn mark_complete(&mut self) {
        self.await_own_walk().await;
        let Some(report) = &mut self.report else {
            return;
        };
        // Stored with the plan: a resumed session still tells of them.
        report.listed.foreign_links = self.peer_foreign_links;
        let report = &*report;
        let dirs = report
            .dirs
            .iter()
            .filter(|d| d.apply || report.touched.contains(&d.path))
            .map(|d| FileEntry {
                path: d.path.as_bytes().to_vec(),
                ..d.entry.clone()
            })
            .collect();
        let errors: Vec<(RelPath, String)> = self
            .walk_errors
            .iter()
            .chain(&report.errors)
            .cloned()
            .collect();
        let to_wire = |errors: &[(RelPath, String)]| -> Vec<PathError> {
            errors
                .iter()
                .map(|(p, m)| PathError {
                    path: p.as_bytes().to_vec(),
                    message: m.clone(),
                })
                .collect()
        };
        self.persist.complete(
            dirs,
            to_wire(&errors),
            (report.skipped, report.skipped_before),
            (self.peer_listing_incomplete, to_wire(&self.peer_gaps)),
            &report.listed,
            report.created,
        );
        // Saved now, not with the next round: a connection lost before
        // then would plan again rather than resume this plan.
        self.persist.flush().await;
    }

    /// Waits for this side's walk to end and records its problems.
    async fn await_own_walk(&mut self) {
        if let Some(listing) = self.listing.take() {
            match listing.await {
                Ok(summary) => {
                    self.walk_errors = walk_errors(&summary);
                    self.local_listing_incomplete = summary.incomplete;
                }
                Err(e) => {
                    self.walk_errors = vec![(RelPath::root(), format!("listing failed: {e}"))];
                    self.local_listing_incomplete = true;
                }
            }
        }
    }

    /// A file requested from the sender, now in flight.
    fn register(
        &mut self,
        file_id: u64,
        path: RelPath,
        entry: FileEntry,
        (action, append_from): (Action, u64),
        deferred: Deferred,
        slot: Option<tokio::sync::OwnedSemaphorePermit>,
    ) {
        self.active += 1;
        self.planned.entry(file_id).or_insert(0);
        #[cfg(feature = "test-hooks")]
        if let Some(peak) = &self.ctx.hooks.inflight_peak {
            peak.fetch_max(self.active, Ordering::SeqCst);
        }
        let span = tracing::debug_span!(
            parent: self.transfer.span(&self.ctx),
            "file",
            path = ?path,
            size = entry.size,
            kind = if action == Action::Whole { "new" } else { "delta" },
        );
        self.files.insert(
            file_id,
            RFile {
                path,
                entry,
                action,
                append_from: if action == Action::Append {
                    append_from
                } else {
                    0
                },
                deferred,
                identical: false,
                m: RecvFile::new(),
                received_before: 0,
                started: super::wait_start(&self.ctx.meter),
                assembly: None,
                hashed: None,
                held: None,
                marked: false,
                digest: None,
                _slot: slot,
                span,
                recv: None,
            },
        );
    }

    /// Every data stream for the file has ended with chunks still missing:
    /// ask again for those (bounded), or give the file up.
    async fn on_drained(&mut self, file_id: u64, gen: u32) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        if !f.m.at(gen, St::Receiving) {
            return;
        }
        let route = self
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&file_id)
            .cloned();
        // Routed since it became `Receiving`: the route goes only with that
        // state, a new generation or the file itself.
        let Some(route) = route else {
            unreachable!("a file being received has a route")
        };
        debug_assert_eq!(route.gen, gen, "a route of another generation");
        // Held by others only for local disk work (see `Slot`).
        let (missing, held) = match route.slot.lock().await.as_ref() {
            Some(w) => {
                let missing = w.missing_chunks();
                let held = w.held_of(&missing);
                (missing, held)
            }
            None => return,
        };
        if missing.is_empty() || route.pending.load(Ordering::SeqCst) != 0 {
            return;
        }
        match f.m.step(FileEvent::Drained { gen }) {
            FileStep::Rerequest => {}
            FileStep::Fail => {
                let msg = "incomplete after retries".to_string();
                self.fail(file_id, Some(Status::WriteError), msg).await;
                return;
            }
            _ => unreachable!("checked above: the file is being received"),
        }
        #[cfg(feature = "test-hooks")]
        if let Some(c) = &self.ctx.rerequests {
            c.fetch_add(1, Ordering::SeqCst);
        }
        tracing::info!(path = ?f.path, missing = missing.len(), "re-requesting chunks");
        let list = f.m.list();
        #[cfg(feature = "test-hooks")]
        if let Some(h) = &self.ctx.hooks.before_rerequest {
            let path = f.path.clone();
            h(&path).await;
        }
        route.pending.fetch_add(missing.len(), Ordering::SeqCst);
        let held = held
            .into_iter()
            .map(|(i, n)| (sender_idx(route.idx_base, i), n))
            .collect();
        self.send_need(
            file_id,
            list,
            missing
                .into_iter()
                .map(|i| sender_idx(route.idx_base, i))
                .collect(),
            &held,
        );
    }

    /// Requests chunks `idxs` (sender indices) of `file_id`'s chunk list
    /// number `list`, in pieces that fit a frame (see
    /// `limits::need_pieces`); `held`: the bytes held of some of them (see
    /// `NeedChunks.held`).
    fn send_need(
        &self,
        file_id: u64,
        list: u32,
        idxs: Vec<u32>,
        held: &std::collections::BTreeMap<u32, u32>,
    ) {
        for n in need_pieces(file_id, list, idxs, held, need_piece(&self.ctx.hooks)) {
            self.out.send(Msg::Need(n));
        }
    }

    fn ack(&self, file_id: u64, status: Status, message: String) {
        self.out.send(Msg::Ack(FileAck {
            file_id,
            status: status as i32,
            message,
            matched: 0,
            in_place: false,
        }));
    }

    /// Takes the file's writer out of the routing table (it is dropped, which
    /// persists its progress for a later writer to adopt), keeping count of
    /// what the sender delivered to it.
    async fn retire_writer(&mut self, file_id: u64) {
        let route = self
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&file_id);
        if let Some(r) = route {
            // Held by others only for local disk work (see `Slot`).
            let writer = r.slot.lock().await.take();
            let received = match writer {
                Some(w) => {
                    let received = w.received();
                    // Waits for the index where a drop would not.
                    if let Err(e) = w.close().await {
                        tracing::warn!(file_id, error = %e, "recording a writer's progress failed");
                    }
                    received
                }
                None => 0,
            };
            if let Some(f) = self.files.get_mut(&file_id) {
                f.received_before += received;
            }
            if let Some(g) = &r.gate {
                g.close();
            }
        }
    }

    /// Marks the file failed; `ack` tells the sender why (none if the sender
    /// itself gave up).
    async fn fail(&mut self, file_id: u64, ack: Option<Status>, msg: String) {
        self.retire_writer(file_id).await;
        // Finished files leave the table; late events for them are ignored.
        let Some(f) = self.files.remove(&file_id) else {
            return;
        };
        self.active -= 1;
        self.release_list(file_id);
        tracing::info!(path = ?f.path, error = %msg, "file failed");
        self.ctx
            .bus
            .emit(super::Event::Failed(f.path.clone(), msg.clone()));
        self.failed.insert(f.path.clone());
        self.errors.push((f.path.clone(), msg.clone()));
        if let Some(status) = ack {
            self.ack(file_id, status, msg);
        }
        // The planner's slot goes only after the ack (see `on_finalized`).
        drop(f);
    }

    /// Grants the sender room for `records` chunk records of lists, with
    /// the rest freed by this main-loop event (see `grant_room`).
    fn grant_lists(&mut self, records: u64) {
        self.freed += records;
    }

    /// Sends the room freed by the event just handled, in one `ListRoom`.
    /// Sent with `Out::send`, which never waits: the main loop must not
    /// wait on the peer (see the deadlock invariant at `run_role`).
    fn grant_room(&mut self) {
        let records = std::mem::take(&mut self.freed);
        if records > 0 {
            self.out.send(Msg::ListRoom(ListRoom { records }));
        }
    }

    /// The file has left `files`: its list's room goes back to the sender.
    fn release_list(&mut self, file_id: u64) {
        let n = self.lists.release(file_id);
        self.grant_lists(n);
    }

    /// Counts a list start or a withdrawal for `file_id` against
    /// [`MAX_LIST_STARTS`] and reserves the room the new list announces
    /// (`total`; 0 for a withdrawal). A new list for the file replaces the
    /// old one, whose room is freed; a file no longer in flight keeps
    /// nothing. A list beyond the room granted fails the session.
    fn restart_list(&mut self, file_id: u64, total: u32) -> anyhow::Result<()> {
        let Some(starts) = self.planned.get_mut(&file_id) else {
            anyhow::bail!(
                "protocol error: chunk list for file id {file_id}, which was never planned"
            );
        };
        *starts += 1;
        if *starts > MAX_LIST_STARTS {
            anyhow::bail!(
                "protocol error: more than {MAX_LIST_STARTS} chunk lists for file id {file_id}"
            );
        }
        let freed = self.lists.reserve(file_id, u64::from(total)).map_err(|e| {
            anyhow::anyhow!("protocol error: chunk list beyond the granted room: {e}")
        })?;
        #[cfg(feature = "test-hooks")]
        if let Some(peak) = &self.ctx.hooks.list_peak {
            peak.fetch_max(self.lists.total(), Ordering::SeqCst);
        }
        // Late (the file failed or was placed): nothing is kept.
        let late = if self.files.contains_key(&file_id) {
            0
        } else {
            self.lists.release(file_id)
        };
        self.grant_lists(freed + late);
        Ok(())
    }

    /// The start of a chunk list. It takes the list's whole announced
    /// total of room before anything of it is looked at or held; the later
    /// parts are covered by it (assembly refuses more).
    async fn on_chunk_list_start(&mut self, s: ChunkListStart) -> anyhow::Result<()> {
        let file_id = s.file_id;
        self.restart_list(file_id, s.total)?;
        let Some(f) = self.files.get_mut(&file_id) else {
            tracing::debug!(file_id, "chunk list for a file not in flight");
            return Ok(());
        };
        self.ctx.hooks.event("part", &f.path);
        f.m.step(FileEvent::ListStarted);
        let assembled = parts::start(&mut f.assembly, s, f.append_from);
        self.on_assembled(file_id, assembled).await;
        Ok(())
    }

    /// More of a chunk list. A malformed sequence fails the file, like a
    /// list that does not tile it.
    async fn on_chunk_list_more(&mut self, m: ChunkListMore) -> anyhow::Result<()> {
        let file_id = m.file_id;
        if !self.planned.contains_key(&file_id) {
            anyhow::bail!(
                "protocol error: chunk list for file id {file_id}, which was never planned"
            );
        }
        let Some(f) = self.files.get_mut(&file_id) else {
            tracing::debug!(file_id, "chunk list part for a file not in flight");
            return Ok(());
        };
        self.ctx.hooks.event("part", &f.path);
        let assembled = parts::more(&mut f.assembly, m);
        self.on_assembled(file_id, assembled).await;
        Ok(())
    }

    /// The sender drops the file's list: a new one follows.
    fn on_withdraw_chunk_list(&mut self, w: WithdrawChunkList) -> anyhow::Result<()> {
        self.restart_list(w.file_id, 0)?;
        if let Some(f) = self.files.get_mut(&w.file_id) {
            f.assembly = None;
            f.m.step(FileEvent::ListWithdrawn);
        }
        Ok(())
    }

    /// What a part of a chunk list made of the file's list: the complete
    /// list goes to `on_chunk_list`; a malformed one fails the file.
    async fn on_assembled(&mut self, file_id: u64, assembled: Result<Option<Assembled>, String>) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        match assembled {
            Ok(Some((d, hashed))) => {
                // The file is placed with the size, mtime, mode and ids its
                // list was hashed under, not the walk's: a change between
                // the walk and the hash (a `chmod`, or a file renamed over
                // it) must not leave new content with old metadata.
                let st = &hashed.stat;
                f.entry.size = d.size;
                (f.entry.mtime_sec, f.entry.mtime_nsec) = (st.mtime_sec, st.mtime_nsec);
                (f.entry.mode, f.entry.uid, f.entry.gid) = (st.mode, st.uid, st.gid);
                (f.entry.user, f.entry.group) = (hashed.user, hashed.group);
                f.hashed = Some(hashed.stat);
                if let Some(map) = self.ids.as_mut() {
                    map.localize(&mut f.entry);
                }
                // The mtime as this side can hold it (see `Families::entry_in`).
                self.ctx.families.entry_in(&mut f.entry);
                self.on_chunk_list(file_id, Arc::new(d)).await
            }
            Ok(None) => {}
            Err(e) => {
                f.m.step(FileEvent::ListMalformed);
                let msg = format!("chunk list in parts: {e}");
                self.fail(file_id, Some(Status::WriteError), msg).await;
            }
        }
    }

    /// The file's latest chunk list is complete: open it now, or keep it
    /// until the current step ends.
    async fn on_chunk_list(&mut self, file_id: u64, digest: Arc<FileDigest>) {
        let Some(f) = self.files.get_mut(&file_id) else {
            unreachable!("the caller just looked the file up")
        };
        f.assembly = None;
        match f.m.step(FileEvent::ListComplete(digest)) {
            FileStep::Open(o) => self.open(file_id, o).await,
            FileStep::Wait => {}
            _ => unreachable!("a complete list is opened or kept"),
        }
    }

    /// Opens the `.part` for chunk list `o.n`, once the current writer is
    /// retired.
    async fn open(&mut self, file_id: u64, o: Open<Arc<FileDigest>>) {
        let Some(f) = self.files.get_mut(&file_id) else {
            unreachable!("the caller just looked the file up")
        };
        let Open {
            list: digest, gen, ..
        } = o;
        self.ctx.hooks.event("chunklist", &f.path);
        let (path, action) = (f.path.clone(), f.action);
        #[cfg(feature = "test-hooks")]
        if let Some(h) = &self.ctx.hooks.before_open {
            h(&path).await;
        }
        let prehash = f.deferred.prehash.take();
        let sparse = f.entry.sparse || self.ctx.opts.preserve.sparse;
        // A new chunk list replaces the previous writer; it must be gone
        // before the next one opens the same `.part`.
        self.retire_writer(file_id).await;
        let (ctx, events) = (self.ctx.clone(), self.events.clone());
        self.tasks.spawn(async move {
            #[cfg(feature = "test-hooks")]
            ctx.hooks.held(super::Step::Open, &path).await;
            let result = open_writer(ctx, path, action, prehash, digest, sparse).await;
            let _ = events.send(Ev::Recv(Done::Opened {
                file_id,
                gen,
                result,
            }));
        });
    }

    /// Verifies the file's `.part`; `on_verified` asks the sender next.
    fn spawn_verify(&self, file_id: u64, gen: u32, w: FileWriter) {
        let f = &self.files[&file_id];
        let (ctx, events, path) = (self.ctx.clone(), self.events.clone(), f.path.clone());
        let place = tracing::debug_span!(parent: &f.span, "place");
        let received = w.received();
        self.tasks.spawn(
            async move {
                #[cfg(feature = "test-hooks")]
                ctx.hooks.held(super::Step::Verify, &path).await;
                let result = verify(ctx, w, path).await.map(Box::new);
                let _ = events.send(Ev::Recv(Done::Verified {
                    file_id,
                    gen,
                    received,
                    result,
                }));
            }
            .instrument(place),
        );
    }

    /// Places what the file holds, now that the sender said its source is
    /// unchanged: renames the verified `.part`, or settles an identical
    /// destination in place.
    fn spawn_commit(&self, file_id: u64, gen: u32, held: Held, digest: Arc<FileDigest>) {
        let f = &self.files[&file_id];
        let (ctx, events, path, entry) = (
            self.ctx.clone(),
            self.events.clone(),
            f.path.clone(),
            f.entry.clone(),
        );
        let place = tracing::debug_span!(parent: &f.span, "place");
        self.tasks.spawn(
            async move {
                #[cfg(feature = "test-hooks")]
                ctx.hooks.held(super::Step::Commit, &path).await;
                let (received, result) = match held {
                    Held::Writer(v, received) => {
                        (received, commit(ctx, *v, path, entry, digest).await)
                    }
                    Held::Identical(file) => {
                        (0, settle_identical(ctx, file, path, entry, digest).await)
                    }
                };
                let _ = events.send(Ev::Recv(Done::Finalized {
                    file_id,
                    gen,
                    received,
                    result,
                }));
            }
            .instrument(place),
        );
    }

    async fn on_done(&mut self, d: Done) {
        match d {
            Done::Linked(l) => self.on_linked(*l),
            Done::Planned(p) => {
                self.persist.plan(PlanEntry {
                    file_id: p.file_id,
                    path: p.path.as_bytes().to_vec(),
                    action: p.action as i32,
                    entry: Some(p.entry.clone()),
                    append_from: p.append_from,
                    created: p.created,
                });
                let p = *p;
                self.register(
                    p.file_id,
                    p.path.clone(),
                    p.entry,
                    (p.action, p.append_from),
                    p.deferred,
                    Some(p.slot),
                );
                // Requested only now that it is registered: an answer can
                // never find the file unknown. Completions and peer frames
                // travel on separate channels, and a completion sent first
                // is not always received first (an mpsc slot still being
                // written hides the ones behind it). `Out::send` never waits:
                // a main loop must not wait on the peer, so this frame is not
                // paced. With a peer that reads, the planner's in-flight slots
                // bound how many queue; one that frees slots without reading
                // (acks for files it never read the plan of) is stopped by
                // the writer's ceiling (`limits::out_ceiling`).
                self.ctx.hooks.event("plan", &p.path);
                self.out.send(Msg::Plan(PlanItem {
                    file_id: p.file_id,
                    path: p.path.as_bytes().to_vec(),
                    action: p.action as i32,
                    append_from: p.append_from,
                }));
            }
            Done::Created => self.persist.made(),
            Done::PlannerFinished(mut r) => {
                // What earlier connections created is there now, so this
                // plan did not count it.
                r.created += self.persist.created_before();
                self.max_id = self.max_id.max(r.max_id);
                self.regular = std::mem::take(&mut r.regular);
                self.kept_links = Some(std::mem::take(&mut r.kept_links));
                self.report = Some(*r);
                let step = self.session.step(SessionEvent::PlannerFinished);
                self.act(step).await;
            }
            Done::DeleteBefore(pass, reply) => {
                self.pending_before = Some((*pass, reply));
                let step = self.session.step(SessionEvent::DeleteBeforeReady);
                self.act(step).await;
            }
            Done::DeleteDuring {
                pass,
                incomplete,
                reply,
            } => {
                let deleted = self.run_deletes(*pass, incomplete).await;
                let _ = reply.send(deleted);
            }
            Done::Drained { file_id, gen } => self.on_drained(file_id, gen).await,
            Done::Opened {
                file_id,
                gen,
                result,
            } => self.on_opened(file_id, gen, result).await,
            Done::Ready {
                file_id,
                gen,
                writer,
                marked,
            } => {
                let Some(f) = self.files.get_mut(&file_id) else {
                    return;
                };
                if !matches!(f.m.step(FileEvent::Ready { gen }), FileStep::Verify) {
                    return;
                }
                f.marked = marked;
                f.recv = None;
                self.routes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&file_id);
                self.spawn_verify(file_id, gen, *writer);
            }
            Done::Verified {
                file_id,
                gen,
                received,
                result,
            } => self.on_verified(file_id, gen, received, result).await,
            Done::Finalized {
                file_id,
                gen,
                received,
                result,
            } => self.on_finalized(file_id, gen, received, result).await,
            Done::StreamFailed { file_id, gen, msg } => {
                let current = self.files.get_mut(&file_id).is_some_and(|f| {
                    matches!(f.m.step(FileEvent::StreamFailed { gen }), FileStep::Fail)
                });
                if current {
                    self.fail(file_id, Some(Status::WriteError), msg).await;
                }
            }
        }
    }

    async fn on_opened(&mut self, file_id: u64, gen: u32, result: io::Result<Opened>) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        // A list that comes meanwhile waits in the machine, so only this
        // result ends Opening, and the generation cannot move before it.
        debug_assert!(f.m.at(gen, St::Opening), "a stale open");
        let end = match &result {
            Ok(Opened::Identical { .. }) => OpenEnd::Identical,
            Ok(Opened::Writer(fill)) if fill.remote.is_empty() && fill.local.is_empty() => {
                OpenEnd::Complete
            }
            Ok(Opened::Writer(_)) => OpenEnd::Missing,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => OpenEnd::Busy,
            Err(_) => OpenEnd::Failed,
        };
        let step = f.m.step(FileEvent::Opened { gen, end });
        let o = match (step, result) {
            (FileStep::Open(newer), result) => {
                // Superseded while opening: drop this writer, open the newer list.
                drop(result);
                self.open(file_id, newer).await;
                return;
            }
            (FileStep::Fail, Err(e)) => {
                let msg = if e.kind() == io::ErrorKind::WouldBlock {
                    // Another session writes the same destination; a later
                    // run (or this session's resume) retries it.
                    crate::part_file::PART_BUSY.to_string()
                } else {
                    format!("opening partial file: {e}")
                };
                self.fail(file_id, Some(Status::WriteError), msg).await;
                return;
            }
            (FileStep::ConfirmIdentical | FileStep::VerifyAdopted | FileStep::Receive, Ok(o)) => o,
            _ => unreachable!("opening ends as its result says"),
        };
        let fill = match o {
            Opened::Identical { file, digest } => {
                f.digest = Some(digest);
                f.identical = true;
                self.ctx
                    .bus
                    .emit(super::Event::Skipped(f.path.clone(), f.entry.size));
                self.ctx
                    .busy
                    .skipped_bytes
                    .fetch_add(f.entry.size, Ordering::Relaxed);
                self.ctx.hooks.event("identical", &f.path);
                if let Some(code) = f.deferred.itemize.take().and_then(|i| i.meta) {
                    emit_itemized(&self.ctx, &self.out, &f.path, code);
                }
                // The sender has nothing to deliver; settled in place once
                // it says the source is unchanged.
                self.out.send(Msg::Need(NeedChunks {
                    file_id,
                    chunk_idx: Vec::new(),
                    held: Default::default(),
                    list: f.m.list(),
                }));
                self.confirm(file_id, Held::Identical(file));
                return;
            }
            Opened::Writer(fill) => *fill,
        };
        if fill.writer.is_open() {
            self.ctx.hooks.event("open", &f.path);
        }
        f.digest = Some(fill.digest.clone());
        if let Some(i) = f.deferred.itemize.take() {
            emit_itemized(&self.ctx, &self.out, &f.path, i.planned);
        }
        self.ctx
            .bus
            .emit(super::Event::FileOpened(f.path.clone(), f.entry.size));
        let Fill {
            writer,
            remote,
            local,
            digest,
            bases,
            old,
            gate,
            idx_base,
        } = fill;
        // Everything not requested from the sender (local copies, adopted
        // chunks) needs no transfer: shown as matched now, counted once the
        // file is placed (a local copy may still fail and be requested).
        let needed: u64 = remote
            .iter()
            .filter_map(|&i| digest.chunks.get(i as usize))
            .map(|c| c.len as u64)
            .sum();
        self.ctx.bus.emit(super::Event::FileMatched(
            f.path.clone(),
            digest.size.saturating_sub(needed),
        ));
        self.ctx.hooks.event("need", &f.path);
        if f.m.st() == St::Verifying {
            // Nothing needed: every chunk was adopted from earlier progress.
            self.out.send(Msg::Need(NeedChunks {
                file_id,
                chunk_idx: Vec::new(),
                held: Default::default(),
                list: f.m.list(),
            }));
            self.spawn_verify(file_id, gen, writer);
            return;
        }
        f.recv = Some(tracing::debug_span!(parent: &f.span, "recv"));
        // Chunks an earlier connection left partly written: requested from
        // where they stopped. They have no basis (see `open_writer`), so
        // they are among the raw ones.
        let held: std::collections::BTreeMap<u32, u32> = writer
            .held_of(&remote)
            .into_iter()
            .map(|(i, n)| (sender_idx(idx_base, i), n))
            .collect();
        let route = Route {
            gen,
            slot: Arc::new(tokio::sync::Mutex::new(Some(writer))),
            digest: digest.clone(),
            pending: Arc::new(AtomicUsize::new(
                remote.len() + usize::from(!local.is_empty()),
            )),
            path: f.path.clone(),
            old,
            offered: Arc::default(),
            gate,
            idx_base,
            list: f.m.list(),
            marks: Arc::default(),
        };
        // Routed before the request goes out, so no data stream can miss it.
        self.routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(file_id, route.clone());
        // The request for the chunks without a basis first (empty means
        // "nothing needed for now"); the chunks with one are requested by
        // the basis task once their signatures are out; the local copies
        // run while the sender delivers. Every remote chunk is already
        // counted in `pending`, whichever request carries it.
        // In place, writes are ordered, so the file gets one ascending
        // request (after its bases): its streams then open in order and
        // the one the cursor needs is never behind the others.
        let alone = remote.is_empty();
        let (raw, request) = match (&route.gate, &route.old) {
            (Some(_), Some(_)) => (None, remote),
            _ => {
                let based: HashSet<u32> = bases.iter().map(|b| b.0).collect();
                let (based, raw): (Vec<u32>, Vec<u32>) =
                    remote.into_iter().partition(|i| based.contains(i));
                (Some(raw), based)
            }
        };
        if let Some(raw) = raw {
            self.send_need(
                file_id,
                route.list,
                raw.into_iter().map(|i| sender_idx(idx_base, i)).collect(),
                &held,
            );
        }
        if !request.is_empty() {
            match route.old.clone() {
                Some(old) => {
                    let (ctx, out, r) = (self.ctx.clone(), self.out.clone(), route.clone());
                    let budget = self.basis_budget.clone();
                    self.tasks.spawn(offer_bases(
                        ctx, out, r, old, bases, request, file_id, budget,
                    ));
                }
                None => self.send_need(
                    file_id,
                    route.list,
                    request
                        .into_iter()
                        .map(|i| sender_idx(idx_base, i))
                        .collect(),
                    &held,
                ),
            }
        }
        if !local.is_empty() {
            let (ctx, events) = (self.ctx.clone(), self.events.clone());
            self.tasks
                .spawn(copy_local_chunks(ctx, route, local, alone, events, file_id));
        }
    }

    /// Holds what is to be placed and asks the sender whether its source
    /// is unchanged; [`Receiver::on_verdict`] goes on.
    fn confirm(&mut self, file_id: u64, held: Held) {
        let Some(f) = self.files.get_mut(&file_id) else {
            unreachable!("the caller just looked the file up")
        };
        f.held = Some(held);
        self.ctx.hooks.event("mayplace", &f.path);
        self.out.send(Msg::MayPlace(MayPlace {
            file_id,
            gen: f.m.list(),
        }));
    }

    /// Drops what a file held for placing (its source changed, or a newer
    /// chunk list replaces it) and goes on with the newer list, if one came.
    async fn drop_held(
        &mut self,
        file_id: u64,
        held: Option<Held>,
        then: Option<Open<Arc<FileDigest>>>,
    ) {
        let Some(f) = self.files.get_mut(&file_id) else {
            unreachable!("the caller just looked the file up")
        };
        if let Some(Held::Writer(v, received)) = held {
            v.discard().await;
            f.received_before += received;
        }
        if let Some(o) = then {
            self.open(file_id, o).await;
        }
    }

    async fn on_verified(
        &mut self,
        file_id: u64,
        gen: u32,
        received: u64,
        result: Result<Box<Verified>, FinalizeError>,
    ) {
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        // As in `on_opened`: only this result ends the verification.
        debug_assert!(f.m.at(gen, St::Verifying), "a stale verify");
        debug_assert_eq!(f.m.assembling(), f.assembly.is_some());
        let end = match &result {
            Ok(_) => VerifyEnd::Verified,
            Err(FinalizeError::HashMismatch { .. }) => VerifyEnd::HashMismatch,
            Err(_) => VerifyEnd::Failed,
        };
        // Set by this writer's `Done::Ready` only: a writer verified without
        // one (it adopted every chunk from an earlier `.part`) received no
        // marked stream.
        let marked = std::mem::take(&mut f.marked);
        match (f.m.step(FileEvent::Verified { gen, end }), result) {
            // The sender has started a newer list meanwhile (it retried
            // the file): this one is stale, not worth asking about.
            (FileStep::Discard { then }, Ok(v)) => {
                self.drop_held(file_id, Some(Held::Writer(v, received)), then)
                    .await;
            }
            // Every stream ended with the sender's word that the source is
            // unchanged: placed without asking. Not after a re-request, whose
            // streams may cover only part of the file.
            (FileStep::Confirm, Ok(v)) if marked && !f.m.rerequested() => {
                f.held = Some(Held::Writer(v, received));
                self.ctx.hooks.event("marked", &f.path);
                let list = f.m.list();
                self.on_verdict(PlaceVerdict {
                    file_id,
                    changed: false,
                    gen: list,
                })
                .await;
            }
            (FileStep::Confirm, Ok(v)) => self.confirm(file_id, Held::Writer(v, received)),
            // The same for a mismatch: nothing is held, and the `.part`
            // stays for the newer list to adopt (#811).
            (FileStep::Discard { then }, Err(_)) => {
                f.received_before += received;
                tracing::info!(path = ?f.path, "whole-file hash mismatch of an older chunk list");
                self.drop_held(file_id, None, then).await;
            }
            (FileStep::Mismatch { give_up }, Err(_)) => {
                f.received_before += received;
                tracing::info!(path = ?f.path, give_up, "whole-file hash mismatch");
                self.ack(
                    file_id,
                    Status::HashMismatch,
                    "whole-file hash mismatch".into(),
                );
                if give_up {
                    let msg = "whole-file hash mismatch after retry".to_string();
                    self.fail(file_id, None, msg).await;
                }
            }
            (FileStep::Fail, Err(e)) => {
                self.fail(file_id, Some(Status::WriteError), e.to_string())
                    .await;
            }
            _ => unreachable!("verifying ends as its result says"),
        }
    }

    /// The sender's answer to `MayPlace`: place the file, or (its source
    /// changed) drop it and wait for the new chunk list the sender sends,
    /// or for its give-up. Not a whole-file mismatch: it is not counted
    /// as one.
    async fn on_verdict(&mut self, v: PlaceVerdict) {
        let file_id = v.file_id;
        let Some(f) = self.files.get_mut(&file_id) else {
            tracing::debug!(file_id, "place verdict for a file not in flight");
            return;
        };
        let gen = f.m.gen();
        debug_assert_eq!(f.m.assembling(), f.assembly.is_some());
        match f.m.step(FileEvent::Verdict {
            list: v.gen,
            changed: v.changed,
        }) {
            FileStep::Ignore => {
                tracing::debug!(file_id, "place verdict for a file not waiting for one");
            }
            // The source changed, or a newer list started before the
            // verdict (the sender sent it first): what we hold is stale,
            // whatever the verdict says.
            FileStep::Discard { then } => {
                tracing::info!(path = ?f.path, "the source changed; not placing it");
                let held = f.held.take();
                self.drop_held(file_id, held, then).await;
            }
            FileStep::Place => {
                let (Some(held), Some(digest)) = (f.held.take(), f.digest.clone()) else {
                    // `confirm` holds what to place as the file becomes
                    // Confirming, and the digest is known since it opened.
                    unreachable!("a file waiting for its verdict holds what to place")
                };
                self.spawn_commit(file_id, gen, held, digest);
            }
            _ => unreachable!("a verdict is ignored, discards or places"),
        }
    }

    async fn on_finalized(
        &mut self,
        file_id: u64,
        gen: u32,
        received: u64,
        result: Result<(), FinalizeError>,
    ) {
        // (`identical` files arrive here from `settle_identical`.)
        let Some(f) = self.files.get_mut(&file_id) else {
            return;
        };
        // As in `on_opened`: only this result ends the placing.
        debug_assert!(f.m.at(gen, St::Placing), "a stale commit");
        let step = f.m.step(FileEvent::Placed {
            gen,
            ok: result.is_ok(),
        });
        match result {
            Ok(()) => {
                debug_assert!(matches!(step, FileStep::Placed), "{step:?}");
                let (path, size) = (f.path.clone(), f.entry.size);
                // Settled in place is a metadata-only update, not a transfer.
                if !f.identical {
                    super::record_file(&self.ctx.meter, f.started, size);
                    self.placed_size += size;
                    self.ctx.bus.emit(super::Event::FileDone(path, size));
                    self.files_placed += 1;
                    self.ctx.tally.files_placed.fetch_add(1, Ordering::Relaxed);
                    self.persist.transferred();
                }
                // What this session did not take from the sender: local
                // copies, earlier sessions' progress, or all of a file
                // settled in place. Bytes an earlier writer of this session
                // received were taken from the sender all the same.
                let matched = size.saturating_sub(f.received_before + received);
                self.ctx.meter.add(Counter::BytesMatched, matched);
                // Placed (the sender said its source was unchanged, so it
                // has not given up on it). The ack is queued before the
                // file (and with it the planner's slot) is dropped: the
                // planner's next `Plan` then follows the ack, and the
                // sender never sees more files in flight than the window.
                let placed = self.files.remove(&file_id);
                self.active -= 1;
                self.release_list(file_id);
                if let Some(f) = &placed {
                    self.note_placed(f.path.clone(), f.entry.nlink, f.hashed);
                }
                self.persist.done(file_id);
                self.ctx.progress.store(true, Ordering::Relaxed);
                self.out.send(Msg::Ack(FileAck {
                    file_id,
                    status: Status::Done as i32,
                    message: String::new(),
                    matched,
                    in_place: placed.as_ref().is_some_and(|f| f.identical),
                }));
                drop(placed);
            }
            Err(e) => {
                debug_assert!(matches!(step, FileStep::Fail), "{step:?}");
                self.fail(file_id, Some(Status::WriteError), e.to_string())
                    .await;
            }
        }
    }

    /// The sender gave up on the file. Nothing of it is placed: a file is
    /// placed only on the sender's word that its source is unchanged, and
    /// once it has given that word it may not give the file up.
    async fn on_source_error(&mut self, file_id: u64, msg: String) -> anyhow::Result<()> {
        let step = self
            .files
            .get_mut(&file_id)
            .map(|f| f.m.step(FileEvent::SourceError));
        if let Some(FileStep::ProtocolError(_)) = step {
            anyhow::bail!(
                "protocol error: SourceError for file id {file_id}, which is being placed"
            );
        }
        self.fail(file_id, None, format!("sender: {msg}")).await;
        Ok(())
    }

    async fn handle(&mut self, ev: Ev) -> anyhow::Result<()> {
        match ev {
            Ev::Recv(d) => {
                #[cfg(feature = "test-hooks")]
                let counter = match &d {
                    Done::Opened { .. }
                    | Done::Ready { .. }
                    | Done::Drained { .. }
                    | Done::StreamFailed { .. }
                    | Done::Verified { .. }
                    | Done::Finalized { .. } => self.ctx.hooks.results_handled.clone(),
                    _ => None,
                };
                self.on_done(d).await;
                #[cfg(feature = "test-hooks")]
                if let Some(c) = counter {
                    c.fetch_add(1, Ordering::SeqCst);
                }
            }
            Ev::Ctrl(In::ChunkListStart(s)) => self.on_chunk_list_start(s).await?,
            Ev::Ctrl(In::ChunkListMore(m)) => self.on_chunk_list_more(m).await?,
            Ev::Ctrl(In::WithdrawChunkList(w)) => self.on_withdraw_chunk_list(w)?,
            Ev::Ctrl(In::PlaceVerdict(v)) => self.on_verdict(v).await,
            Ev::Ctrl(In::RecheckChanged(r)) => self.on_replan(r).await?,
            Ev::Ctrl(In::RecheckDone(s)) => self.on_settled(s)?,
            Ev::Ctrl(In::LinkChanged(u)) => self.on_unlinked(u).await?,
            Ev::Ctrl(In::LinksChecked(_)) => self.on_links_checked()?,
            Ev::Ctrl(In::SourceError(e)) => self.on_source_error(e.file_id, e.message).await?,
            Ev::PeerListingEnd(e, gaps) => {
                // The session's errors report it, as an `irsync:` line.
                if e.incomplete {
                    tracing::debug!("the sender's listing is incomplete");
                }
                self.peer_listing_incomplete = e.incomplete;
                self.peer_gaps = gaps;
                self.peer_foreign_links = e.foreign_links;
                let step = self.session.step(SessionEvent::ListingEnd);
                self.act(step).await;
            }
            Ev::Ctrl(In::Error(e)) => return Err(PeerError(e.message).into()),
            Ev::Ctrl(In::Heartbeat(_)) => {
                unreachable!("the control reader takes it (`side_info`)")
            }
            Ev::PeerEof => {
                return Err(TransportError(
                    "the sender closed the control stream before the session ended".into(),
                )
                .into())
            }
            Ev::PeerFailed(e) | Ev::WriterFailed(e) => return Err(TransportError(e).into()),
            Ev::ProtocolError(e) => anyhow::bail!("protocol error: {e}"),
            Ev::Crashed(e) => anyhow::bail!("internal error: {e}"),
            Ev::PeerListing | Ev::Send(_) => {}
        }
        Ok(())
    }

    /// The session failed: drop every open writer (persisting its progress
    /// for the next connection), let in-flight file tasks end, and record
    /// the files they placed meanwhile as done. A file verified and
    /// waiting for its verdict is not done: it is dropped like any writer,
    /// and the next connection asks again.
    async fn shut_down(&mut self, events: &mut Events) {
        #[cfg(feature = "test-hooks")]
        self.ctx
            .hooks
            .held(super::Step::ShutDown, &RelPath::root())
            .await;
        for f in self.files.values_mut() {
            drop(f.held.take());
        }
        let ids: Vec<u64> = self
            .routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .collect();
        for id in ids {
            self.retire_writer(id).await;
        }
        self.tasks.close();
        if tokio::time::timeout(TASK_DRAIN, self.tasks.wait())
            .await
            .is_err()
        {
            tracing::warn!("file tasks still running after the session failed");
        }
        while let Ok(ev) = events.try_recv() {
            // A writer that got all its chunks but was not verified yet
            // records them for the next connection.
            if let Ev::Recv(Done::Ready {
                file_id, writer, ..
            }) = ev
            {
                if let Err(e) = writer.close().await {
                    tracing::warn!(file_id, error = %e, "recording a writer's progress failed");
                }
                continue;
            }
            if let Ev::Recv(Done::Finalized {
                file_id,
                gen,
                result: Ok(()),
                ..
            }) = ev
            {
                let placed = self
                    .files
                    .get(&file_id)
                    .filter(|f| f.m.at(gen, St::Placing))
                    .map(|f| (f.path.clone(), f.entry.nlink, f.hashed, f.identical));
                if let Some((path, nlink, hashed, identical)) = placed {
                    // As in `on_finalized`: the next connection does not
                    // place it again, so its link check needs the stat now,
                    // and the metrics must count it now (#1267).
                    self.note_placed(path, nlink, hashed);
                    self.persist.done(file_id);
                    if !identical {
                        self.files_placed += 1;
                        self.ctx.tally.files_placed.fetch_add(1, Ordering::Relaxed);
                        self.persist.transferred();
                    }
                }
            }
        }
    }

    /// Where links have a kind (see `Families::link_kinds`): looks once
    /// more at each link this session made as a file link (`relink`), now
    /// that every entry is placed. One whose
    /// target is a directory now is made again as a directory link, under
    /// a temporary name and renamed into place, as the planner makes links;
    /// a link that is no longer the one made is left alone.
    async fn second_look(&mut self, report: &mut PlannerReport) {
        let relink = std::mem::take(&mut report.relink);
        if relink.is_empty() {
            return;
        }
        let ctx = self.ctx.clone();
        let done = blocking(move || {
            let mut out = Vec::new();
            for (path, entry) in relink {
                ctx.hooks.event("second-look", &path);
                let at = ctx.place(&path);
                if link_kind(&at, &entry.link_target) != (LinkKind::Dir, true) {
                    continue;
                }
                let ours = match at.parent() {
                    Ok((dir, name)) => dir
                        .read_link(&name)
                        .is_ok_and(|t| t == entry.link_target),
                    Err(e) => {
                        tracing::debug!(?path, error = %e, "second look: its directory cannot be opened");
                        false
                    }
                };
                if !ours {
                    continue;
                }
                let apply = ctx.apply_opts(&entry);
                let made = place_via_temp(
                    &at,
                    |dir, tmp| dir.symlink(tmp, &entry.link_target, LinkKind::Dir),
                    &entry,
                    &apply,
                );
                out.push((path, made.err().map(|e| e.to_string())));
            }
            Ok(out)
        })
        .await
        .unwrap_or_else(|e| vec![(RelPath::root(), Some(e.to_string()))]);
        for (path, failed) in done {
            match failed {
                // Its directory's mtime moved: applied again in the directory pass.
                None => {
                    report.touched.insert(parent_of(&path));
                }
                Some(e) => self.errors.push((path, format!("symlink: {e}"))),
            }
        }
    }

    /// Applies directory metadata deepest first, after all their contents.
    async fn directory_pass(&mut self, report: &mut PlannerReport) {
        let dirs = std::mem::take(&mut report.dirs);
        let touched = std::mem::take(&mut report.touched);
        let ctx = self.ctx.clone();
        let errors = blocking(move || {
            let mut errors = Vec::new();
            for d in dirs.iter().rev() {
                if !(d.apply || touched.contains(&d.path)) {
                    continue;
                }
                let apply = ctx.apply_opts(&d.entry);
                if let Err(e) = apply_metadata_beneath(&ctx.place(&d.path), &d.entry, &apply) {
                    errors.push((d.path.clone(), format!("directory metadata: {e}")));
                }
            }
            Ok(errors)
        })
        .await
        .unwrap_or_else(|e| vec![(RelPath::root(), e.to_string())]);
        self.errors.extend(errors);
    }
}

/// `--partial-dir` inside the root, as a path to leave out of the listing.
fn partial_dir_rel(pd: Option<&Path>) -> Option<RelPath> {
    let pd = pd.filter(|p| p.is_relative())?;
    RelPath::from_os(pd.as_os_str()).ok()
}

/// Runs the receiver role to completion: `SessionDone` is sent once the
/// sender's listing has ended, every path is planned and every requested
/// file is acknowledged (DONE only for verified, placed files). With
/// `--paranoid` the sender's final re-check comes first: `Recheck` at that
/// point, then the files it re-plans, until `RecheckDone` and those are done.
///
/// A resumed session whose stored plan is complete skips both listings and
/// requests the files not yet placed; one with an incomplete plan lists and
/// plans afresh, keeping the stored file ids and skipping placed files.
pub(super) async fn run(
    ctx: Arc<Ctx>,
    out: Out,
    listing_out: ListingOut,
    events_tx: mpsc::UnboundedSender<Ev>,
    mut events: Events,
    mut peer: PeerEvents,
    peer_listing: mpsc::Receiver<Listed>,
) -> anyhow::Result<Outcome> {
    let hashed_before = ctx.files_hashed();
    let mut persist = Persister::start(&ctx).await;
    persist.report_created(ctx.busy.clone());
    // Link targets placed by earlier connections of this session.
    let placed_from = persist
        .placed_stats()
        .iter()
        .filter_map(|p| Some((RelPath::new(&p.path).ok()?, p.stat?)))
        .collect();
    let stored = persist.stored_plan().clone();
    let routes: Routes = Arc::default();
    let bytes = Arc::new(AtomicU64::new(0));
    let acceptor = tokio::spawn(accept_streams(
        ctx.clone(),
        routes.clone(),
        events_tx.clone(),
        bytes.clone(),
    ));
    let mut r = Receiver {
        ctx: ctx.clone(),
        out: out.clone(),
        events: events_tx.clone(),
        routes,
        files: HashMap::new(),
        active: 0,
        report: None,
        peer_listing_incomplete: false,
        peer_gaps: Vec::new(),
        peer_foreign_links: 0,
        listing: None,
        walk_errors: Vec::new(),
        local_listing_incomplete: false,
        pending_before: None,
        delete_refused: false,
        deleted: Vec::new(),
        would_delete: Vec::new(),
        max_delete_reached: false,
        files_placed: 0,
        placed_size: 0,
        errors: Vec::new(),
        persist,
        transfer: TransferPhase::default(),
        tasks: TaskTracker::new(),
        links: Vec::new(),
        failed: HashSet::new(),
        queued: VecDeque::new(),
        inflight_cap: inflight_cap(&ctx),
        basis_budget: Arc::new(ByteBudget::new(basis_budget(&ctx.hooks))),
        lists: ListBudget::new(list_budget(&ctx.hooks)),
        planned: HashMap::new(),
        freed: 0,
        session: RecvSession::new(ctx.opts.settle, ctx.opts.check_links),
        max_id: stored.entries.iter().map(|e| e.file_id).max().unwrap_or(0),
        regular: HashSet::new(),
        replanned: HashSet::new(),
        vanished: Vec::new(),
        vanished_omitted: 0,
        kept_links: None,
        placed_from,
        unlinked: HashSet::new(),
        link_asker: None,
        names: crate::fs::ids::IdNames::new(),
        ids: (!ctx.opts.numeric_ids).then(crate::fs::ids::IdMap::new),
    };
    let mut planner_abort = None;
    let delete = ctx.opts.delete != DeleteMode::Off;
    let start = begin(ctx.resumed, stored.plan_complete, delete, ctx.opts.dry_run);
    if start == Begin::ResumePlan {
        // No listing: this side's half of the listing stream ends empty.
        listing_out.finish();
        // Nor one from the sender: it ends its half empty once our first
        // `PlanItem` arrives. Let go of the planner's queue first, so the
        // listing reader takes that empty half as expected rather than as
        // a listing that never came (see `listing_stream::read_listing`).
        drop(peer_listing);
        r.resume_plan(stored).await;
    } else {
        let prior = Prior::new(&stored, |id| r.persist.is_done(id));
        if ctx.resumed {
            // Both progress displays learn what earlier connections placed
            // (the sender's ahead of the first request): the planner does
            // not report those files again, and a new process has no
            // `FileDone` of them.
            let placed = prior.placed_bytes();
            ctx.bus.emit(super::Event::PlacedBefore(placed));
            r.out
                .send(Msg::ResumeTotals(irsync_proto::v1::ResumeTotals {
                    placed_before: Some(placed),
                    ..Default::default()
                }));
        }
        let (local_tx, local_rx) = mpsc::channel(LISTING_QUEUE);
        let root = ctx.root.clone();
        let root_missing = blocking(move || {
            Ok(crate::platform::native_path(&root)
                .and_then(std::fs::symlink_metadata)
                .is_err())
        })
        .await
        .unwrap_or(false);
        if ctx.opts.dry_run && root_missing {
            // A dry run does not create the root: there is nothing to list.
            drop(local_tx);
            listing_out.send_first(Frame::End(ListingEnd {
                incomplete: false,
                count: 0,
                foreign_links: 0,
            }));
            listing_out.finish();
        } else {
            r.listing = Some(spawn_listing(
                ListingSpec {
                    phase: ctx.phase(PhaseKind::List),
                    root: ctx.root.clone(),
                    base: ctx.base.clone(),
                    // Everything this side has: filters shape the sender's
                    // walk, and the planner applies them for deletions.
                    filters: Arc::new(FilterSet::new(vec![])),
                    hasher: ctx.hasher.clone(),
                    scope: ctx.scope.clone(),
                    skip: partial_dir_rel(ctx.opts.partial_dir.as_deref()),
                    hard_links: false,
                    recursive: ctx.opts.preserve.recursive,
                    dirs: ctx.opts.preserve.dirs,
                    bus: Some(ctx.bus.clone()),
                    cold: Some(ctx.cold.clone()),
                    busy: Some(ctx.busy.clone()),
                    activity: Some(ctx.activity.clone()),
                    meter: Some(ctx.meter.clone()),
                    single: ctx.single.clone(),
                    families: ctx.families,
                    source: false,
                    hash_listing: ctx.opts.hash_listing,
                    #[cfg(feature = "test-hooks")]
                    inject: ctx.hooks.inject_listing.clone(),
                    #[cfg(feature = "test-hooks")]
                    drop_after: None,
                    #[cfg(feature = "test-hooks")]
                    cut_after: None,
                },
                out.clone(),
                listing_out,
                Some(local_tx),
                None,
            ));
        }
        let planner = tokio::spawn(
            plan(
                ctx.clone(),
                out.clone(),
                events_tx.clone(),
                peer_listing,
                local_rx,
                prior,
            )
            .instrument(tracing::Span::current()),
        );
        planner_abort = Some(planner.abort_handle());
        // A planner that dies without reporting must not leave us waiting.
        let events = events_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = planner.await {
                if e.is_panic() {
                    let why = super::panic_message(e.into_panic());
                    let _ = events.send(Ev::Crashed(format!("the planner panicked: {why}")));
                }
            }
        });
    }
    drop(events_tx);
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let res: anyhow::Result<()> = loop {
        if r.finished() {
            break Ok(());
        }
        // Own completions before peer events (see `run_role`).
        let ev = tokio::select! {
            biased;
            _ = tick.tick() => {
                r.persist.bytes(bytes.load(Ordering::Relaxed));
                r.persist.maybe_flush().await;
                continue;
            }
            Some(ev) = events.recv() => ev,
            Some(ev) = peer.recv() => {
                #[cfg(feature = "test-hooks")]
                if let Some(d) = ctx.hooks.slow_peer_events {
                    tokio::time::sleep(d).await;
                }
                ev
            }
            else => break Err(anyhow::anyhow!("event channel closed")),
        };
        if let Err(e) = r.handle(ev).await {
            break Err(e);
        }
        r.grant_room();
        r.pump();
    };
    r.transfer.end();
    if let Err(e) = res {
        acceptor.abort();
        if let Some(t) = r.link_asker.take() {
            t.abort();
        }
        if let Some(p) = planner_abort {
            p.abort();
        }
        if let Some(l) = r.listing.take() {
            l.abort();
        }
        // Nothing the peer sends matters now: a reader waiting on a full
        // queue reads on (and drops) instead of stalling its stream.
        drop(peer);
        r.shut_down(&mut events).await;
        r.persist.bytes(bytes.load(Ordering::Relaxed));
        r.persist.flush().await;
        return Err(e);
    }
    if !ctx.opts.dry_run {
        r.link_pass().await;
    }
    let mut report = r.report.take().unwrap_or_default();
    // `--delete-after` (and `--delete-during`): after every file is placed,
    // before the directory pass so directories that lost entries get their
    // metadata (mtime) applied again.
    if let Some(pass) = report.deletes.take() {
        r.await_own_walk().await;
        let incomplete = r.peer_listing_incomplete || r.local_listing_incomplete;
        for p in r.run_deletes(pass, incomplete).await {
            report.touched.insert(parent_of(&p));
        }
    }
    if !ctx.opts.dry_run {
        r.second_look(&mut report).await;
        r.directory_pass(&mut report).await;
    }
    // This side's warnings go to the sender's user too (`SessionDone`);
    // the sender's own (links it left out) it tells its user itself.
    let mut warnings = Vec::new();
    if report.skipped_specials > 0 {
        let w = crate::session::outcome::skipped_specials(report.skipped_specials);
        super::outcome::log_warning(ctx.meter.side(), &w);
        warnings.push(w);
    }
    let own_warnings = warnings.clone();
    // A plan stored as complete has them already; this connection's
    // listing, if there was one, says so too.
    report.listed.foreign_links = report.listed.foreign_links.max(r.peer_foreign_links);
    if let Some(w) = crate::session::outcome::skipped_links(report.listed.foreign_links) {
        warnings.push(w);
    }
    let bytes_total = bytes.load(Ordering::Relaxed);
    // Every problem this side recorded: its own walk, the planner (mkdir,
    // symlink, special, metadata, refused paths), files and directories.
    // The peer folds them into its outcome, so a push reports them too.
    let mut errors = std::mem::take(&mut r.walk_errors);
    errors.append(&mut report.errors);
    errors.append(&mut r.errors);
    // The session's counts for the metrics, as this side's outcome has
    // them: a dry run creates nothing, yet counts what it would create.
    ctx.busy.counts.raise(&Counts::new(
        &report.listed,
        report.skipped.saturating_sub(report.skipped_before),
        report.created,
    ));
    // The final skipped and deletion counts, even for a session shorter
    // than one heartbeat interval.
    out.send(Msg::Heartbeat(ctx.busy.heartbeat()));
    let (deleted, deleted_omitted) = capped_paths(&r.deleted);
    let (would_delete, would_delete_omitted) = capped_paths(&r.would_delete);
    #[cfg(feature = "test-hooks")]
    let lost_at_done = ctx
        .hooks
        .drop_at_done
        .as_ref()
        .is_some_and(|a| a.swap(false, Ordering::SeqCst));
    #[cfg(not(feature = "test-hooks"))]
    let lost_at_done = false;
    let done = Msg::Done(SessionDone {
        files_placed: r.files_placed,
        bytes_received: bytes_total,
        errors: capped_errors(&errors),
        deleted_paths: deleted,
        would_delete_paths: would_delete,
        max_delete_reached: r.max_delete_reached,
        created: report.created,
        placed_size: r.placed_size,
        deleted_omitted,
        would_delete_omitted,
        listed: Some(report.listed.to_wire()),
        warnings: own_warnings,
    });
    if lost_at_done {
        tracing::warn!("fault injection: dropping the connection in place of SessionDone");
        ctx.conn.close(99u32.into(), b"fault");
    } else {
        out.send(done);
    }
    // Finished: a later run with the same key starts a new session.
    r.persist.finish().await;
    // Added after `SessionDone`: a sender names its own walk's gaps.
    errors.extend(
        std::mem::take(&mut r.peer_gaps)
            .into_iter()
            .map(|(p, why)| (p, format!("sender: walk: {why}"))),
    );
    if r.peer_listing_incomplete {
        errors.push((RelPath::root(), "the sender's listing is incomplete".into()));
    }
    out.finish();
    // Let the sender read SessionDone and close its side.
    #[cfg(feature = "test-hooks")]
    let close_timeout = ctx.hooks.close_timeout.unwrap_or(CLOSE_TIMEOUT);
    #[cfg(not(feature = "test-hooks"))]
    let close_timeout = CLOSE_TIMEOUT;
    let _ = tokio::time::timeout(close_timeout, async {
        while let Some(ev) = peer.recv().await {
            if matches!(ev, Ev::PeerEof | Ev::PeerFailed(_)) {
                break;
            }
        }
    })
    .await;
    acceptor.abort();
    Ok(Outcome {
        session_id: ctx.session_id,
        resumed: ctx.resumed,
        files_transferred: r.files_placed,
        bytes_transferred: bytes_total,
        files_skipped: report.skipped,
        listed: report.listed,
        created: report.created,
        transferred_size: r.placed_size,
        bytes_sent: ctx.stream_bytes.sent_total(),
        bytes_received: ctx.stream_bytes.received_total(),
        wire_sent: ctx.conn.stats().udp_tx.bytes,
        wire_received: ctx.conn.stats().udp_rx.bytes,
        files_hashed: ctx.files_hashed() - hashed_before,
        errors,
        deleted: r.deleted,
        deleted_omitted: 0,
        would_delete: r.would_delete,
        would_delete_omitted: 0,
        max_delete_reached: r.max_delete_reached,
        vanished: r.vanished,
        vanished_omitted: r.vanished_omitted,
        warnings,
        usage: Default::default(),
        reconnects: 0,
        conn: None,
        key_exchange: None,
        #[cfg(feature = "test-hooks")]
        retained_files: r.files.len(),
    })
}
