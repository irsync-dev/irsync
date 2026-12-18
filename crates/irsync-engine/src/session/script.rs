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
use irsync_proto::v1::{
    listing_frame::Frame, receiver_frame, sender_frame, FileEntry, ListingEnd, ListingFrame,
    ListingStreamHeader, ReceiverFrame, SenderFrame, SessionDone,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::engine::{run_role, test_ctx_with, RoleOpts, TestCtx, TestNet};
use super::{listing_stream, Outcome, SideHooks};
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

mod receiver_file;

/// The role under test and what keeps it alive; dropping it stops the role.
pub(super) struct Rig {
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    conn: Connection,
    #[allow(dead_code)]
    session_id: Vec<u8>,
    ctl: SendStream,
    /// The receiver's frames; `None` once its control stream ended.
    frames: mpsc::UnboundedReceiver<Option<receiver_frame::Msg>>,
    listing: Option<SendStream>,
    listed: u64,
}

impl FakeSender {
    /// Writes a source file.
    #[allow(dead_code)]
    pub fn write(&self, rel: &str, bytes: &[u8]) {
        put(self.src.path(), rel, bytes);
    }

    /// The listing entry of a source file, as the sender's walk makes it.
    #[allow(dead_code)]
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

    /// Lists these entries, in the order given (path order).
    #[allow(dead_code)]
    pub async fn listing(&mut self, entries: Vec<FileEntry>) {
        for e in entries {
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
    #[allow(dead_code)]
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
    #[allow(dead_code)]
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

    /// Takes the receiver's `SessionDone`, ends this side of the control
    /// stream and waits for the role to end.
    pub async fn finish(mut self, mut rig: Rig) -> (SessionDone, anyhow::Result<Outcome>) {
        let done = expect_msg!(self, Done);
        let _ = self.ctl.finish();
        let role = rig.role.take().expect("the role");
        let outcome = within("the role's end", role)
            .await
            .expect("the role panicked");
        (done, outcome)
    }
}
