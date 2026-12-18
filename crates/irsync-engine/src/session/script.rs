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

use iroh::endpoint::{Connection, SendStream};
use irsync_proto::chunk::FileDigest;
use irsync_proto::v1::{
    listing_frame::Frame, receiver_frame, sender_frame, DataChunk, DataStreamHeader, FileAck,
    FileEntry, ListingEnd, ListingFrame, ListingStreamHeader, PlaceVerdict, ReceiverFrame,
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
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(WAIT);
        let _ = tx.send(());
    });
    tokio::select! {
        biased;
        v = f => v,
        _ = rx => panic!("{what}: nothing within 5 s"),
    }
}

/// Resolves after `d` of real time.
async fn real_sleep(d: Duration) {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(d);
        let _ = tx.send(());
    });
    let _ = rx.await;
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

/// Holds every file at one step until the test opens it (see
/// [`SideHooks::hold`]).
pub(super) struct Gate {
    reached: tokio::sync::watch::Receiver<u32>,
    open: tokio::sync::watch::Sender<bool>,
}

impl Gate {
    /// A gate at `step`, and the hook that waits on it.
    pub fn hold(step: Step) -> (Gate, HoldHook) {
        let (reach_tx, reached) = tokio::sync::watch::channel(0u32);
        let (open, open_rx) = tokio::sync::watch::channel(false);
        let reach_tx = std::sync::Arc::new(reach_tx);
        let hook: HoldHook = std::sync::Arc::new(move |s, _path| {
            let (reach_tx, mut open_rx) = (reach_tx.clone(), open_rx.clone());
            Box::pin(async move {
                if s != step {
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

    /// Lets every file through, now and later.
    pub fn open(&self) {
        let _ = self.open.send(true);
    }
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
    // The walk's threads hold the clock, as under `with_netsim`.
    crate::scan::clock_hold::enable();
    let board = crate::net::netsim::Switchboard::new();
    let t = test_ctx_with(opts, hooks, TestNet::Memory(board)).await;
    for (rel, bytes) in seed {
        put(t.root(), rel, bytes);
    }
    let peer = t._peer.clone();
    let session_id = t.ctx.session_id;
    // The control stream: the peer opens it, with one frame that stands in
    // for `Hello` and `HelloAck` (the role never sees it).
    let (mut ctl, mut ctl_in) = peer.open_bi().await.expect("open the control stream");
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
    let (listing, mut listing_in, _) = listing_stream::open(&peer, &session_id)
        .await
        .expect("open the listing stream");
    let role_listing = listing_stream::accept(&t.ctx.conn, &session_id)
        .await
        .expect("accept the listing stream");
    let role = tokio::spawn(run_role(
        t.ctx.clone(),
        (role_send, role_recv, StreamTap::off()),
        role_listing,
        false,
        Side::Daemon,
    ));
    let (tx, frames) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            match read_msg::<ReceiverFrame, _>(&mut ctl_in).await {
                Ok(Some(f)) => {
                    if let Some(m) = f.msg {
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
    };
    (
        Rig {
            t,
            role: Some(role),
        },
        sender,
    )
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
}

impl FakeSender {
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
        for e in std::fs::read_dir(self.src.path()).unwrap() {
            let bytes = std::fs::read(e.unwrap().path()).unwrap_or_default();
            if bytes.len() as u64 == d.size && blake3::hash(&bytes).as_bytes() == &d.hash {
                return bytes;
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
        self.send_list(&list).await;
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
