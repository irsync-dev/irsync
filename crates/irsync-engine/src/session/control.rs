//! Control-stream plumbing shared by both roles: a writer task that owns the
//! `SendStream`, a reader task that owns the `RecvStream` and dispatches
//! frames, the listing producer (whose frames go out on the listing stream,
//! see [`super::listing_stream`]), and session persistence.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iroh::endpoint::{RecvStream, SendStream};
use irsync_proto::chunk::FileDigest;
use irsync_proto::index::v1::{PlacedStat, PlanEntry, SessionPlan, SessionProgress};
use irsync_proto::v1::{
    file_entry::Kind, listing_frame::Frame, receiver_frame, sender_frame, FileEntry, Hash,
    Heartbeat, ListingEnd, PathError, ReceiverFrame, ResumeTotals, SenderFrame, SourceStat,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::engine::{Ctx, PeerEvents};
use super::limits::{Backlog, ByteBudget, OUT_BUDGET, PEER_EVENTS};
use super::listing_stream::{ListingOut, PeerScan};
use super::single::SingleFile;
use super::{IndexScope, SessionRecord};
use crate::filter::{FilterSet, Verdict};
use crate::fs::paths::RelPath;
use crate::hasher::Hasher;
use crate::index::{IndexHandle, Updated};
use crate::net::frame::{read_msg_tapped, write_msg_tapped, StreamBytes};
use crate::net::tap::StreamTap;
use crate::plan::PathView;
use crate::scan::{walk_below, ScanEvent, ScanItem, ScanSummary, WalkOpts, WALK_THREADS};
use crate::telemetry::Phase;

/// How long to wait for the peer to take our last bytes before giving up.
pub(super) const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// Session rows are written at most this often (plus a final write).
const PERSIST_EVERY: Duration = Duration::from_secs(2);

/// One role's half of the control stream: the sender writes
/// [`SenderFrame`]s and the receiver [`ReceiverFrame`]s, whichever of them
/// is the client. A side reads its peer's kind, so a frame the other role
/// sends does not decode as one it may receive.
pub(crate) trait CtrlFrame: prost::Message + Default + Clone + Send + 'static {
    /// The frame's message.
    type Msg: InMsg + Sync + std::fmt::Debug;
    fn wrap(msg: Self::Msg) -> Self;
    fn into_msg(self) -> Option<Self::Msg>;
    fn msg(&self) -> Option<&Self::Msg>;
    /// A heartbeat to send.
    fn heartbeat(h: Heartbeat) -> Self::Msg;
    /// A fatal error to send.
    fn error(e: irsync_proto::v1::Error) -> Self::Msg;
    /// What the reader handles itself (a heartbeat, resume totals), or the
    /// message for the role's main loop.
    fn side_info(msg: Self::Msg) -> Result<SideInfo, Self::Msg>;
    /// `SessionDone`, the last frame of the stream.
    fn is_last(msg: &Self::Msg) -> bool;
    /// `PlanItem`: `ResumeTotals` may not come after the first.
    fn is_request(msg: &Self::Msg) -> bool;
    /// The frames the test hooks send in place of `msg`.
    fn tamper(t: &super::hooks::Tamper, msg: Self::Msg) -> Vec<Self::Msg>;
}

/// A message of the peer's role, as the role's events carry it.
pub(crate) trait InMsg: Send + 'static {
    /// `SessionDone`, the peer's last frame.
    fn is_session_done(&self) -> bool;
}

impl InMsg for sender_frame::Msg {
    fn is_session_done(&self) -> bool {
        false
    }
}

impl InMsg for receiver_frame::Msg {
    fn is_session_done(&self) -> bool {
        matches!(self, receiver_frame::Msg::Done(_))
    }
}

impl<M: InMsg> Ev<M> {
    /// The peer's `SessionDone`.
    #[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
    fn is_session_done(&self) -> bool {
        matches!(self, Ev::Ctrl(m) if m.is_session_done())
    }
}

/// The sender's handle on its control stream writer.
pub(super) type SenderOut = Out<SenderFrame, receiver_frame::Msg>;
/// The receiver's handle on its control stream writer.
pub(super) type ReceiverOut = Out<ReceiverFrame, sender_frame::Msg>;
/// What the sender's main loop reacts to.
pub(super) type SenderEv = Ev<receiver_frame::Msg>;
/// What the receiver's main loop reacts to.
pub(super) type ReceiverEv = Ev<sender_frame::Msg>;

/// A frame the control reader handles itself, not the role.
pub(crate) enum SideInfo {
    Heartbeat(Heartbeat),
    ResumeTotals(ResumeTotals),
}

impl CtrlFrame for SenderFrame {
    type Msg = sender_frame::Msg;
    fn wrap(msg: Self::Msg) -> Self {
        SenderFrame { msg: Some(msg) }
    }
    fn into_msg(self) -> Option<Self::Msg> {
        self.msg
    }
    fn msg(&self) -> Option<&Self::Msg> {
        self.msg.as_ref()
    }
    fn heartbeat(h: Heartbeat) -> Self::Msg {
        sender_frame::Msg::Heartbeat(h)
    }
    fn error(e: irsync_proto::v1::Error) -> Self::Msg {
        sender_frame::Msg::Error(e)
    }
    fn side_info(msg: Self::Msg) -> Result<SideInfo, Self::Msg> {
        match msg {
            sender_frame::Msg::Heartbeat(h) => Ok(SideInfo::Heartbeat(h)),
            m => Err(m),
        }
    }
    fn is_last(_: &Self::Msg) -> bool {
        false
    }
    fn is_request(_: &Self::Msg) -> bool {
        false
    }
    fn tamper(t: &super::hooks::Tamper, msg: Self::Msg) -> Vec<Self::Msg> {
        t.sender_frames(msg)
    }
}

impl CtrlFrame for ReceiverFrame {
    type Msg = receiver_frame::Msg;
    fn wrap(msg: Self::Msg) -> Self {
        ReceiverFrame { msg: Some(msg) }
    }
    fn into_msg(self) -> Option<Self::Msg> {
        self.msg
    }
    fn msg(&self) -> Option<&Self::Msg> {
        self.msg.as_ref()
    }
    fn heartbeat(h: Heartbeat) -> Self::Msg {
        receiver_frame::Msg::Heartbeat(h)
    }
    fn error(e: irsync_proto::v1::Error) -> Self::Msg {
        receiver_frame::Msg::Error(e)
    }
    fn side_info(msg: Self::Msg) -> Result<SideInfo, Self::Msg> {
        match msg {
            receiver_frame::Msg::Heartbeat(h) => Ok(SideInfo::Heartbeat(h)),
            receiver_frame::Msg::ResumeTotals(t) => Ok(SideInfo::ResumeTotals(t)),
            m => Err(m),
        }
    }
    fn is_last(msg: &Self::Msg) -> bool {
        matches!(msg, receiver_frame::Msg::Done(_))
    }
    fn is_request(msg: &Self::Msg) -> bool {
        matches!(msg, receiver_frame::Msg::Plan(_))
    }
    fn tamper(t: &super::hooks::Tamper, msg: Self::Msg) -> Vec<Self::Msg> {
        t.receiver_frames(msg)
    }
}

/// What a role's main loop reacts to: inbound control frames (`M`, the
/// peer's role's messages), transport trouble, and completions of the
/// tasks the role spawned.
pub(super) enum Ev<M> {
    /// A control frame.
    Ctrl(M),
    /// The peer started its listing (sent once, at its first listing frame).
    PeerListing,
    /// The peer's listing ended (its last listing frame), with the paths its
    /// walk could not list and why (the first [`MAX_DONE_ERRORS`] gaps; one
    /// at the root may name its directory in the reason alone).
    PeerListingEnd(ListingEnd, Vec<(RelPath, String)>),
    /// The peer finished its control stream.
    PeerEof,
    /// A stream from the peer failed (the message names the stream).
    PeerFailed(String),
    /// A stream to the peer failed (the message names the stream).
    WriterFailed(String),
    /// The peer broke a rule of the protocol.
    ProtocolError(String),
    /// A task of this side panicked: a bug, not the link, so the session
    /// fails for good rather than being redialled (#810).
    Crashed(String),
    /// Role-specific task completion.
    Recv(super::receiver::Done),
    Send(super::sender::Done),
}

/// Handle the stream readers post peer events with: a frame waits while the
/// main loop has [`PEER_EVENTS`] queued, and so does the reader's stream.
pub(super) struct PeerTx<M> {
    tx: mpsc::Sender<Ev<M>>,
    #[cfg(feature = "test-hooks")]
    peak: Option<Arc<std::sync::atomic::AtomicUsize>>,
    #[cfg(feature = "test-hooks")]
    stop_after_done: bool,
}

