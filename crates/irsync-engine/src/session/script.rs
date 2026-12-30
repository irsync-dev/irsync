//! Scripted peers (ADR-0050): a real role, started as `run_role` starts
//! it, against a peer whose every frame and data stream the test chooses.
//!
//! The two ends meet on netsim's in-memory network, on tokio's paused
//! clock: nothing waits on the operating system's network, so the clock
//! only moves from one timer to the next, and long timers take no real
//! time. The clock still moves on while the role's disk work runs on
//! blocking threads, so the rig's own waits count real time ([`within`]).

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use iroh::endpoint::{Connection, RecvStream, SendStream};
use irsync_proto::chunk::FileDigest;
use irsync_proto::v1::{
    file_ack::Status, link_changed, listing_frame::Frame, plan_item::Action, receiver_frame,
    sender_frame, CheckLink, CheckLinksEnd, DataChunk, DataStreamHeader, FileAck, FileEntry,
    LinkChanged, LinksChecked, ListRoom, ListingEnd, ListingFrame, ListingStreamHeader, MayPlace,
    NeedChunks, PlaceVerdict, PlanItem, ReceiverFrame, Recheck, RecheckChanged, RecheckDone,
    SenderFrame, SessionDone, SourceStat,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::engine::{run_role, test_ctx_with, RoleOpts, TestCtx, TestNet};
use super::parts::{self, ListStat};
use super::{listing_stream, EventLog, FailHook, HoldHook, Outcome, SideHooks, Step};
use crate::fs::paths::RelPath;
use crate::net::frame::{read_msg, write_msg};
use crate::net::tap::StreamTap;
use crate::side::Side;

/// How long, in real time, the rig waits for anything.
pub(super) const WAIT: Duration = Duration::from_secs(5);

/// `f`, or a panic naming `what` once [`WAIT`] of real time has passed.
/// Real time, not tokio's: the paused clock jumps ahead while the role's
/// disk work runs on blocking threads, and a bound on it could expire
/// under work that is still going.
pub(super) async fn within<T>(what: &str, f: impl Future<Output = T>) -> T {
    let rx = alarm(WAIT);
    tokio::select! {
        biased;
        v = f => v,
        _ = rx => panic!("{what}: nothing within 5 s"),
    }
}

/// Resolves after `d` of real time.
async fn real_sleep(d: Duration) {
    let _ = alarm(d).await;
}

/// A wake-up after `d` of real time, from one watchdog thread shared by
/// every wait (a thread per wait would sleep on long after a quick one).
fn alarm(d: Duration) -> tokio::sync::oneshot::Receiver<()> {
    use std::sync::{mpsc, OnceLock};
    static WATCHDOG: OnceLock<mpsc::Sender<Alarm>> = OnceLock::new();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let at = std::time::Instant::now() + d;
    WATCHDOG
        .get_or_init(|| {
            let (s, r) = mpsc::channel();
            std::thread::spawn(move || watchdog(&r));
            s
        })
        .send(Alarm { at, tx })
        .expect("the watchdog thread runs");
    rx
}

/// A wake-up the watchdog owes.
struct Alarm {
    at: std::time::Instant,
    tx: tokio::sync::oneshot::Sender<()>,
}

/// Wakes each waiter at its time. Waits that ended first (their receiver
/// dropped) are forgotten.
fn watchdog(r: &std::sync::mpsc::Receiver<Alarm>) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut alarms: Vec<Alarm> = Vec::new();
    loop {
        let now = std::time::Instant::now();
        let (due, rest): (Vec<_>, Vec<_>) = alarms
            .into_iter()
            .filter(|a| !a.tx.is_closed())
            .partition(|a| a.at <= now);
        alarms = rest;
        for a in due {
            let _ = a.tx.send(());
        }
        let next = match alarms.iter().map(|a| a.at).min() {
            Some(at) => r.recv_timeout(at.saturating_duration_since(now)),
            None => r.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(a) => alarms.push(a),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The next receiver frame other than a heartbeat, as the variant named, or
/// a panic naming what came instead.
macro_rules! expect_msg {
    ($peer:expr, $v:ident) => {
        match $peer.recv().await {
            irsync_proto::v1::receiver_frame::Msg::$v(m) => m,
            other => panic!("expected {}, got {other:?}", stringify!($v)),
        }
    };
}

/// The next sender frame other than a heartbeat, as the variant named, or a
/// panic naming what came instead.
macro_rules! expect_sent {
    ($peer:expr, $v:ident) => {
        match $peer.recv().await {
            irsync_proto::v1::sender_frame::Msg::$v(m) => m,
            other => panic!("expected {}, got {other:?}", stringify!($v)),
        }
    };
}

/// [`expect_msg!`] after any `ListRoom`s, which it adds up: the
/// message, and the room they returned.
macro_rules! expect_after_room {
    ($peer:expr, $v:ident) => {{
        let mut room = 0u64;
        loop {
            match $peer.recv().await {
                irsync_proto::v1::receiver_frame::Msg::ListRoom(r) => room += r.records,
                irsync_proto::v1::receiver_frame::Msg::$v(m) => break (m, room),
                other => panic!("expected {}, got {other:?}", stringify!($v)),
            }
        }
    }};
}

mod receiver_file;
mod sender_file;
mod session_end;

/// Bytes enough for at least three chunks (a chunk is at most 1 MiB).
pub(super) const SEVERAL: usize = 2 * 1024 * 1024 + 1;

/// Pseudo-random bytes, different for each `seed`.
pub(super) fn bytes(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

/// Holds every file at one step until the test opens it (see
/// [`SideHooks::hold`]).
pub(super) struct Gate {
    reached: tokio::sync::watch::Receiver<u32>,
    open: tokio::sync::watch::Sender<bool>,
}

impl Gate {
    /// A gate at `step`, and the hook that waits on it.
    pub fn hold(step: Step) -> (Gate, HoldHook) {
        Self::hold_from(step, 1)
    }

    /// [`Self::hold`] from the `n`-th time a file reaches `step`; the
    /// times before pass.
    pub fn hold_from(step: Step, n: u32) -> (Gate, HoldHook) {
        Self::hold_when(step, move |k| k >= n)
    }

    /// [`Self::hold`] the `n`-th time a file reaches `step` only; the
    /// times before and after pass.
    pub fn hold_only(step: Step, n: u32) -> (Gate, HoldHook) {
        Self::hold_when(step, move |k| k == n)
    }

    /// Two hooks as one: each counts every arrival, in the order they come.
    pub fn both(a: HoldHook, b: HoldHook) -> HoldHook {
        std::sync::Arc::new(move |s, path| {
            let (a, b) = (a(s, path), b(s, path));
            Box::pin(async move {
                a.await;
                b.await;
            })
        })
    }

    /// A gate at `step` that holds the `k`-th arrival (from 1) when
    /// `held(k)`.
    fn hold_when(
        step: Step,
        held: impl Fn(u32) -> bool + Send + Sync + 'static,
    ) -> (Gate, HoldHook) {
        let arrived = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (reach_tx, reached) = tokio::sync::watch::channel(0u32);
        let (open, open_rx) = tokio::sync::watch::channel(false);
        let reach_tx = std::sync::Arc::new(reach_tx);
        let hook: HoldHook = std::sync::Arc::new(move |s, _path| {
            let (reach_tx, mut open_rx) = (reach_tx.clone(), open_rx.clone());
            let early =
                s != step || !held(arrived.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1);
            Box::pin(async move {
                if early {
                    return;
                }
                reach_tx.send_modify(|n| *n += 1);
                let _ = open_rx.wait_for(|o| *o).await;
            })
        });
        (Gate { reached, open }, hook)
    }

    /// Waits until a file has reached the step.
    pub async fn reached(&self) {
        let mut r = self.reached.clone();
        within("a file at the gate", r.wait_for(|n| *n > 0))
            .await
            .expect("the hook is gone");
    }

    /// How many times a file has been held here so far.
    pub fn count(&self) -> u32 {
        *self.reached.borrow()
    }

    /// Lets every file through, now and later.
    pub fn open(&self) {
        let _ = self.open.send(true);
    }
}

/// One hook that runs `a`, then `b` (gates at two steps).
pub(super) fn holds(a: HoldHook, b: HoldHook) -> HoldHook {
    std::sync::Arc::new(move |s, path| {
        let (fa, fb) = (a(s, path), b(s, path));
        Box::pin(async move {
            fa.await;
            fb.await;
        })
    })
}

/// [`seen`], polling on real time: for a wait while a blocking task keeps
/// tokio's paused clock from moving (an open waiting for a `.part` another
/// writer still holds).
pub(super) async fn seen_real(log: &EventLog, what: &str, n: usize) {
    within(&format!("{n} times {what}"), async {
        while log.lock().unwrap().iter().filter(|e| *e == what).count() < n {
            real_sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
}

/// Waits until `log` (the receiver's events, see [`SideHooks::events`])
/// holds `what` at least `n` times.
pub(super) async fn seen(log: &EventLog, what: &str, n: usize) {
    within(&format!("{n} times {what}"), async {
        loop {
            let count = log.lock().unwrap().iter().filter(|e| *e == what).count();
            if count >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
}

/// A hook that makes `step` fail for every file.
pub(super) fn fail_at(step: Step) -> FailHook {
    std::sync::Arc::new(move |s, _path| s == step)
}

/// The role's options for an archive run (`-a` without owners, devices
/// and specials): recursive, links, permissions and times.
pub(super) fn archive(o: &mut RoleOpts) {
    o.preserve.recursive = true;
    o.preserve.links = true;
    o.preserve.perms = true;
    o.preserve.times = true;
}

/// The sender's answer to `MayPlace` number `gen`.
pub(super) fn verdict(file_id: u64, gen: u32, changed: bool) -> sender_frame::Msg {
    sender_frame::Msg::PlaceVerdict(PlaceVerdict {
        file_id,
        changed,
        gen,
    })
}

/// A chunk list as the sender sends it, and the digest it was cut from.
pub(super) struct List {
    pub msgs: Vec<sender_frame::Msg>,
    pub digest: FileDigest,
}

/// The role under test and what keeps it alive; dropping it stops the role.
pub(super) struct Rig {
    pub t: TestCtx,
    role: Option<JoinHandle<anyhow::Result<Outcome>>>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(r) = self.role.take() {
            r.abort();
        }
    }
}

/// A receiver role with an empty root, and the fake sender facing it.
pub(super) async fn receiver(
    opts: impl FnOnce(&mut RoleOpts),
    hooks: SideHooks,
) -> (Rig, FakeSender) {
    receiver_seeded(&[], opts, hooks).await
}

/// [`receiver`] with these files in the root before the role starts.
pub(super) async fn receiver_seeded(
    seed: &[(&str, &[u8])],
    opts: impl FnOnce(&mut RoleOpts),
    hooks: SideHooks,
) -> (Rig, FakeSender) {
    receiver_linked(seed, &[], opts, hooks).await
}

/// Like [`receiver_seeded`], with each `(name, target)` of `links` a
/// hard link in the destination to seeded file `target`, made before the
/// receiver's walk.
pub(super) async fn receiver_linked(
    seed: &[(&str, &[u8])],
    links: &[(&str, &str)],
    opts: impl FnOnce(&mut RoleOpts),
    mut hooks: SideHooks,
) -> (Rig, FakeSender) {
    let results_handled = hooks
        .results_handled
        .get_or_insert_with(std::sync::Arc::default)
        .clone();
    // The walk's threads hold the clock, as under `with_netsim`.
    crate::scan::clock_hold::enable();
    let board = crate::net::netsim::Switchboard::new();
    let t = test_ctx_with(opts, hooks, TestNet::Memory(board)).await;
    for (rel, bytes) in seed {
        put(t.root(), rel, bytes);
    }
    for (name, target) in links {
        std::fs::hard_link(t.root().join(target), t.root().join(name)).expect("make a hard link");
    }
    let peer = t._peer.clone();
    let session_id = t.ctx.session_id;
    let Streams {
        ctl,
        ctl_in,
        role_send,
        role_recv,
        listing,
        mut listing_in,
        role_listing,
    } = streams(&t).await;
    let role = tokio::spawn(run_role(
        t.ctx.clone(),
        (role_send, role_recv, StreamTap::off()),
        role_listing,
        false,
        Side::Daemon,
    ));
    let frames = read_frames(ctl_in, |f: ReceiverFrame| f.msg);
    // The receiver's own listing: drained, so its walk never waits on us.
    tokio::spawn(async move {
        while let Ok(Some(_)) = read_msg::<ListingFrame, _>(&mut listing_in).await {}
    });
    let sender = FakeSender {
        src: tempfile::tempdir().expect("source folder"),
        conn: peer,
        session_id: session_id.to_vec(),
        ctl,
        frames,
        listing: Some(listing),
        listed: 0,
        results_handled,
    };
    (
        Rig {
            t,
            role: Some(role),
        },
        sender,
    )
}

/// A sender role with an empty root, and the fake receiver facing it.
pub(super) async fn sender(
    opts: impl FnOnce(&mut RoleOpts),
    hooks: SideHooks,
) -> (Rig, FakeReceiver) {
    sender_seeded(&[], opts, hooks).await
}

/// [`sender`] with these files in the root (the source) before the role
/// starts.
pub(super) async fn sender_seeded(
    seed: &[(&str, &[u8])],
    opts: impl FnOnce(&mut RoleOpts),
    hooks: SideHooks,
) -> (Rig, FakeReceiver) {
    sender_rig(seed, &[], false, opts, hooks).await
}

/// [`sender_seeded`], the receiver's own listing ending `incomplete`.
pub(super) async fn sender_incomplete(
    seed: &[(&str, &[u8])],
    opts: impl FnOnce(&mut RoleOpts),
    hooks: SideHooks,
) -> (Rig, FakeReceiver) {
    sender_rig(seed, &[], true, opts, hooks).await
}

/// [`sender_seeded`], and these hard links (name, then the seeded file it
/// names) in the root too.
pub(super) async fn sender_linked(
    seed: &[(&str, &[u8])],
    links: &[(&str, &str)],
    opts: impl FnOnce(&mut RoleOpts),
    hooks: SideHooks,
) -> (Rig, FakeReceiver) {
    sender_rig(seed, links, false, opts, hooks).await
}

/// The sender's rig: the source files and hard links, and whether the
/// receiver's listing (its root alone) ends incomplete.
async fn sender_rig(
    seed: &[(&str, &[u8])],
    links: &[(&str, &str)],
    incomplete: bool,
    opts: impl FnOnce(&mut RoleOpts),
    mut hooks: SideHooks,
) -> (Rig, FakeReceiver) {
    let ctrl_handled = hooks
        .ctrl_handled
        .get_or_insert_with(std::sync::Arc::default)
        .clone();
    let sends_handled = hooks
        .sends_handled
        .get_or_insert_with(std::sync::Arc::default)
        .clone();
    crate::scan::clock_hold::enable();
    let board = crate::net::netsim::Switchboard::new();
    let t = test_ctx_with(opts, hooks, TestNet::Memory(board)).await;
    for (rel, bytes) in seed {
        put(t.root(), rel, bytes);
    }
    for (name, target) in links {
        std::fs::hard_link(t.root().join(target), t.root().join(name)).expect("make a hard link");
    }
    let peer = t._peer.clone();
    let session_id = t.ctx.session_id.to_vec();
    let Streams {
        ctl,
        ctl_in,
        role_send,
        role_recv,
        mut listing,
        mut listing_in,
        role_listing,
    } = streams(&t).await;
    let role = tokio::spawn(run_role(
        t.ctx.clone(),
        (role_send, role_recv, StreamTap::off()),
        role_listing,
        true,
        Side::Daemon,
    ));
    let frames = read_frames(ctl_in, |f: SenderFrame| f.msg);
    // The receiver's own listing: an empty destination, its root alone.
    let dst = tempfile::tempdir().expect("destination folder");
    let root = crate::fs::meta::lstat_entry(dst.path(), &RelPath::root()).expect("stat the root");
    for frame in [
        Frame::Entry(super::control::wire_entry(root)),
        Frame::End(ListingEnd {
            incomplete,
            count: 1,
            foreign_links: 0,
        }),
    ] {
        write_msg(&mut listing, &ListingFrame { frame: Some(frame) })
            .await
            .expect("write the receiver's listing");
    }
    let _ = listing.finish();
    // The sender's listing: the paths it names, and whether it has ended.
    let (listed_tx, listed) = tokio::sync::watch::channel(Listed::default());
    tokio::spawn(async move {
        loop {
            match read_msg::<ListingFrame, _>(&mut listing_in).await {
                Ok(Some(ListingFrame {
                    frame: Some(Frame::Entry(e)),
                })) => listed_tx.send_modify(|l| l.paths.push(e.path)),
                Ok(Some(ListingFrame {
                    frame: Some(Frame::End(_)),
                }))
                | Ok(None)
                | Err(_) => {
                    listed_tx.send_modify(|l| l.ended = true);
                    return;
                }
                Ok(Some(_)) => {}
            }
        }
    });
    // Every data stream the sender opens: read whole, or stopped.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let (data_tx, data) = mpsc::unbounded_channel();
    {
        let (conn, stop) = (peer.clone(), stop.clone());
        tokio::spawn(async move {
            while let Ok(mut s) = conn.accept_uni().await {
                let (data_tx, stop) = (data_tx.clone(), stop.clone());
                tokio::spawn(async move {
                    let Ok(Some(h)) = read_msg::<DataStreamHeader, _>(&mut s).await else {
                        return;
                    };
                    let mut got = Got {
                        file_id: h.file_id,
                        offset: h.offset,
                        length: h.length,
                        data: Vec::new(),
                        ops: 0,
                        stopped: None,
                    };
                    let code = stop.load(std::sync::atomic::Ordering::SeqCst);
                    if code != 0 {
                        let _ = s.stop(iroh::endpoint::VarInt::from_u32(code));
                        got.stopped = Some(code);
                    } else {
                        while let Ok(Some(c)) = read_msg::<DataChunk, _>(&mut s).await {
                            got.data.extend_from_slice(&c.data);
                            got.ops += c.ops.len();
                        }
                    }
                    let _ = data_tx.send(got);
                });
            }
        });
    }
    let receiver = FakeReceiver {
        _dst: dst,
        conn: peer,
        _session_id: session_id,
        ctl,
        frames,
        listed,
        data,
        stop,
        in_flight: Default::default(),
        settle: t.ctx.opts.settle,
        check_links: t.ctx.opts.check_links,
        rechecked: false,
        links_ended: false,
        sent: 0,
        ctrl_handled,
        sends_handled,
    };
    (
        Rig {
            t,
            role: Some(role),
        },
        receiver,
    )
}

/// What the sender's listing named so far.
#[derive(Default)]
pub(super) struct Listed {
    paths: Vec<Vec<u8>>,
    ended: bool,
}

/// A data stream the sender sent: its header, the raw bytes of its pieces,
/// how many delta operations it carried instead, and the code the fake
/// receiver stopped it with, if it did.
#[derive(Debug)]
pub(super) struct Got {
    pub file_id: u64,
    pub offset: u64,
    pub length: u64,
    pub data: Vec<u8>,
    pub ops: usize,
    pub stopped: Option<u32>,
}

/// A chunk list as the sender sent it: its start and any more parts.
#[derive(Debug)]
pub(super) struct SentList {
    pub start: irsync_proto::v1::ChunkListStart,
    pub more: Vec<irsync_proto::v1::ChunkListMore>,
}

impl SentList {
    /// The chunk records in every part.
    pub fn records(&self) -> usize {
        self.start.chunks.len() + self.more.iter().map(|m| m.chunks.len()).sum::<usize>()
    }
}

/// The receiver's end, driven frame by frame by the test.
pub(super) struct FakeReceiver {
    _dst: tempfile::TempDir,
    conn: Connection,
    _session_id: Vec<u8>,
    ctl: SendStream,
    /// The sender's frames; `None` once its control stream ended.
    frames: mpsc::UnboundedReceiver<Option<sender_frame::Msg>>,
    listed: tokio::sync::watch::Receiver<Listed>,
    data: mpsc::UnboundedReceiver<Got>,
    /// Non-zero: the code every data stream is stopped with from now on.
    stop: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// Files planned and not ended yet (no `FileAck` `DONE` or
    /// `WRITE_ERROR` sent, no `SourceError` read).
    in_flight: std::collections::BTreeSet<u64>,
    /// The role's `--paranoid` and `-H`: [`Self::finish`] does the final
    /// re-check and ends the link check when the test did not.
    settle: bool,
    check_links: bool,
    /// `Recheck` sent, `CheckLinksEnd` sent.
    rechecked: bool,
    links_ended: bool,
    /// Control frames written to the sender.
    sent: u64,
    /// The sender's count of control frames handled, and of send results.
    ctrl_handled: std::sync::Arc<std::sync::atomic::AtomicU64>,
    sends_handled: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl FakeReceiver {
    /// Waits until the sender's main loop has handled every control frame
    /// sent to it: what they lead to has started. `Heartbeat` and
    /// `ResumeTotals` are not waited for: the sender's reader takes them.
    pub async fn settled(&self) {
        let (n, c) = (self.sent, self.ctrl_handled.clone());
        within("the sender handling every frame sent", async move {
            while c.load(std::sync::atomic::Ordering::SeqCst) < n {
                real_sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
    }

    /// The results of send tasks the sender's main loop has handled.
    pub fn sends_handled(&self) -> u64 {
        self.sends_handled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until the sender's main loop has handled `n` send results.
    pub async fn until_sends_handled(&self, n: u64) {
        let c = self.sends_handled.clone();
        within(&format!("{n} send results handled"), async move {
            while c.load(std::sync::atomic::Ordering::SeqCst) < n {
                real_sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
    }

    /// Waits until the sender's listing has ended.
    pub async fn listing_end(&mut self) {
        let mut l = self.listed.clone();
        within("the end of the sender's listing", l.wait_for(|l| l.ended))
            .await
            .expect("the listing reader is gone");
    }

    /// Whether the sender's listing named `rel` (once it has ended).
    pub async fn listed(&mut self, rel: &str) -> bool {
        self.listing_end().await;
        self.listed
            .borrow()
            .paths
            .iter()
            .any(|p| p == rel.as_bytes())
    }

    /// Plans `rel` as `file_id`, once the sender's listing has ended.
    pub async fn plan(&mut self, file_id: u64, rel: &str, action: Action) {
        self.listing_end().await;
        self.in_flight.insert(file_id);
        self.send(receiver_frame::Msg::Plan(PlanItem {
            file_id,
            path: rel.as_bytes().to_vec(),
            action: action as i32,
            ..PlanItem::default()
        }))
        .await;
    }

    /// Asks for chunks `idx` of chunk list `list`.
    pub async fn need(&mut self, file_id: u64, list: u32, idx: &[u32]) {
        self.send(receiver_frame::Msg::Need(NeedChunks {
            file_id,
            chunk_idx: idx.to_vec(),
            list,
            ..NeedChunks::default()
        }))
        .await;
    }

    /// Asks whether the file, verified against list `gen`, may be placed.
    pub async fn may_place(&mut self, file_id: u64, gen: u32) {
        self.send(receiver_frame::Msg::MayPlace(MayPlace { file_id, gen }))
            .await;
    }

    /// Tells how the file ended.
    pub async fn ack(&mut self, file_id: u64, status: Status) {
        self.ack_with(file_id, status, "").await;
    }

    /// [`Self::ack`] with a message.
    pub async fn ack_with(&mut self, file_id: u64, status: Status, message: &str) {
        if matches!(status, Status::Done | Status::WriteError) {
            self.in_flight.remove(&file_id);
        }
        self.send(receiver_frame::Msg::Ack(FileAck {
            file_id,
            status: status as i32,
            message: message.into(),
            matched: 0,
            in_place: false,
        }))
        .await;
    }

    /// Grants `records` chunk records of room.
    pub async fn room(&mut self, records: u64) {
        self.send(receiver_frame::Msg::ListRoom(ListRoom { records }))
            .await;
    }

    /// The sender's next chunk list, for `file_id`: its start and every
    /// part after it.
    pub async fn expect_list(&mut self, file_id: u64) -> SentList {
        let start = expect_sent!(self, ChunkListStart);
        assert_eq!(start.file_id, file_id, "{start:?}");
        let mut l = SentList {
            start,
            more: Vec::new(),
        };
        while l.records() < l.start.total as usize {
            let m = expect_sent!(self, ChunkListMore);
            assert_eq!(m.file_id, file_id, "{m:?}");
            l.more.push(m);
        }
        l
    }

    /// Stops every data stream from now on with `code`.
    pub fn stop_streams_with(&self, code: u32) {
        self.stop.store(code, std::sync::atomic::Ordering::SeqCst);
    }

    /// The next data stream the sender sends.
    pub async fn stream(&mut self) -> Got {
        within("a data stream from the sender", self.data.recv())
            .await
            .expect("the stream acceptor is gone")
    }

    /// Reads data streams of `file_id` until it holds every byte of chunks
    /// `idx` of `d`; their bytes, in the order of `idx`.
    pub async fn data(&mut self, file_id: u64, d: &FileDigest, idx: &[u32]) -> Vec<u8> {
        let mut have: std::collections::BTreeMap<u64, Vec<u8>> = Default::default();
        let wanted: u64 = idx
            .iter()
            .map(|&i| u64::from(d.chunks[i as usize].len))
            .sum();
        let mut got_bytes = 0u64;
        while got_bytes < wanted {
            let g = self.stream().await;
            assert_eq!(g.file_id, file_id, "{g:?}");
            assert_eq!(g.ops, 0, "raw data expected: {g:?}");
            assert_eq!(g.data.len() as u64, g.length, "a whole stream expected");
            got_bytes += g.length;
            have.insert(g.offset, g.data);
        }
        assert_eq!(got_bytes, wanted, "more data than asked for");
        let mut flat = Vec::new();
        let mut at = 0u64;
        let mut all = Vec::new();
        for (off, bytes) in have {
            assert!(off >= at, "overlapping streams");
            at = off + bytes.len() as u64;
            all.push((off, bytes));
        }
        for &i in idx {
            let c = d.chunks[i as usize];
            let (off, bytes) = all
                .iter()
                .find(|(o, b)| *o <= c.offset && c.offset < o + b.len() as u64)
                .unwrap_or_else(|| panic!("chunk {i} was not sent"));
            let from = (c.offset - off) as usize;
            flat.extend_from_slice(&bytes[from..from + c.len as usize]);
        }
        flat
    }

    /// Checks that no data stream comes for `d` of real time.
    pub async fn no_data(&mut self, d: Duration) {
        tokio::select! {
            biased;
            g = self.data.recv() => panic!("expected no data, got {g:?}"),
            () = real_sleep(d) => {}
        }
    }

    /// Sends one control frame.
    pub async fn send(&mut self, m: receiver_frame::Msg) {
        // [`Self::finish`] does neither again, however the test sent them.
        match &m {
            receiver_frame::Msg::Recheck(_) => self.rechecked = true,
            receiver_frame::Msg::CheckLinksEnd(_) => self.links_ended = true,
            _ => {}
        }
        // The sender's control reader handles these itself; its main loop
        // never counts them (see [`Self::settled`]).
        let counted = !matches!(
            m,
            receiver_frame::Msg::Heartbeat(_) | receiver_frame::Msg::ResumeTotals(_)
        );
        let f = ReceiverFrame { msg: Some(m) };
        within("writing a control frame", write_msg(&mut self.ctl, &f))
            .await
            .expect("write a control frame");
        if counted {
            self.sent += 1;
        }
    }

    /// Writes a control frame with no message in it, which no role may
    /// receive.
    pub async fn send_empty(&mut self) {
        let f = ReceiverFrame { msg: None };
        within("writing a control frame", write_msg(&mut self.ctl, &f))
            .await
            .expect("write a control frame");
    }

    /// The sender's next frame other than a heartbeat.
    pub async fn recv(&mut self) -> sender_frame::Msg {
        let m = within("a frame from the sender", async {
            loop {
                match self.frames.recv().await {
                    Some(Some(sender_frame::Msg::Heartbeat(_))) => {}
                    Some(Some(m)) => return m,
                    _ => panic!("the sender's control stream ended"),
                }
            }
        })
        .await;
        if let sender_frame::Msg::SourceError(e) = &m {
            self.in_flight.remove(&e.file_id);
        }
        m
    }

    /// Checks that no frame but heartbeats comes for `d` of real time.
    pub async fn quiet(&mut self, d: Duration) {
        let frames = &mut self.frames;
        let next = async {
            loop {
                match frames.recv().await {
                    Some(Some(sender_frame::Msg::Heartbeat(_))) => {}
                    other => return other,
                }
            }
        };
        tokio::select! {
            biased;
            m = next => panic!("expected nothing from the sender, got {m:?}"),
            () = real_sleep(d) => {}
        }
    }

    /// Skips frames until the sender's `Error`, then waits for the role to
    /// fail: the `Error` and the role's error.
    pub async fn failed(mut self, rig: &mut Rig) -> (irsync_proto::v1::Error, anyhow::Error) {
        let e = loop {
            if let sender_frame::Msg::Error(e) = self.recv().await {
                break e;
            }
        };
        let role = rig.role.take().expect("the role");
        let outcome = within("the role's end", role)
            .await
            .expect("the role panicked");
        (e, outcome.expect_err("the session fails"))
    }

    /// Sends `Recheck`: `--paranoid`'s final re-check.
    pub async fn recheck(&mut self) {
        self.send(receiver_frame::Msg::Recheck(Recheck {})).await;
    }

    /// The final re-check's answer: the entry of each `RecheckChanged`,
    /// then `RecheckDone`. Any other frame fails the test.
    pub async fn expect_recheck(&mut self) -> (Vec<FileEntry>, RecheckDone) {
        let mut changed = Vec::new();
        loop {
            match self.recv().await {
                sender_frame::Msg::RecheckChanged(c) => changed.push(c.entry.expect("an entry")),
                sender_frame::Msg::RecheckDone(d) => return (changed, d),
                other => panic!("expected the re-check's answer, got {other:?}"),
            }
        }
    }

    /// Sends `CheckLink` for `rel`, its target hashed as `want` (`-H`).
    pub async fn check_link(&mut self, rel: &str, want: SourceStat) {
        let c = CheckLink {
            path: rel.as_bytes().to_vec(),
            want: Some(want),
        };
        self.send(receiver_frame::Msg::CheckLink(c)).await;
    }

    /// Sends `CheckLinksEnd`.
    pub async fn check_links_end(&mut self) {
        self.send(receiver_frame::Msg::CheckLinksEnd(CheckLinksEnd {}))
            .await;
    }

    /// The link check's answer: each `LinkChanged`, then `LinksChecked`.
    /// Any other frame fails the test.
    pub async fn expect_links_checked(&mut self) -> Vec<link_changed::Name> {
        let mut changed = Vec::new();
        loop {
            match self.recv().await {
                sender_frame::Msg::LinkChanged(c) => changed.push(c.name.expect("a name")),
                sender_frame::Msg::LinksChecked(_) => return changed,
                other => panic!("expected the link check's answer, got {other:?}"),
            }
        }
    }

    /// Ends the control stream, as a receiver that stops without
    /// `SessionDone`.
    pub fn end_ctl(&mut self) {
        let _ = self.ctl.finish();
    }

    /// Waits for the role to end on its own: its result.
    pub async fn role_end(self, rig: &mut Rig) -> anyhow::Result<Outcome> {
        let role = rig.role.take().expect("the role");
        within("the role's end", role)
            .await
            .expect("the role panicked")
    }

    /// Waits for the role to end on its own, then reads the rest of the
    /// sender's control stream to its end: the role's result and the frames
    /// it sent last, heartbeats left out.
    pub async fn role_end_and_rest(
        mut self,
        rig: &mut Rig,
    ) -> (anyhow::Result<Outcome>, Vec<sender_frame::Msg>) {
        let role = rig.role.take().expect("the role");
        let outcome = within("the role's end", role)
            .await
            .expect("the role panicked");
        let rest = within("the end of the sender's control stream", async {
            let mut rest = Vec::new();
            while let Some(Some(m)) = self.frames.recv().await {
                if !matches!(m, sender_frame::Msg::Heartbeat(_)) {
                    rest.push(m);
                }
            }
            rest
        })
        .await;
        (outcome, rest)
    }

    /// Ends the session as the receiver does: every file still in flight
    /// fails (`FileAck WRITE_ERROR`, "the test ends here"), as a receiver
    /// acks every file before it is done (the sender refuses a
    /// `SessionDone` with files in flight); with `--paranoid`, the final
    /// re-check, and with `-H`, `CheckLinksEnd`, each answered, unless the
    /// test sent them; then `SessionDone`, and the end
    /// of its control stream; waits for the sender to end its own, closes
    /// the connection and waits for the role. Any frame but a heartbeat
    /// before the sender's end fails the test.
    pub async fn finish(self, rig: &mut Rig) -> anyhow::Result<Outcome> {
        self.finish_with(rig, SessionDone::default()).await
    }

    /// [`Self::finish`] with this `SessionDone`.
    pub async fn finish_with(
        mut self,
        rig: &mut Rig,
        done: SessionDone,
    ) -> anyhow::Result<Outcome> {
        for id in std::mem::take(&mut self.in_flight) {
            self.ack_with(id, Status::WriteError, "the test ends here")
                .await;
        }
        if self.settle && !self.rechecked {
            self.recheck().await;
            let (changed, done) = self.expect_recheck().await;
            assert!(
                changed.is_empty()
                    && done.vanished.is_empty()
                    && done.errors.is_empty()
                    && done.vanished_omitted == 0,
                "finish's re-check found something: {changed:?}, {done:?}"
            );
        }
        if self.check_links && !self.links_ended {
            self.check_links_end().await;
            let changed = self.expect_links_checked().await;
            assert!(
                changed.is_empty(),
                "finish's link check found something: {changed:?}"
            );
        }
        self.send(receiver_frame::Msg::Done(done)).await;
        let _ = self.ctl.finish();
        within("the end of the sender's control stream", async {
            loop {
                match self.frames.recv().await {
                    Some(Some(sender_frame::Msg::Heartbeat(_))) => {}
                    Some(Some(m)) => panic!("expected the sender's end, got {m:?}"),
                    _ => return,
                }
            }
        })
        .await;
        self.conn.close(0u32.into(), b"done");
        let role = rig.role.take().expect("the role");
        within("the role's end", role)
            .await
            .expect("the role panicked")
    }
}

/// The streams between the role and its peer, the peer's ends first.
struct Streams {
    ctl: SendStream,
    ctl_in: RecvStream,
    role_send: SendStream,
    role_recv: RecvStream,
    listing: SendStream,
    listing_in: RecvStream,
    role_listing: (SendStream, RecvStream, StreamTap),
}

/// Opens the control and listing streams from the peer's end, and takes
/// them on the role's. The control stream starts with one frame that stands
/// in for `Hello` and `HelloAck` (the role never sees it).
async fn streams(t: &TestCtx) -> Streams {
    let peer = t._peer.clone();
    let session_id = t.ctx.session_id;
    let (mut ctl, ctl_in) = peer.open_bi().await.expect("open the control stream");
    let header = ListingStreamHeader {
        session_id: session_id.to_vec(),
    };
    write_msg(&mut ctl, &header)
        .await
        .expect("control preamble");
    let (role_send, mut role_recv) = t.ctx.conn.accept_bi().await.expect("accept control");
    let _: ListingStreamHeader = read_msg(&mut role_recv)
        .await
        .expect("read the preamble")
        .expect("a preamble");
    let (listing, listing_in, _) = listing_stream::open(&peer, &session_id)
        .await
        .expect("open the listing stream");
    let role_listing = listing_stream::accept(&t.ctx.conn, &session_id)
        .await
        .expect("accept the listing stream");
    Streams {
        ctl,
        ctl_in,
        role_send,
        role_recv,
        listing,
        listing_in,
        role_listing,
    }
}

/// The frames read from `s`, as `msg` takes them apart; `None` once
/// the stream has ended.
fn read_frames<F, M>(
    mut s: RecvStream,
    msg: fn(F) -> Option<M>,
) -> mpsc::UnboundedReceiver<Option<M>>
where
    F: prost::Message + Default + 'static,
    M: Send + 'static,
{
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            match read_msg::<F, _>(&mut s).await {
                Ok(Some(f)) => {
                    if let Some(m) = msg(f) {
                        let _ = tx.send(Some(m));
                    }
                }
                Ok(None) | Err(_) => {
                    let _ = tx.send(None);
                    return;
                }
            }
        }
    });
    rx
}

/// Writes `bytes` to `rel` under `root`, making its folders.
fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).expect("make folders");
    }
    std::fs::write(path, bytes).expect("write a file");
}

/// The sender's end, driven frame by frame by the test.
pub(super) struct FakeSender {
    /// The files the sender lists and sends.
    pub src: tempfile::TempDir,
    conn: Connection,
    session_id: Vec<u8>,
    ctl: SendStream,
    /// The receiver's frames; `None` once its control stream ended.
    frames: mpsc::UnboundedReceiver<Option<receiver_frame::Msg>>,
    listing: Option<SendStream>,
    listed: u64,
    /// The receiver's count of file step results handled.
    results_handled: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl FakeSender {
    /// The results of files' steps (opens, reports, checks, placings) the
    /// receiver's main loop has handled.
    pub fn results_handled(&self) -> u64 {
        self.results_handled
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until the receiver's main loop has handled `n` results of
    /// files' steps.
    pub async fn until_results_handled(&self, n: u64) {
        let c = self.results_handled.clone();
        within(&format!("{n} file step results handled"), async move {
            while c.load(std::sync::atomic::Ordering::SeqCst) < n {
                real_sleep(Duration::from_millis(1)).await;
            }
        })
        .await;
    }

    /// Writes a source file.
    pub fn write(&self, rel: &str, bytes: &[u8]) {
        put(self.src.path(), rel, bytes);
    }

    /// Gives source file `rel` the mtime of `other`.
    pub fn same_mtime(&self, rel: &str, other: &Path) {
        let mtime = std::fs::metadata(other).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(self.src.path().join(rel))
            .unwrap()
            .set_modified(mtime)
            .unwrap();
    }

    /// The chunk list of source file `rel` for `file_id`, made with the
    /// crate's own chunker, in parts as the sender cuts them.
    pub fn chunk_list(&self, file_id: u64, rel: &str) -> List {
        self.chunk_list_parts(file_id, rel, parts::PART_RECORDS)
    }

    /// [`Self::chunk_list`] with at most `per_part` records per part.
    pub fn chunk_list_parts(&self, file_id: u64, rel: &str, per_part: usize) -> List {
        let content = std::fs::read(self.src.path().join(rel)).expect("read a source file");
        let digest = irsync_proto::chunk::digest_bytes(&content);
        let relp = RelPath::new(rel.as_bytes()).expect("a relative path");
        let (e, ctime) = crate::fs::meta::lstat_entry_with_ctime(self.src.path(), &relp)
            .expect("stat a source file");
        let stat = ListStat {
            stat: SourceStat {
                size: digest.size,
                mtime_sec: e.mtime_sec,
                mtime_nsec: e.mtime_nsec,
                ctime_sec: ctime.0,
                ctime_nsec: ctime.1,
                inode: e.inode,
                mode: e.mode,
                uid: e.uid,
                gid: e.gid,
            },
            user: String::new(),
            group: String::new(),
        };
        let msgs = parts::split(file_id, &digest, stat, per_part, true);
        List { msgs, digest }
    }

    /// Sends every part of `l`.
    pub async fn send_list(&mut self, l: &List) {
        for m in l.msgs.clone() {
            self.send(m).await;
        }
    }

    /// Sends chunks `idx` of the file whose list is `d`, each on a data
    /// stream of its own, and waits until the receiver has them all.
    pub async fn data(&self, file_id: u64, d: &FileDigest, idx: &[u32]) {
        let content = self.content_of(d);
        for &i in idx {
            let c = d.chunks[i as usize];
            let bytes = &content[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
            self.stream(file_id, i, c.offset, bytes, c.len.into()).await;
        }
    }

    /// The source bytes `d` was made from (found by size and hash).
    fn content_of(&self, d: &FileDigest) -> Vec<u8> {
        let mut dirs = vec![self.src.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                let bytes = std::fs::read(&p).unwrap_or_default();
                if bytes.len() as u64 == d.size && blake3::hash(&bytes).as_bytes() == &d.hash {
                    return bytes;
                }
            }
        }
        panic!("no source file has this digest's content");
    }

    /// Like [`Self::data`] for chunk `idx` alone, but only its first `keep`
    /// bytes are sent before the stream ends (the header announces all).
    pub async fn data_short(&self, file_id: u64, d: &FileDigest, idx: u32, keep: usize) {
        let content = self.content_of(d);
        let c = d.chunks[idx as usize];
        let start = c.offset as usize;
        let bytes = &content[start..start + keep];
        self.stream(file_id, idx, c.offset, bytes, c.len.into())
            .await;
    }

    /// Like [`Self::data`] for chunk `idx` alone, with its first byte
    /// flipped: the bytes do not match the chunk's hash.
    pub async fn data_wrong(&self, file_id: u64, d: &FileDigest, idx: u32) {
        let content = self.content_of(d);
        let c = d.chunks[idx as usize];
        let mut bytes = content[c.offset as usize..(c.offset + u64::from(c.len)) as usize].to_vec();
        bytes[0] ^= 0xff;
        self.stream(file_id, idx, c.offset, &bytes, c.len.into())
            .await;
    }

    /// The rest of chunk `idx` from byte `skip`, as the sender answers a
    /// request whose `held` says the receiver has the first `skip` bytes.
    pub async fn data_from(&self, file_id: u64, d: &FileDigest, idx: u32, skip: u32) {
        let content = self.content_of(d);
        let c = d.chunks[idx as usize];
        let start = c.offset + u64::from(skip);
        let bytes = &content[start as usize..(c.offset + u64::from(c.len)) as usize];
        self.stream(file_id, idx, start, bytes, u64::from(c.len - skip))
            .await;
    }

    /// [`Self::data`] for chunk `idx` alone; the code the receiver stopped
    /// the stream with, `None` when it read it all.
    pub async fn data_answer(&self, file_id: u64, d: &FileDigest, idx: u32) -> Option<u64> {
        let content = self.content_of(d);
        let c = d.chunks[idx as usize];
        let bytes = &content[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
        self.stream(file_id, idx, c.offset, bytes, c.len.into())
            .await
    }

    /// One data stream for chunk `idx`: a header announcing `length`
    /// bytes from `offset`, then `bytes` in pieces, then the end. Waits
    /// until the receiver has read it all (`None`) or stopped it (its
    /// code).
    async fn stream(
        &self,
        file_id: u64,
        idx: u32,
        offset: u64,
        bytes: &[u8],
        length: u64,
    ) -> Option<u64> {
        within("a data stream", async {
            let mut s = self.conn.open_uni().await.expect("open a data stream");
            let header = DataStreamHeader {
                session_id: self.session_id.clone(),
                file_id,
                offset,
                length,
                first_chunk_idx: idx,
            };
            let mut write = write_msg(&mut s, &header).await.is_ok();
            for piece in bytes.chunks(irsync_proto::DATA_PIECE) {
                if !write {
                    break;
                }
                let f = DataChunk {
                    data: piece.to_vec().into(),
                    ..DataChunk::default()
                };
                write = write_msg(&mut s, &f).await.is_ok();
            }
            let _ = s.finish();
            match s.stopped().await {
                Ok(Some(code)) => Some(code.into_inner()),
                _ => None,
            }
        })
        .await
    }

    /// Answers the receiver's requests for one file until it sends
    /// `MayPlace`: skips `ChunkBasis` frames and sends the chunks each
    /// `NeedChunks` asks for. Returns every chunk asked for, in order, and
    /// the `MayPlace`.
    pub async fn serve(
        &mut self,
        file_id: u64,
        d: &FileDigest,
    ) -> (Vec<u32>, irsync_proto::v1::MayPlace) {
        let mut asked = Vec::new();
        loop {
            match self.recv().await {
                receiver_frame::Msg::ChunkBasis(_) => {}
                receiver_frame::Msg::Need(n) => {
                    self.data(file_id, d, &n.chunk_idx).await;
                    asked.extend(n.chunk_idx);
                }
                receiver_frame::Msg::MayPlace(m) => return (asked, m),
                other => panic!("expected ChunkBasis, Need or MayPlace, got {other:?}"),
            }
        }
    }

    /// The whole plain path of one file from its `PlanItem`: list, every
    /// chunk, `MayPlace`, verdict unchanged, `FileAck DONE`, `ListRoom`.
    pub async fn deliver(&mut self, file_id: u64, rel: &str) -> FileAck {
        let list = self.chunk_list(file_id, rel);
        self.deliver_list(file_id, &list).await
    }

    /// [`Self::deliver`] with this chunk list.
    pub async fn deliver_list(&mut self, file_id: u64, list: &List) -> FileAck {
        self.send_list(list).await;
        let need = expect_msg!(self, Need);
        self.data(file_id, &list.digest, &need.chunk_idx).await;
        let may = expect_msg!(self, MayPlace);
        self.send(verdict(file_id, may.gen, false)).await;
        let ack = expect_msg!(self, Ack);
        assert_eq!(
            ack.status,
            irsync_proto::v1::file_ack::Status::Done as i32,
            "{ack:?}"
        );
        let room = expect_msg!(self, ListRoom);
        assert_eq!(room.records, list.digest.chunks.len() as u64);
        ack
    }

    /// The listing entry of a source file, as the sender's walk makes it.
    pub fn entry(&self, rel: &str) -> FileEntry {
        let rel = RelPath::new(rel.as_bytes()).expect("a relative path");
        let e = crate::fs::meta::lstat_entry(self.src.path(), &rel).expect("stat a source file");
        super::control::wire_entry(e)
    }

    async fn listing_frame(&mut self, frame: Frame) {
        let s = self.listing.as_mut().expect("the listing has ended");
        let f = ListingFrame { frame: Some(frame) };
        within("writing the listing", write_msg(s, &f))
            .await
            .expect("write a listing frame");
    }

    /// Makes source name `name` a hard link to source file `target`.
    pub fn hard_link(&self, name: &str, target: &str) {
        let root = self.src.path();
        std::fs::hard_link(root.join(target), root.join(name)).expect("make a hard link");
    }

    /// The listing entry of source name `rel` as `-H` lists a name after
    /// the first of its file: a hard link to `target`.
    pub fn link_entry(&self, rel: &str, target: &str) -> FileEntry {
        let mut e = self.entry(rel);
        e.kind = irsync_proto::v1::file_entry::Kind::Hardlink as i32;
        e.link_target = target.as_bytes().to_vec();
        e
    }

    /// Sends `LinkChanged` for source name `rel`, a regular file of its
    /// own now: its entry.
    pub async fn link_changed_entry(&mut self, rel: &str) {
        let name = link_changed::Name::Entry(self.entry(rel));
        self.send(sender_frame::Msg::LinkChanged(LinkChanged {
            name: Some(name),
        }))
        .await;
    }

    /// Sends `LinkChanged` for name `rel`, failed.
    pub async fn link_changed_failed(&mut self, rel: &str) {
        let name = link_changed::Name::Failed(rel.as_bytes().to_vec());
        self.send(sender_frame::Msg::LinkChanged(LinkChanged {
            name: Some(name),
        }))
        .await;
    }

    /// Sends `LinksChecked`.
    pub async fn links_checked(&mut self) {
        self.send(sender_frame::Msg::LinksChecked(LinksChecked {}))
            .await;
    }

    /// Sends `RecheckChanged` for source file `rel`, with its entry now.
    pub async fn recheck_changed(&mut self, rel: &str) {
        let entry = Some(self.entry(rel));
        self.send(sender_frame::Msg::RecheckChanged(RecheckChanged { entry }))
            .await;
    }

    /// Sends `RecheckDone`, these files vanished.
    pub async fn recheck_done(&mut self, vanished: &[&str]) {
        let d = RecheckDone {
            vanished: vanished.iter().map(|p| p.as_bytes().to_vec()).collect(),
            ..RecheckDone::default()
        };
        self.send(sender_frame::Msg::RecheckDone(d)).await;
    }

    /// Lists these entries, in the order given (path order). The first call
    /// lists the source root first, as the sender's walk does.
    pub async fn listing(&mut self, entries: Vec<FileEntry>) {
        let root = (self.listed == 0).then(|| {
            let e = crate::fs::meta::lstat_entry(self.src.path(), &RelPath::root())
                .expect("stat the source root");
            super::control::wire_entry(e)
        });
        for e in root.into_iter().chain(entries) {
            self.listed += 1;
            self.listing_frame(Frame::Entry(e)).await;
        }
    }

    /// Ends the listing, complete.
    pub async fn end_listing(&mut self) {
        let end = ListingEnd {
            incomplete: false,
            count: self.listed,
            foreign_links: 0,
        };
        self.listing_frame(Frame::End(end)).await;
        if let Some(mut s) = self.listing.take() {
            let _ = s.finish();
        }
    }

    /// Sends one control frame.
    pub async fn send(&mut self, m: sender_frame::Msg) {
        let f = SenderFrame { msg: Some(m) };
        within("writing a control frame", write_msg(&mut self.ctl, &f))
            .await
            .expect("write a control frame");
    }

    /// The receiver's next frame other than a heartbeat.
    pub async fn recv(&mut self) -> receiver_frame::Msg {
        within("a frame from the receiver", async {
            loop {
                match self.frames.recv().await {
                    Some(Some(receiver_frame::Msg::Heartbeat(_))) => {}
                    Some(Some(m)) => return m,
                    _ => panic!("the receiver's control stream ended"),
                }
            }
        })
        .await
    }

    /// Checks that no frame but heartbeats comes for `d` of real time.
    pub async fn quiet(&mut self, d: Duration) {
        let frames = &mut self.frames;
        let next = async {
            loop {
                match frames.recv().await {
                    Some(Some(receiver_frame::Msg::Heartbeat(_))) => {}
                    other => return other,
                }
            }
        };
        tokio::select! {
            biased;
            m = next => panic!("expected nothing from the receiver, got {m:?}"),
            () = real_sleep(d) => {}
        }
    }

    /// Skips frames until the receiver's `Error`, then waits for the role
    /// to fail: the `Error` and the role's error.
    pub async fn failed(mut self, rig: &mut Rig) -> (irsync_proto::v1::Error, anyhow::Error) {
        let e = loop {
            if let receiver_frame::Msg::Error(e) = self.recv().await {
                break e;
            }
        };
        let role = rig.role.take().expect("the role");
        let outcome = within("the role's end", role)
            .await
            .expect("the role panicked");
        (e, outcome.expect_err("the session fails"))
    }

    /// Ends the control stream, as a sender that stops early.
    pub fn end_ctl(&mut self) {
        let _ = self.ctl.finish();
    }

    /// Waits for the role to end on its own: its result.
    pub async fn role_end(self, rig: &mut Rig) -> anyhow::Result<Outcome> {
        let role = rig.role.take().expect("the role");
        within("the role's end", role)
            .await
            .expect("the role panicked")
    }

    /// Waits for the role to end on its own, then reads the rest of the
    /// receiver's control stream to its end: the role's result and the frames
    /// it sent last, heartbeats left out.
    pub async fn role_end_and_rest(
        mut self,
        rig: &mut Rig,
    ) -> (anyhow::Result<Outcome>, Vec<receiver_frame::Msg>) {
        let role = rig.role.take().expect("the role");
        let outcome = within("the role's end", role)
            .await
            .expect("the role panicked");
        let rest = within("the end of the receiver's control stream", async {
            let mut rest = Vec::new();
            while let Some(Some(m)) = self.frames.recv().await {
                if !matches!(m, receiver_frame::Msg::Heartbeat(_)) {
                    rest.push(m);
                }
            }
            rest
        })
        .await;
        (outcome, rest)
    }

    /// Takes the receiver's `SessionDone`, ends this side of the control
    /// stream and waits for the role to end. The rig stays, with its root.
    pub async fn finish(mut self, rig: &mut Rig) -> (SessionDone, anyhow::Result<Outcome>) {
        let done = expect_msg!(self, Done);
        let _ = self.ctl.finish();
        let role = rig.role.take().expect("the role");
        let outcome = within("the role's end", role)
            .await
            .expect("the role panicked");
        (done, outcome)
    }
}