impl<M> Clone for PeerTx<M> {
    fn clone(&self) -> Self {
        PeerTx {
            tx: self.tx.clone(),
            #[cfg(feature = "test-hooks")]
            peak: self.peak.clone(),
            #[cfg(feature = "test-hooks")]
            stop_after_done: self.stop_after_done,
        }
    }
}

impl<M: InMsg> PeerTx<M> {
    /// A queue of peer events and its handle (see [`PEER_EVENTS`]).
    #[cfg_attr(not(feature = "test-hooks"), allow(unused_variables))]
    pub fn channel(hooks: &super::SideHooks) -> (PeerTx<M>, PeerEvents<M>) {
        let (tx, rx) = mpsc::channel(PEER_EVENTS);
        let tx = PeerTx {
            tx,
            #[cfg(feature = "test-hooks")]
            peak: hooks.peer_events_peak.clone(),
            #[cfg(feature = "test-hooks")]
            stop_after_done: hooks.stop_reading_after_done,
        };
        (tx, rx)
    }

    /// Queues `ev`, waiting while the queue is full. Once the main loop is
    /// gone the event is dropped, so a reader reads on until it is aborted.
    pub async fn send(&self, ev: Ev<M>) {
        #[cfg(feature = "test-hooks")]
        let done = self.stop_after_done && ev.is_session_done();
        let _ = self.tx.send(ev).await;
        #[cfg(feature = "test-hooks")]
        if done {
            std::future::pending::<()>().await;
        }
        #[cfg(feature = "test-hooks")]
        if let Some(p) = &self.peak {
            p.fetch_max(
                self.tx.max_capacity() - self.tx.capacity(),
                std::sync::atomic::Ordering::SeqCst,
            );
        }
    }
}

/// A frame on its way to the writer; `paced` is the bytes it holds of the
/// writer's [`ByteBudget`] (zero for `Out::send`), given back once written,
/// and `len` its size in the writer's [`Backlog`].
struct Queued<F> {
    frame: F,
    paced: usize,
    len: usize,
}

/// Handle for queueing control frames (`F`, this side's role's) to the
/// writer task. `M` is the peer's role's messages, as the role's events
/// carry them.
pub(super) struct Out<F, M> {
    tx: mpsc::UnboundedSender<Option<Queued<F>>>,
    budget: Arc<ByteBudget>,
    /// Every byte queued and not yet written, paced or not.
    backlog: Arc<Backlog>,
    /// Where the role learns that the backlog went past its ceiling.
    events: mpsc::UnboundedSender<Ev<M>>,
    /// Set once `SessionDone` is queued: it is the last frame of the
    /// stream, and whatever comes after it is dropped (see [`Out::queue`]).
    done: Arc<Mutex<bool>>,
    #[cfg(feature = "test-hooks")]
    peak: Option<Arc<std::sync::atomic::AtomicUsize>>,
}

impl<F, M> Clone for Out<F, M> {
    fn clone(&self) -> Self {
        Out {
            tx: self.tx.clone(),
            budget: self.budget.clone(),
            backlog: self.backlog.clone(),
            events: self.events.clone(),
            done: self.done.clone(),
            #[cfg(feature = "test-hooks")]
            peak: self.peak.clone(),
        }
    }
}

/// A frame that holds its bytes of the writer's budget and is not queued
/// yet (see [`Out::reserve`]); dropped unsent, it gives them back.
pub(super) struct Paced<F: CtrlFrame, M> {
    out: Out<F, M>,
    frame: Option<Queued<F>>,
}

impl<F: CtrlFrame, M> Paced<F, M> {
    /// Queues the frame behind everything queued so far.
    pub fn send(mut self) {
        if let Some(q) = self.frame.take() {
            let n = q.paced;
            if !self.out.queue(q) {
                self.out.budget.release(n);
            }
        }
    }
}

impl<F: CtrlFrame, M> Drop for Paced<F, M> {
    fn drop(&mut self) {
        if let Some(q) = self.frame.take() {
            self.out.budget.release(q.paced);
        }
    }
}

impl<F: CtrlFrame, M> Out<F, M> {
    /// Queues `msg` without waiting: for main loops, which must never wait
    /// on the network (see the invariant in `run_role`).
    pub fn send(&self, msg: F::Msg) {
        let frame = F::wrap(msg);
        let len = frame.encoded_len();
        // A closed writer surfaces as `Ev::WriterFailed`; nothing to do here.
        self.queue(Queued {
            frame,
            paced: 0,
            len,
        });
    }

    /// Hands `q` to the writer, counting it in the backlog; false if the
    /// writer is gone. The backlog past its ceiling (see
    /// `limits::out_ceiling`) means the peer is not reading what an honest
    /// peer reads: the role is told, once, and fails the session. Nothing
    /// here waits, so the main loops may queue as before.
    ///
    /// `SessionDone` ends the stream: a frame queued after it is dropped
    /// (false). The peer stops reading there, and the tasks beside the role
    /// (the heartbeat, the walk) do not know that the role has finished.
    /// The lock keeps a frame from another thread from slipping in behind
    /// `SessionDone`.
    fn queue(&self, q: Queued<F>) -> bool {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        if *done {
            return false;
        }
        *done = q.frame.msg().is_some_and(F::is_last);
        let len = q.len;
        if self.backlog.add(len) {
            let _ = self.events.send(Ev::ProtocolError(format!(
                "the peer is not reading its control stream: {} bytes wait for it, \
                 above the ceiling of {}",
                self.backlog.bytes(),
                self.backlog.ceiling()
            )));
        }
        if self.tx.send(Some(q)).is_err() {
            self.backlog.sub(len);
            return false;
        }
        true
    }

    /// Queues `msg` once the writer has room for it under [`OUT_BUDGET`]
    /// bytes of paced frames not yet written, so a slow link stalls the
    /// caller instead of growing the queue. Only for spawned tasks that may
    /// wait on the peer, never a main loop. Frames from `send` and
    /// `send_paced` share one queue, so their order is kept.
    pub(crate) async fn send_paced(&self, msg: F::Msg) {
        self.reserve(msg).await.send();
    }

    /// Waits for room for `msg` as [`Out::send_paced`] does, without
    /// queueing it yet, so a caller can check after the wait that the frame
    /// is still wanted. Once the writer is gone it returns at once.
    pub(crate) async fn reserve(&self, msg: F::Msg) -> Paced<F, M> {
        let frame = F::wrap(msg);
        let n = frame.encoded_len();
        let gone = tokio::select! {
            () = self.budget.acquire(n) => false,
            () = self.tx.closed() => true,
        };
        #[cfg(feature = "test-hooks")]
        if let Some(p) = &self.peak {
            p.fetch_max(self.budget.held(), std::sync::atomic::Ordering::SeqCst);
        }
        Paced {
            out: self.clone(),
            frame: (!gone).then_some(Queued {
                frame,
                paced: n,
                len: n,
            }),
        }
    }

    /// Ask the writer to finish the stream after everything queued so far.
    pub fn finish(&self) {
        let _ = self.tx.send(None);
    }
}

/// Spawns the writer: frames go out in queue order, and a paced frame's
/// bytes return to the budget once written; `finish` ends the stream and
/// waits (bounded) until the peer has the bytes. `ceiling` bounds the
/// bytes queued and not yet written (see `limits::out_ceiling`).
pub(super) fn spawn_writer<F: CtrlFrame + crate::net::tap::WireMsg, M: Send + 'static>(
    mut send: SendStream,
    events: mpsc::UnboundedSender<Ev<M>>,
    bytes: Arc<StreamBytes>,
    hooks: &super::SideHooks,
    ceiling: usize,
    tap: StreamTap,
    scope: &super::span_scope::SpanScope,
) -> (Out<F, M>, JoinHandle<()>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Option<Queued<F>>>();
    let budget = Arc::new(ByteBudget::new(OUT_BUDGET));
    let backlog = Arc::new(Backlog::new(ceiling));
    let tamper = hooks.tamper();
    let (written, unqueued, writer_events) = (budget.clone(), backlog.clone(), events.clone());
    let task = scope.spawn(async move {
        while let Some(Some(q)) = rx.recv().await {
            for msg in q
                .frame
                .into_msg()
                .into_iter()
                .flat_map(|m| F::tamper(&tamper, m))
            {
                let c = F::wrap(msg);
                if let Err(e) = write_msg_tapped(&mut send, &c, &tap).await {
                    let _ = writer_events.send(Ev::WriterFailed(format!("control stream: {e}")));
                    return;
                }
                bytes.sent(&c);
            }
            written.release(q.paced);
            unqueued.sub(q.len);
        }
        if send.finish().is_ok() {
            tap.finished();
            let _ = tokio::time::timeout(DRAIN_TIMEOUT, send.stopped()).await;
        }
    });
    let out = Out {
        tx,
        budget,
        backlog,
        events,
        done: Arc::default(),
        #[cfg(feature = "test-hooks")]
        peak: hooks.out_peak.clone(),
    };
    (out, task)
}

/// A listing entry's hash as a hash-only digest (no chunk list), which is all
/// the planner compares.
pub(super) fn view_of(entry: irsync_proto::v1::FileEntry) -> PathView {
    let digest = entry.whole_hash.as_ref().and_then(|h| {
        let hash: [u8; 32] = h.bytes.clone().try_into().ok()?;
        Some(FileDigest {
            size: entry.size,
            hash,
            chunks: Vec::new(),
        })
    });
    PathView { entry, digest }
}

/// One item of a listing as the receiver's planner consumes it.
// A `PathView` is large (a whole `FileEntry`); boxing it would cost an allocation
// per listed entry for a channel that holds items briefly.
#[allow(clippy::large_enum_variant)]
pub(super) enum Listed {
    View(PathView),
    /// Entries at or below this path are missing from the listing (see
    /// `ScanEvent::Gap`); it is at its place in path order.
    Gap(RelPath),
}

/// Spawns the reader: every control frame but heartbeats goes to `events`,
/// and a full queue stops the reading. The peer's listing has a stream of
/// its own; `scan` is what its reader has seen. A heartbeat that reports
/// data received on this connection sets `progress`.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_reader<P: CtrlFrame + crate::net::tap::WireMsg>(
    recv: RecvStream,
    events: PeerTx<P::Msg>,
    bytes: Arc<StreamBytes>,
    bus: super::EventBus,
    activity: Arc<std::sync::atomic::AtomicU64>,
    progress: Arc<std::sync::atomic::AtomicBool>,
    scan: Arc<PeerScan>,
    tally: Arc<super::engine::Tally>,
    tap: StreamTap,
    scope: &super::span_scope::SpanScope,
) -> JoinHandle<bool> {
    scope.spawn(read_control::<P, _>(
        recv, events, bytes, bus, activity, progress, scan, tally, tap,
    ))
}

/// A reader that bumps `activity` on every read that brings bytes, so a
/// large frame still arriving over a slow link counts as progress for the
/// idle watchdog, not only once it is complete.
struct Counted<R> {
    inner: R,
    activity: Arc<std::sync::atomic::AtomicU64>,
}

impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Counted<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let res = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.activity
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        res
    }
}

/// The reader's loop; see [`spawn_reader`]. Returns whether the peer ended
/// the stream itself, rather than the stream failing.
#[allow(clippy::too_many_arguments)]
async fn read_control<P: CtrlFrame + crate::net::tap::WireMsg, R: tokio::io::AsyncRead + Unpin>(
    recv: R,
    events: PeerTx<P::Msg>,
    bytes: Arc<StreamBytes>,
    bus: super::EventBus,
    activity: Arc<std::sync::atomic::AtomicU64>,
    progress: Arc<std::sync::atomic::AtomicBool>,
    scan: Arc<PeerScan>,
    tally: Arc<super::engine::Tally>,
    tap: StreamTap,
) -> bool {
    let mut recv = Counted {
        inner: recv,
        activity,
    };
    // `ResumeTotals` comes once, before the first `PlanItem` (#823).
    let mut totals_allowed = true;
    loop {
        // Activity is counted per read, in `Counted`.
        let frame = read_msg_tapped::<P, _>(&mut recv, &tap).await;
        if let Ok(Some(f)) = &frame {
            bytes.received(f);
        }
        match frame.map(|f| f.map(P::into_msg)) {
            Ok(Some(Some(msg))) => match P::side_info(msg) {
                // Counted as activity by `Counted`; it also carries the peer's
                // progress this side cannot otherwise see.
                Ok(SideInfo::Heartbeat(h)) => {
                    use crate::session::{Event, Party};
                    // After the peer's `ListingEnd` its walk position is stale.
                    let walking = h.walking.filter(|_| !scan.ended());
                    if let Some(walking) = walking {
                        // Empty bytes are the root.
                        if let Ok(at) = RelPath::new(&walking) {
                            let seen = scan.seen();
                            bus.emit(Event::Scanned {
                                party: Party::Peer,
                                entries: seen.files(),
                                bytes: seen.total_size,
                                at: Some(at),
                            });
                        }
                    }
                    // Only a receiver sends these: data it took in on this
                    // connection is progress for this side, the sender,
                    // which otherwise counts only finished sends and files.
                    if h.received_bytes > 0 {
                        progress.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    if let Some(udp) = &h.udp {
                        bus.emit(Event::UdpBuffers {
                            party: Party::Peer,
                            used: crate::net::udp_watch::UdpUse::from_wire(udp),
                        });
                    }
                    if h.skipped_bytes > 0 {
                        bus.emit(Event::PeerSkipped(h.skipped_bytes));
                    }
                    // Only a receiver deletes: what it removed on this
                    // connection, which a sender whose session fails
                    // would otherwise never count (#1202).
                    tally
                        .deleted
                        .fetch_max(h.deleted_here, std::sync::atomic::Ordering::Relaxed);
                    // Only a receiver sends them: the session's counts for
                    // the metrics, which only it can know (#1203).
                    if let Some(c) = &h.counts {
                        tally
                            .peer_counts
                            .raise(&super::counts::Counts::from_wire(c));
                    }
                    if h.deleted_count > 0 || h.delete_total > 0 {
                        bus.emit(Event::Delete {
                            party: Party::Peer,
                            done: h.deleted_count,
                            total: (h.delete_total > 0).then_some(h.delete_total),
                        });
                    }
                }
                // Only a receiver sends these, so this side is the source.
                Ok(SideInfo::ResumeTotals(_)) if !totals_allowed => {
                    events
                        .send(Ev::ProtocolError(
                            "ResumeTotals twice, or after a PlanItem".into(),
                        ))
                        .await;
                    std::future::pending::<()>().await;
                }
                Ok(SideInfo::ResumeTotals(t)) => {
                    totals_allowed = false;
                    use crate::session::{Event, Party};
                    if let Some(listed) = &t.listed {
                        bus.emit_listed(
                            Party::Local,
                            &crate::scan::ListStats::from_wire(listed),
                            t.listed_settled,
                        );
                    }
                    if let Some(placed) = t.placed_before {
                        bus.emit(Event::PlacedBefore(placed));
                    }
                }
                Err(m) => {
                    if P::is_request(&m) {
                        totals_allowed = false;
                    }
                    events.send(Ev::Ctrl(m)).await;
                }
            },
            // Nothing this side's role can receive: the other role's
            // frame, or no message at all.
            Ok(Some(None)) => {
                events
                    .send(Ev::ProtocolError(
                        "control stream: a frame with no message for this role".into(),
                    ))
                    .await;
                std::future::pending::<()>().await;
            }
            Ok(None) => {
                events.send(Ev::PeerEof).await;
                return true;
            }
            // Not a frame of ours (undecodable, or longer than any frame):
            // the peer broke the protocol, which no reconnect mends. Read
            // no further, but keep the stream, as for a listing frame above.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                events
                    .send(Ev::ProtocolError(format!("control stream: {e}")))
                    .await;
                std::future::pending::<()>().await;
            }
            Err(e) => {
                events
                    .send(Ev::PeerFailed(format!("control stream: {e}")))
                    .await;
                return false;
            }
        }
    }
}

/// irsync's own temporary files (`.irsync.<name>.part` / `.tmp`) never appear
/// in a listing, and a receiver refuses them in a peer's. Nor does anything
/// below a directory with such a name: listed without it, its entries would
/// have no parent, and the receiver would fail every one of them (#528).
pub(super) fn is_own_temp(path: &RelPath) -> bool {
    path.components().any(crate::fs::temp_name::is_temp_name)
}

/// Paths of regular files this side has listed, the only paths it will
/// send, with the walk's stat of each for the digest's quick check.
pub(super) type ListedFiles = Arc<Mutex<HashMap<RelPath, crate::hasher::Freshness>>>;

pub(super) struct ListingSpec {
    /// The `list` phase; it ends with the walk.
    pub phase: Phase,
    pub root: PathBuf,
    /// The directory `root` lies below, at `scope.prefix`: the export's
    /// directory on a daemon. The walk goes down from here without
    /// following a symlink (see [`walk_below`]).
    pub base: PathBuf,
    pub filters: Arc<FilterSet>,
    pub hasher: Arc<Hasher>,
    /// Maps listing paths to index keys for the cached-hash lookup.
    pub scope: IndexScope,
    /// Entries at or below this path are left out (a relative `--partial-dir`).
    pub skip: Option<RelPath>,
    /// `-H` (sender): later names of a multiply-linked regular file are
    /// listed as `HARDLINK`s to the first one.
    pub hard_links: bool,
    /// `-r`: list the whole tree; off, only the top-level entries, and
    /// directories among them only with `dirs` (`-d`).
    pub recursive: bool,
    pub dirs: bool,
    /// Where to report scan progress (the sender's walk only).
    pub bus: Option<super::EventBus>,
    /// Receiver: where to note regular files without a fresh index row.
    pub cold: Option<Arc<crate::warm::Cold>>,
    /// Where the walk is, for this side's heartbeats; the listing also sends
    /// one before its first entry and at every `Scanned`.
    pub busy: Option<Arc<super::Busy>>,
    /// Bumped per listed entry, so heartbeats go out while only this side walks.
    pub activity: Option<Arc<std::sync::atomic::AtomicU64>>,
    /// Times the walk.
    pub meter: Option<Arc<crate::telemetry::meter::Meter>>,
    /// A single-file session: list only the root and this one file (under
    /// its wire name), never walk the root.
    pub single: Option<SingleFile>,
    /// The kind of system each side runs on: every entry goes to the peer
    /// as `Families::entry_out` has it.
    pub families: super::family::Families,
    /// A dry run with `-c` (`RoleOpts::hash_listing`): every regular file
    /// is read as it is listed and goes out with its hash.
    pub hash_listing: bool,
    /// The sender's walk: links of a kind irsync does not copy (see
    /// `fs::meta::is_foreign_link`) are left out and counted in the
    /// summary. A receiver lists them, so `--delete` can remove them.
    pub source: bool,
    /// Test hook: extra entries to list right after an entry.
    #[cfg(feature = "test-hooks")]
    pub inject: Option<super::ListingHook>,
    /// Test hook: close this connection once the fault's count of listing
    /// frames is reached.
    #[cfg(feature = "test-hooks")]
    pub drop_after: Option<(Arc<super::PartsFault>, iroh::endpoint::Connection)>,
    /// Test hook: queue only this many listing frames, then none (no
    /// `ListingEnd` either), as a lister that stops short.
    #[cfg(feature = "test-hooks")]
    pub cut_after: Option<usize>,
}

/// Walks `spec.root` and streams the listing to the peer on `listing` (with
/// cached hashes only; nothing is read), then `ListingEnd`, and ends the
/// stream; heartbeats go to `out`. Each entry also goes to `local` (the
/// receiver's planner) and regular files are recorded in `listed`. A full
/// `listing` or `local` queue stalls the walk.
pub(super) fn spawn_listing<F: CtrlFrame, M: Send + 'static>(
    spec: ListingSpec,
    out: Out<F, M>,
    listing: ListingOut,
    local: Option<mpsc::Sender<Listed>>,
    listed: Option<ListedFiles>,
) -> JoinHandle<ScanSummary> {
    // A single file is listed on the listing thread itself: at most two
    // events, which the channel always has room for.
    let mut single = None;
    let (mut rx, summary) = match &spec.single {
        Some(s) => {
            let (tx, rx) = mpsc::channel(2);
            let (stx, srx) = tokio::sync::oneshot::channel();
            single = Some((s.clone(), tx, stx));
            (rx, srx)
        }
        None => walk_below(
            spec.base.clone(),
            spec.scope.prefix.clone(),
            spec.filters.clone(),
            WalkOpts {
                follow_root_symlink: true,
                threads: WALK_THREADS,
                max_depth: (!spec.recursive).then_some(1),
            },
            spec.meter.clone(),
        ),
    };
    if spec.hash_listing {
        rx = hash_ahead(rx, &spec);
    }
    // Waits on `listing` and `local` for the whole walk: a thread of its
    // own, not one of the blocking pool's (see `scan::spawn_thread`).
    crate::scan::spawn_thread("irsync-listing", move || {
        let _in_list = spec.phase.span().clone().entered();
        if let Some((s, tx, stx)) = single {
            let _ = stx.send(list_single(
                spec.root.clone(),
                &spec.base,
                &spec.scope.prefix,
                &s,
                &spec.filters,
                &tx,
            ));
        }
        let under_skip = |p: &RelPath| {
            spec.skip.as_ref().is_some_and(|s| {
                let (p, s) = (p.as_bytes(), s.as_bytes());
                p.starts_with(s) && (p.len() == s.len() || p[s.len()] == b'/')
            })
        };
        let mut count = 0u64;
        // Links of a kind irsync does not copy, left out.
        let mut foreign = 0u64;
        // Entries sent, injected ones included.
        let mut sent = 0u64;
        let mut stats = crate::scan::ListStats::default();
        let mut names = crate::fs::ids::IdNames::new();
        // `-H`: the first listed name of each (dev, inode) with nlink > 1.
        let mut first_names: HashMap<(u64, u64), Vec<u8>> = HashMap::new();
        let mut last_emit = std::time::Instant::now();
        // The directory last published to `spec.busy.walking`.
        let mut walking = RelPath::root();
        #[cfg(feature = "test-hooks")]
        let queued = std::cell::Cell::new(0usize);
        let send = |frame: Frame| {
            #[cfg(feature = "test-hooks")]
            if let Some(n) = spec.cut_after {
                if queued.get() >= n {
                    return;
                }
                queued.set(queued.get() + 1);
            }
            listing.send_blocking(frame);
            #[cfg(feature = "test-hooks")]
            if let Some((fault, conn)) = &spec.drop_after {
                if fault.queued() {
                    tracing::warn!("fault injection: dropping the connection mid-listing");
                    conn.close(99u32.into(), b"fault");
                }
            }
        };
        if let Some(busy) = &spec.busy {
            *busy.walking.lock().unwrap_or_else(|e| e.into_inner()) = Some(walking.clone());
            out.send(F::heartbeat(busy.heartbeat()));
        }
        // The walk's files are looked up in shared read transactions,
        // ended before each wait for the walk.
        let mut lookups = spec.hasher.cached_lookups();
        loop {
            let ev = match rx.try_recv() {
                Ok(ev) => ev,
                Err(mpsc::error::TryRecvError::Empty) => {
                    lookups.pause();
                    match rx.blocking_recv() {
                        Some(ev) => ev,
                        None => break,
                    }
                }
                Err(mpsc::error::TryRecvError::Disconnected) => break,
            };
            let item = match ev {
                ScanEvent::Entry(item) => item,
                ScanEvent::Gap { path, message } => {
                    send(Frame::Error(PathError {
                        path: path.as_bytes().to_vec(),
                        message,
                    }));
                    if let Some(tx) = &local {
                        let _ = tx.blocking_send(Listed::Gap(path));
                    }
                    if let Some(a) = &spec.activity {
                        a.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    continue;
                }
            };
            if is_own_temp(&item.path) || under_skip(&item.path) {
                continue;
            }
            if spec.source
                && !item.path.as_bytes().is_empty()
                && crate::fs::meta::is_foreign_link(&item.entry)
            {
                tracing::info!(path = ?item.path, "skipping a link of a kind irsync does not copy");
                foreign += 1;
                continue;
            }
            if !spec.recursive
                && !spec.dirs
                && item.entry.kind() == Kind::Directory
                && !item.path.as_bytes().is_empty()
            {
                tracing::info!(path = ?item.path, "skipping directory (no -r)");
                continue;
            }
            let ScanItem {
                path, mut entry, ..
            } = item.clone();
            names.attach(&mut entry);
            if spec.hard_links && entry.kind() == Kind::Regular && entry.nlink > 1 {
                match first_names.entry((entry.dev, entry.inode)) {
                    std::collections::hash_map::Entry::Occupied(first) => {
                        // Transferred once, under the first name; never requested here.
                        entry.kind = Kind::Hardlink as i32;
                        entry.whole_hash = None;
                        entry.link_target = first.get().clone();
                    }
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(entry.path.clone());
                    }
                }
            }
            let digest = if entry.kind() == Kind::Regular {
                // The index knows a single file by this side's name.
                let local_path = match &spec.single {
                    Some(s) => s.local_of(&item.path),
                    None => &item.path,
                };
                let keyed = ScanItem {
                    path: spec.scope.key(local_path),
                    ..item.clone()
                };
                let d = match lookups.cached(&keyed) {
                    Ok(d) => d,
                    Err(e) => {
                        tracing::warn!(?path, error = %e, "index lookup failed");
                        None
                    }
                };
                // Read by `hash_ahead`, for a dry run with `-c`.
                let d = d.or_else(|| listed_digest(&entry));
                if d.is_none() {
                    if let Some(cold) = &spec.cold {
                        cold.record(entry.size, keyed.path);
                    }
                }
                d
            } else {
                None
            };
            if let Some(d) = &digest {
                entry.whole_hash = Some(Hash {
                    bytes: d.hash.to_vec(),
                });
            }
            let due = (spec.bus.is_some() || spec.busy.is_some())
                && ((count + 1).is_multiple_of(1000)
                    || last_emit.elapsed() >= std::time::Duration::from_millis(250));
            let at = due.then(|| path.parent());
            if let Some(busy) = &spec.busy {
                let dir = path.parent();
                if dir != walking {
                    walking = dir;
                    *busy.walking.lock().unwrap_or_else(|e| e.into_inner()) = Some(walking.clone());
                }
            }
            if entry.kind() == Kind::Regular {
                if let Some(l) = &listed {
                    l.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(path, crate::hasher::freshness_of(&item));
                }
            }
            let mut out_entry = entry.clone();
            spec.families.entry_out(&mut out_entry);
            send(Frame::Entry(wire_entry(out_entry)));
            sent += 1;
            #[cfg(feature = "test-hooks")]
            if let Some(inject) = &spec.inject {
                for e in inject(&entry) {
                    send(Frame::Entry(wire_entry(e)));
                    sent += 1;
                }
            }
            stats.count(&entry);
            if let Some(tx) = &local {
                let _ = tx.blocking_send(Listed::View(PathView { entry, digest }));
            }
            count += 1;
            if let Some(a) = &spec.activity {
                a.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if let Some(at) = at {
                last_emit = std::time::Instant::now();
                if let Some(busy) = &spec.busy {
                    out.send(F::heartbeat(busy.heartbeat()));
                }
                if let Some(b) = &spec.bus {
                    b.emit(super::Event::Scanned {
                        party: super::Party::Local,
                        entries: count,
                        bytes: stats.total_size,
                        at: Some(at),
                    });
                }
            }
        }
        let mut summary = summary.blocking_recv().unwrap_or_else(|_| ScanSummary {
            incomplete: true,
            ..ScanSummary::default()
        });
        stats.foreign_links = foreign;
        summary.listed = stats;
        if let Some(b) = &spec.bus {
            b.emit(crate::session::Event::Total {
                party: crate::session::Party::Local,
                files: stats.reg,
                bytes: stats.total_size,
            });
        }
        for (p, e) in &summary.errors {
            tracing::warn!(path = ?p, error = %e, "walk error");
        }
        if let Some(busy) = &spec.busy {
            *busy.walking.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        send(Frame::End(ListingEnd {
            incomplete: summary.incomplete,
            count: sent,
            foreign_links: foreign,
        }));
        listing.finish();
        summary
    })
}

/// How many listed files [`hash_ahead`] reads at once, at most; the
/// hasher's own limits apply too.
const HASH_AHEAD: usize = super::HASH_WORKERS;

/// The walk's events as they come, each regular file with the hash of its
/// contents in `whole_hash`: read by `spec.hasher`, several at once, and
/// passed on in the walk's order. A file that cannot be read goes on
/// without a hash, so the planner sees it as changed.
fn hash_ahead(mut rx: mpsc::Receiver<ScanEvent>, spec: &ListingSpec) -> mpsc::Receiver<ScanEvent> {
    use futures_util::StreamExt;
    let (tx, out) = mpsc::channel(HASH_AHEAD);
    let (hasher, scope, single) = (spec.hasher.clone(), spec.scope.clone(), spec.single.clone());
    let events = futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx));
    let hashed = events
        .map(move |ev| {
            let (hasher, scope, single) = (hasher.clone(), scope.clone(), single.clone());
            async move {
                let ScanEvent::Entry(mut item) = ev else {
                    return ev;
                };
                if item.entry.kind() != Kind::Regular {
                    return ScanEvent::Entry(item);
                }
                // The index knows a single file by this side's name.
                let local_path = match &single {
                    Some(s) => s.local_of(&item.path),
                    None => &item.path,
                };
                let keyed = ScanItem {
                    path: scope.key(local_path),
                    ..item.clone()
                };
                match hasher.digest(&keyed).await {
                    Ok(h) => {
                        item.entry.whole_hash = Some(Hash {
                            bytes: h.digest.hash.to_vec(),
                        });
                    }
                    Err(e) => {
                        tracing::warn!(path = ?item.path, error = %e, "could not read to compare");
                    }
                }
                ScanEvent::Entry(item)
            }
        })
        .buffered(HASH_AHEAD);
    tokio::spawn(async move {
        let mut hashed = std::pin::pin!(hashed);
        while let Some(ev) = hashed.next().await {
            if tx.send(ev).await.is_err() {
                break;
            }
        }
    });
    out
}

/// The digest `hash_ahead` put in a listed regular file's `whole_hash`
/// (hash only, no chunk list: all the planner compares).
fn listed_digest(entry: &FileEntry) -> Option<FileDigest> {
    let hash: [u8; 32] = entry.whole_hash.as_ref()?.bytes.clone().try_into().ok()?;
    Some(FileDigest {
        size: entry.size,
        hash,
        chunks: Vec::new(),
    })
}

/// The listing of a single-file session, sent on `tx` (which has room for
/// both events): the root, then the file `local` under its `wire` name when
/// `filters` admit it. A missing file lists nothing; a file that cannot be
/// stat'ed is a gap. As a walk does, a root that is a symlink to a
/// directory is listed as that directory.
///
/// A root at `prefix` below `base` (a session below an export's directory)
/// is looked at from `base` with no symlink followed, as the walk does: a
/// directory on the way that was swapped for a symlink is a gap.
fn list_single(
    mut root: PathBuf,
    base: &std::path::Path,
    prefix: &RelPath,
    single: &SingleFile,
    filters: &FilterSet,
    tx: &mpsc::Sender<ScanEvent>,
) -> ScanSummary {
    use crate::fs::meta::{lstat_at, lstat_entry_with_ctime};
    let anchored = !prefix.as_bytes().is_empty();
    // Looked at as written (see `native_path`).
    if let Ok(native) = crate::platform::native_path(&root) {
        root = native.into_owned();
    }
    let mut sum = ScanSummary::default();
    let gap = |sum: &mut ScanSummary, path: RelPath, message: String| {
        sum.incomplete = true;
        sum.errors.push((path.clone(), message.clone()));
        let _ = tx.try_send(ScanEvent::Gap { path, message });
    };
    if !anchored && std::fs::metadata(&root).is_ok_and(|m| m.is_dir()) {
        if let Ok(real) = std::fs::canonicalize(&root) {
            root = real;
        }
    }
    let lstat = |rel: &RelPath| -> io::Result<(FileEntry, (i64, u32))> {
        if !anchored {
            return lstat_entry_with_ctime(&root, rel);
        }
        let (dir, name) =
            crate::fs::safe::open_parent_beneath(base, &super::record::join_rel(prefix, rel))?;
        lstat_at(&dir, &name, rel)
    };
    match lstat(&RelPath::root()) {
        Ok((entry, ctime)) => {
            // As in a walk: a root below a prefix that is not a directory
            // (a symlink put there meanwhile, a file) is listed as what it
            // is, and has nothing below it.
            let walkable = !anchored || entry.kind() == Kind::Directory;
            sum.entries += 1;
            let _ = tx.try_send(ScanEvent::Entry(ScanItem {
                path: RelPath::root(),
                entry,
                ctime,
            }));
            if !walkable {
                return sum;
            }
        }
        Err(e) => {
            gap(&mut sum, RelPath::root(), e.to_string());
            return sum;
        }
    }
    match lstat(&single.local) {
        Ok((mut entry, ctime)) => {
            let is_dir = entry.kind() == Kind::Directory;
            if filters.matches(&single.local, is_dir) == Verdict::Exclude {
                return sum;
            }
            entry.path = single.wire.as_bytes().to_vec();
            sum.entries += 1;
            let _ = tx.try_send(ScanEvent::Entry(ScanItem {
                path: single.wire.clone(),
                entry,
                ctime,
            }));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => gap(&mut sum, single.wire.clone(), e.to_string()),
    }
    sum
}

/// Deletes session `id`'s row: the session finished. A failure is logged
/// here; it is returned for the caller that wants to tell it on.
pub(super) async fn forget_session(index: IndexHandle, id: [u8; 16]) -> io::Result<()> {
    let res = tokio::task::spawn_blocking(move || {
        index
            .lock()
            .map_err(|_| io::Error::other("index poisoned"))?
            .delete_session(&id)
            .map_err(io::Error::other)
    })
    .await
    .map_err(io::Error::other)
    .and_then(|r| r);
    if let Err(e) = &res {
        tracing::warn!(error = %e, "removing the finished session failed");
    }
    res.map(|_| ())
}

/// Keeps the session row in the index current, writing at most every 2 s.
/// A resumed session continues from its stored record; a finished session's
/// row is deleted, so the next run with the same key starts fresh.
pub(super) struct Persister {
    index: IndexHandle,
    rec: SessionRecord,
    /// Bytes counted by earlier connections of this session.
    base_bytes: u64,
    /// Items earlier connections of this session created.
    base_created: u64,
    /// Position of each file id in `rec.plan.entries`.
    planned: HashMap<u64, usize>,
    done: HashSet<u64>,
    /// Position of each path in `rec.progress.placed`.
    placed_at: HashMap<Vec<u8>, usize>,
    /// Plan entries added or replaced since the last save, by position.
    changed: BTreeSet<usize>,
    /// The next save writes every plan entry, not only `changed`.
    whole: bool,
    dirty: bool,
    last: Instant,
    /// The daemon's side of the session (see [`Self::finish`]).
    daemon: bool,
    /// Receiver: where the created and transferred counts go as they grow,
    /// for the metrics (see [`Self::report_created`]).
    busy: Option<Arc<super::Busy>>,
}

impl Persister {
    /// Continues the session's stored record (if any) and writes the row right away.
    pub async fn start(ctx: &Ctx) -> Persister {
        let now = crate::index::now_secs();
        let mut rec = ctx.record.clone().unwrap_or_else(|| SessionRecord {
            id: ctx.session_id,
            key: ctx.key.clone(),
            plan: SessionPlan::default(),
            progress: SessionProgress::default(),
            created_at: now,
            updated_at: now,
        });
        rec.id = ctx.session_id;
        rec.key = ctx.key.clone();
        if let Some(owner) = &ctx.owner {
            rec.plan.owner = owner.as_bytes().to_vec();
        }
        let planned = rec
            .plan
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.file_id, i))
            .collect();
        let done = rec.progress.done_file_ids.iter().copied().collect();
        let placed_at = rec
            .progress
            .placed
            .iter()
            .enumerate()
            .map(|(i, p)| (p.path.clone(), i))
            .collect();
        let mut p = Persister {
            index: ctx.index().clone(),
            base_bytes: rec.progress.bytes_transferred,
            base_created: rec.progress.created,
            rec,
            planned,
            done,
            placed_at,
            changed: BTreeSet::new(),
            whole: true,
            dirty: true,
            daemon: ctx.owner.is_some(),
            last: Instant::now(),
            busy: None,
        };
        p.flush().await;
        p
    }

    /// The plan as stored when this connection started (plus what was added since).
    pub(crate) fn stored_plan(&self) -> &SessionPlan {
        &self.rec.plan
    }

    pub(crate) fn is_done(&self, file_id: u64) -> bool {
        self.done.contains(&file_id)
    }

    /// Records a planned file (replacing an earlier entry with the same id).
    pub fn plan(&mut self, e: PlanEntry) {
        let i = match self.planned.get(&e.file_id) {
            Some(&i) => {
                self.rec.plan.entries[i] = e;
                i
            }
            None => {
                let i = self.rec.plan.entries.len();
                self.planned.insert(e.file_id, i);
                self.rec.plan.entries.push(e);
                i
            }
        };
        self.changed.insert(i);
        self.dirty = true;
    }

    /// Marks the plan complete (receiver), with what a resumed session needs
    /// to finish without the listing exchange.
    pub fn complete(
        &mut self,
        dirs: Vec<FileEntry>,
        errors: Vec<PathError>,
        (skipped, skipped_before): (u64, u64),
        (peer_listing_incomplete, peer_gaps): (bool, Vec<PathError>),
        listed: &crate::scan::ListStats,
        created: u64,
    ) {
        let p = &mut self.rec.plan;
        p.plan_complete = true;
        p.dirs = dirs;
        p.errors = errors;
        p.skipped = skipped;
        p.skipped_before = skipped_before;
        p.peer_listing_incomplete = peer_listing_incomplete;
        p.peer_gaps = peer_gaps;
        p.listed = Some(listed.to_wire());
        p.created = created;
        self.dirty = true;
    }

    /// The created count changed after the plan was complete (a file
    /// planned again).
    pub fn created(&mut self, created: u64) {
        if self.rec.plan.created != created {
            self.rec.plan.created = created;
            self.dirty = true;
        }
    }

    /// Deletions made by every connection of this session so far.
    pub fn deleted(&self) -> u64 {
        self.rec.progress.deleted_count
    }

    pub(crate) fn add_deleted(&mut self, n: u64) {
        if n > 0 {
            self.rec.progress.deleted_count += n;
            self.dirty = true;
        }
    }

    /// Receiver, `-H`: the stat a placed file was hashed under, for the
    /// link check (see `PlacedStat`); a path placed again replaces it.
    pub fn placed(&mut self, path: &RelPath, stat: SourceStat) {
        let placed = &mut self.rec.progress.placed;
        match self.placed_at.get(path.as_bytes()) {
            Some(&i) => placed[i].stat = Some(stat),
            None => {
                self.placed_at
                    .insert(path.as_bytes().to_vec(), placed.len());
                placed.push(PlacedStat {
                    path: path.as_bytes().to_vec(),
                    stat: Some(stat),
                });
            }
        }
        self.dirty = true;
    }

    /// What [`Persister::placed`] recorded, this connection and earlier ones.
    pub(crate) fn placed_stats(&self) -> &[PlacedStat] {
        &self.rec.progress.placed
    }

    /// A planned file was placed: if the destination did not have it,
    /// the session created it.
    pub fn done(&mut self, file_id: u64) {
        if self.done.insert(file_id) {
            self.rec.progress.done_file_ids.push(file_id);
            let i = self.planned.get(&file_id);
            if i.is_some_and(|&i| self.rec.plan.entries[i].created) {
                self.rec.progress.created += 1;
                self.note_counts();
            }
            self.dirty = true;
        }
    }

    /// A planned file is done with but was not placed (a hard link sent
    /// again as a file of its own): it created nothing.
    pub fn withdrawn(&mut self, file_id: u64) {
        if self.done.insert(file_id) {
            self.rec.progress.done_file_ids.push(file_id);
            self.dirty = true;
        }
    }

    /// A planned file was transferred and placed (not left in place).
    pub fn transferred(&mut self) {
        self.rec.progress.transferred += 1;
        self.note_counts();
        self.dirty = true;
    }

    /// The planner made an item the destination did not have (a
    /// directory, a link or a special file).
    pub fn made(&mut self) {
        self.rec.progress.created += 1;
        self.note_counts();
        self.dirty = true;
    }

    /// Receiver: from now on, the session's created and transferred counts,
    /// earlier connections' included, go to `busy` as they grow, for the
    /// metrics (`session::counts`).
    pub fn report_created(&mut self, busy: Arc<super::Busy>) {
        self.busy = Some(busy);
        self.note_counts();
    }

    fn note_counts(&self) {
        if let Some(b) = &self.busy {
            b.counts.created(self.rec.progress.created);
            b.counts.transferred(self.rec.progress.transferred);
        }
    }

    /// What earlier connections of this session created: a connection that
    /// plans again finds those items there, and starts its count from this.
    pub fn created_before(&self) -> u64 {
        self.base_created
    }

    /// This connection's byte count so far.
    pub fn bytes(&mut self, conn_total: u64) {
        let total = self.base_bytes + conn_total;
        if self.rec.progress.bytes_transferred != total {
            self.rec.progress.bytes_transferred = total;
            self.dirty = true;
        }
    }

    /// The session finished: its row is no longer needed. A client deletes
    /// it now. The daemon saves it and keeps it until the client has
    /// ended its control stream or closed the connection cleanly, having
    /// read `SessionDone` (see `engine::drive_role`): a client that lost the connection before
    /// then resumes the finished session, rather than being told
    /// `BAD_SESSION` and running a fresh one (#819).
    pub async fn finish(&mut self) {
        if self.daemon {
            self.flush().await;
            return;
        }
        let _ = forget_session(self.index.clone(), self.rec.id).await;
        self.dirty = false;
    }

    pub(crate) async fn maybe_flush(&mut self) {
        if self.dirty && self.last.elapsed() >= PERSIST_EVERY {
            self.flush().await;
        }
    }

    /// Writes the session. Each save writes the progress and the rest of the
    /// plan, but of the plan's entries only those added or replaced since
    /// the last one; the first, and any after a failed one, writes them all.
    pub async fn flush(&mut self) {
        self.rec.updated_at = crate::index::now_secs();
        loop {
            let whole = self.whole;
            let row = if whole {
                self.rec.to_row()
            } else {
                self.rec.to_row_with(&self.changed)
            };
            let index = self.index.clone();
            let res = tokio::task::spawn_blocking(move || {
                let mut ix = index
                    .lock()
                    .map_err(|_| io::Error::other("index poisoned"))?;
                if whole {
                    ix.save_session(&row).map(Updated::Saved)
                } else {
                    ix.update_session(&row)
                }
                .map_err(io::Error::other)
            })
            .await
            .map_err(io::Error::other)
            .and_then(|r| r);
            match res {
                Ok(Updated::Saved(evicted)) => {
                    if let Some(evicted) = evicted {
                        tracing::info!(evicted = ?hex(&evicted), "replaced older session with the same key");
                    }
                    self.whole = false;
                }
                // The row went since the last save (replaced, or cleaned
                // up): the entries written before went with it.
                Ok(Updated::Missing) => {
                    self.whole = true;
                    continue;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "persisting session failed");
                    self.whole = true;
                }
            }
            break;
        }
        self.changed.clear();
        self.dirty = false;
        self.last = Instant::now();
    }
}

/// A walk's problems as per-path errors; an incomplete listing always counts.
pub(super) fn walk_errors(s: &ScanSummary) -> Vec<(RelPath, String)> {
    let mut v: Vec<(RelPath, String)> = s
        .errors
        .iter()
        .map(|(p, e)| (p.clone(), format!("walk: {e}")))
        .collect();
    if s.incomplete && v.is_empty() {
        v.push((RelPath::root(), "listing incomplete".into()));
    }
    v
}

/// At most this many per-path errors travel in `SessionDone`.
pub(super) const MAX_DONE_ERRORS: usize = 1000;

/// Errors for `SessionDone`: the first [`MAX_DONE_ERRORS`], then one line
/// counting the rest, so the frame stays far below the frame limit.
pub(super) fn capped_errors(errors: &[(RelPath, String)]) -> Vec<PathError> {
    let mut v: Vec<PathError> = errors
        .iter()
        .take(MAX_DONE_ERRORS)
        .map(|(p, m)| PathError {
            path: p.as_bytes().to_vec(),
            message: m.clone(),
        })
        .collect();
    if errors.len() > MAX_DONE_ERRORS {
        v.push(PathError {
            path: Vec::new(),
            message: format!("and {} more errors", errors.len() - MAX_DONE_ERRORS),
        });
    }
    v
}

/// `e` as it goes on the wire: without the device and inode, which are
/// this side's own and which the peer never reads.
pub(super) fn wire_entry(mut e: FileEntry) -> FileEntry {
    e.dev = 0;
    e.inode = 0;
    e
}

pub(super) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file_id: u64, path: &str) -> PlanEntry {
        PlanEntry {
            file_id,
            path: path.as_bytes().to_vec(),
            ..PlanEntry::default()
        }
    }

    /// The session as the index holds it now.
    fn stored(p: &Persister) -> SessionRecord {
        let row = p
            .index
            .lock()
            .unwrap()
            .load_session_by_id(&p.rec.id)
            .unwrap()
            .expect("a stored session");
        SessionRecord::from_row(&row).unwrap()
    }

    /// The created count: a planned file counts once placed, and only if
    /// the destination did not have it; a withdrawn one never; an item the
    /// planner made at once.
    #[tokio::test]
    async fn counts_what_the_session_created() {
        let t = super::super::engine::test_ctx().await;
        let mut p = Persister::start(&t.ctx).await;
        let new = |id, path| PlanEntry {
            created: true,
            ..entry(id, path)
        };
        p.plan(new(1, "a"));
        p.plan(entry(2, "b"));
        p.plan(new(3, "c"));
        p.done(1);
        p.done(1);
        p.done(2);
        p.withdrawn(3);
        p.made();
        assert_eq!(p.rec.progress.created, 2);
        assert_eq!(p.created_before(), 0);
        p.flush().await;
        assert_eq!(stored(&p).progress.created, 2);
    }

    /// Entries added and replaced over several saves read back as the
    /// session holds them.
    #[tokio::test]
    async fn saves_in_rounds_read_back_as_the_whole_record() {
        let t = super::super::engine::test_ctx().await;
        let mut p = Persister::start(&t.ctx).await;
        p.plan(entry(1, "a"));
        p.plan(entry(2, "b"));
        p.flush().await;
        assert_eq!(stored(&p), p.rec);
        p.plan(PlanEntry {
            append_from: 5,
            ..entry(1, "a")
        });
        p.plan(entry(3, "c"));
        p.done(2);
        p.flush().await;
        assert_eq!(p.rec.plan.entries.len(), 3);
        assert_eq!(stored(&p), p.rec);
    }

    /// A session whose row went (replaced, or cleaned up) is saved whole
    /// again, not as the entries added since.
    #[tokio::test]
    async fn a_session_removed_between_saves_is_saved_whole_again() {
        let t = super::super::engine::test_ctx().await;
        let mut p = Persister::start(&t.ctx).await;
        p.plan(entry(1, "a"));
        p.plan(entry(2, "b"));
        p.flush().await;
        p.index.lock().unwrap().delete_session(&p.rec.id).unwrap();
        p.plan(entry(3, "c"));
        p.flush().await;
        assert_eq!(stored(&p), p.rec);
    }

    /// What the control reader makes of `bytes`: its first peer event.
    async fn first_event(bytes: &'static [u8]) -> SenderEv {
        let (tx, mut rx) = PeerTx::channel(&super::super::SideHooks::default());
        let reader = tokio::spawn(read_control::<ReceiverFrame, _>(
            bytes,
            tx,
            Arc::default(),
            super::super::EventBus::default(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
            StreamTap::off(),
        ));
        let ev = rx.recv().await.expect("an event");
        reader.abort();
        ev
    }

    /// `SessionDone` is the last frame of a control stream. The heartbeat
    /// task and the walk run beside the role and may still have a
    /// `Heartbeat` to send; the peer stops reading at `SessionDone`, so it
    /// is dropped, and so is a paced frame, whose bytes go back to the
    /// budget.
    #[tokio::test]
    async fn nothing_is_queued_after_session_done() {
        use receiver_frame::Msg;
        let (tx, mut rx) = mpsc::unbounded_channel::<Option<Queued<ReceiverFrame>>>();
        let (events, _events_rx) = mpsc::unbounded_channel();
        let out: ReceiverOut = Out {
            tx,
            budget: Arc::new(ByteBudget::new(OUT_BUDGET)),
            backlog: Arc::new(Backlog::new(usize::MAX)),
            events,
            done: Arc::default(),
            #[cfg(feature = "test-hooks")]
            peak: None,
        };
        let heartbeat = || Msg::Heartbeat(irsync_proto::v1::Heartbeat::default());
        out.send(heartbeat());
        out.send(Msg::Done(irsync_proto::v1::SessionDone::default()));
        let queued = out.backlog.bytes();
        out.send(heartbeat());
        out.clone().send_paced(heartbeat()).await;
        out.finish();

        let mut msgs = Vec::new();
        while let Some(Some(q)) = rx.recv().await {
            msgs.push(q.frame.msg.clone().unwrap());
        }
        assert!(
            matches!(msgs[..], [Msg::Heartbeat(_), Msg::Done(_)]),
            "{msgs:?}"
        );
        assert_eq!(
            out.backlog.bytes(),
            queued,
            "a dropped frame is not counted"
        );
        assert_eq!(
            out.budget.held(),
            0,
            "a dropped paced frame gives its bytes back"
        );
    }

    /// Bytes that are not a frame of ours break the protocol; they are not
    /// a failed stream, which a client would retry.
    #[tokio::test]
    async fn an_undecodable_control_frame_is_a_protocol_error() {
        // Field 1 with wire type 7, which does not exist.
        for bytes in [&[0u8, 0, 0, 1, 0x0f][..], &[0xff, 0xff, 0xff, 0xff][..]] {
            match first_event(bytes).await {
                Ev::ProtocolError(e) => assert!(e.contains("control stream"), "{e}"),
                Ev::PeerFailed(e) => panic!("a transport error: {e}"),
                _ => panic!("another event"),
            }
        }
    }

    /// A large frame still arriving is progress: the idle watchdog must not
    /// see a peer as silent while its `SessionDone` crosses a slow link.
    #[tokio::test]
    async fn bytes_of_an_unfinished_frame_count_as_activity() {
        use tokio::io::AsyncWriteExt;
        let (mut w, r) = tokio::io::duplex(1 << 16);
        let (tx, _rx) = PeerTx::channel(&super::super::SideHooks::default());
        let activity: Arc<std::sync::atomic::AtomicU64> = Arc::default();
        let reader = tokio::spawn(read_control::<ReceiverFrame, _>(
            r,
            tx,
            Arc::default(),
            super::super::EventBus::default(),
            activity.clone(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
            StreamTap::off(),
        ));
        // The length prefix of a 400 KB frame and the first part of its body.
        let mut prefix = Vec::new();
        crate::net::frame::encode_prefix(400_000, &mut prefix);
        w.write_all(&prefix).await.unwrap();
        w.write_all(&[0u8; 1000]).await.unwrap();
        let moved = async {
            while activity.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        let seen = tokio::time::timeout(std::time::Duration::from_secs(2), moved).await;
        reader.abort();
        assert!(seen.is_ok(), "no activity while a frame was arriving");
    }

    /// A receiver's heartbeat that reports data taken in on this
    /// connection is progress for the sender; one that does not is not.
    #[tokio::test]
    async fn a_heartbeat_with_received_bytes_counts_as_progress() {
        use irsync_proto::v1::Heartbeat;
        for (received_bytes, expected) in [(0, false), (4096, true)] {
            let (mut w, r) = tokio::io::duplex(1 << 16);
            let (tx, _rx) = PeerTx::channel(&super::super::SideHooks::default());
            let progress: Arc<std::sync::atomic::AtomicBool> = Arc::default();
            let reader = tokio::spawn(read_control::<ReceiverFrame, _>(
                r,
                tx,
                Arc::default(),
                super::super::EventBus::default(),
                Arc::default(),
                progress.clone(),
                Arc::default(),
                Arc::default(),
                StreamTap::off(),
            ));
            let hb = ReceiverFrame {
                msg: Some(receiver_frame::Msg::Heartbeat(Heartbeat {
                    received_bytes,
                    ..Heartbeat::default()
                })),
            };
            crate::net::frame::write_msg(&mut w, &hb).await.unwrap();
            // The reader ends at the end of the stream, after the heartbeat.
            drop(w);
            reader.await.unwrap();
            assert_eq!(
                progress.load(std::sync::atomic::Ordering::Relaxed),
                expected,
                "received_bytes {received_bytes}"
            );
        }
    }

    /// A receiver's heartbeat tells the sender the session's counts for the
    /// metrics, which the sender adds when its connection ends, also when the
    /// session fails (#1203). They never go back, and a heartbeat without
    /// them changes nothing.
    #[tokio::test]
    async fn a_heartbeat_carries_the_session_counts() {
        use super::super::counts::Counts;
        use irsync_proto::v1::Heartbeat;
        let (mut w, r) = tokio::io::duplex(1 << 16);
        let (tx, _rx) = PeerTx::channel(&super::super::SideHooks::default());
        let tally: Arc<super::super::engine::Tally> = Arc::default();
        let reader = tokio::spawn(read_control::<ReceiverFrame, _>(
            r,
            tx,
            Arc::default(),
            super::super::EventBus::default(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
            tally.clone(),
            StreamTap::off(),
        ));
        let at = |reg, skipped, created| {
            let listed = crate::scan::ListStats {
                reg,
                ..Default::default()
            };
            Counts::new(&listed, skipped, created)
        };
        for counts in [Some(at(5, 2, 0)), Some(at(9, 1, 3)), None] {
            let hb = ReceiverFrame {
                msg: Some(receiver_frame::Msg::Heartbeat(Heartbeat {
                    counts: counts.map(Counts::to_wire),
                    ..Heartbeat::default()
                })),
            };
            crate::net::frame::write_msg(&mut w, &hb).await.unwrap();
        }
        drop(w);
        reader.await.unwrap();
        assert_eq!(tally.peer_counts.get(), at(9, 2, 3));
    }

    /// A receiver's heartbeat tells the sender what it deleted on this
    /// connection: the sender's count for its metrics should the session
    /// fail (#1202). It never goes back, and a heartbeat without it changes
    /// nothing.
    #[tokio::test]
    async fn a_heartbeat_carries_the_deletions_of_this_connection() {
        use irsync_proto::v1::Heartbeat;
        let (mut w, r) = tokio::io::duplex(1 << 16);
        let (tx, _rx) = PeerTx::channel(&super::super::SideHooks::default());
        let tally: Arc<super::super::engine::Tally> = Arc::default();
        let reader = tokio::spawn(read_control::<ReceiverFrame, _>(
            r,
            tx,
            Arc::default(),
            super::super::EventBus::default(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
            tally.clone(),
            StreamTap::off(),
        ));
        for deleted_here in [3, 7, 0] {
            let hb = ReceiverFrame {
                msg: Some(receiver_frame::Msg::Heartbeat(Heartbeat {
                    // The whole session's count is not this connection's.
                    deleted_count: 100,
                    deleted_here,
                    ..Heartbeat::default()
                })),
            };
            crate::net::frame::write_msg(&mut w, &hb).await.unwrap();
        }
        drop(w);
        reader.await.unwrap();
        assert_eq!(tally.deleted.load(std::sync::atomic::Ordering::Relaxed), 7);
    }

    #[test]
    fn session_done_errors_are_capped() {
        let errs = |n: usize| -> Vec<(RelPath, String)> {
            (0..n)
                .map(|i| {
                    (
                        RelPath::new(format!("f{i}").as_bytes()).unwrap(),
                        "x".into(),
                    )
                })
                .collect()
        };
        assert_eq!(capped_errors(&errs(3)).len(), 3);
        assert_eq!(capped_errors(&errs(MAX_DONE_ERRORS)).len(), MAX_DONE_ERRORS);
        let v = capped_errors(&errs(MAX_DONE_ERRORS + 42));
        assert_eq!(v.len(), MAX_DONE_ERRORS + 1);
        let last = v.last().unwrap();
        assert!(last.path.is_empty());
        assert_eq!(last.message, "and 42 more errors");
    }

    /// The listing of a single file below an export's directory looks at
    /// nothing through a symlink put where the session root was.
    #[test]
    fn a_single_file_is_not_listed_through_a_swapped_directory() {
        let export = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(export.path().join("d")).unwrap();
        std::fs::write(export.path().join("d/f"), b"in").unwrap();
        std::fs::write(outside.path().join("f"), b"outside").unwrap();
        let rel = |s: &str| RelPath::new(s.as_bytes()).unwrap();
        let single = SingleFile {
            wire: rel("f"),
            local: rel("f"),
        };
        let filters = FilterSet::new(vec![]);
        let list = || {
            let (tx, mut rx) = mpsc::channel(2);
            let sum = list_single(
                export.path().join("d"),
                export.path(),
                &rel("d"),
                &single,
                &filters,
                &tx,
            );
            drop(tx);
            let mut got = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                if let ScanEvent::Entry(item) = ev {
                    got.push((item.path, item.entry.kind(), item.entry.size));
                }
            }
            (sum, got)
        };
        let (sum, got) = list();
        assert!(!sum.incomplete);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, RelPath::root());
        assert_eq!(got[0].1, Kind::Directory);
        assert_eq!(got[1], (rel("f"), Kind::Regular, 2));

        std::fs::remove_dir_all(export.path().join("d")).unwrap();
        crate::platform::testutil::symlink(outside.path(), &export.path().join("d")).unwrap();
        // The link is listed as a link; the file behind it is not looked at.
        let (_, got) = list();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((&got[0].0, got[0].1), (&RelPath::root(), Kind::Symlink));
    }
}
