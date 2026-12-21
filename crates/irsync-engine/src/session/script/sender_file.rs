//! The sender's file states ("A file on the sender" in
//! `book/src/reference/protocol.md`), one test per row, against a scripted
//! receiver.

use std::time::Duration;

use irsync_proto::chunk::digest_bytes;
use irsync_proto::v1::{
    file_ack::Status, plan_item::Action, receiver_frame, FileAck, ListRoom, MayPlace, NeedChunks,
};

use super::{
    archive, bytes, fail_at, holds, real_sleep, sender, sender_seeded, within, FakeReceiver, Gate,
    Rig, SentList, SEVERAL,
};
use crate::session::{SideHooks, Step};

/// A sender with source file `a` (SEVERAL bytes, from `seed`), and `a`
/// planned `WHOLE` as file 1: the rig, the receiver and `a`'s content.
async fn planned(hooks: SideHooks, seed: u32) -> (Rig, FakeReceiver, Vec<u8>) {
    let content = bytes(SEVERAL, seed);
    let files: &[(&str, &[u8])] = &[("a", &content)];
    let (rig, mut peer) = sender_seeded(files, archive, hooks).await;
    peer.plan(1, "a", Action::Whole).await;
    (rig, peer, content)
}

/// [`planned`], and `a`'s first chunk list read.
async fn listed(hooks: SideHooks, seed: u32) -> (Rig, FakeReceiver, Vec<u8>, SentList) {
    let (rig, mut peer, content) = planned(hooks, seed).await;
    let list = peer.expect_list(1).await;
    (rig, peer, content, list)
}

/// The rig itself: a receiver that plans nothing ends the session.
#[tokio::test(start_paused = true)]
async fn an_empty_plan_ends_the_session() {
    let (mut rig, mut peer) = sender(archive, SideHooks::default()).await;
    peer.listing_end().await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
}

/// (none): `PlanItem` for a regular file this side listed → hashing;
/// then every state of a plain send, through Placed: the chunk list once
/// there is room, the chunks asked for, `PlaceVerdict` unchanged after
/// `MayPlace`, and nothing more after `FileAck DONE`.
#[tokio::test(start_paused = true)]
async fn planning_a_listed_file_goes_to_placed() {
    let content = bytes(SEVERAL, 1);
    let seed: &[(&str, &[u8])] = &[("a", &content)];
    let (mut rig, mut peer) = sender_seeded(seed, archive, SideHooks::default()).await;
    assert!(peer.listed("a").await, "the sender lists a");
    peer.plan(7, "a", Action::Whole).await;
    let list = peer.expect_list(7).await;
    let want = digest_bytes(&content);
    assert_eq!(list.records(), want.chunks.len());
    assert!(want.chunks.len() > 1, "a file of several chunks");
    let all: Vec<u32> = (0..want.chunks.len() as u32).collect();
    peer.need(7, 1, &all).await;
    let got = peer.data(7, &want, &all).await;
    assert_eq!(got, content);
    peer.may_place(7, 1).await;
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.file_id, v.gen, v.changed), (7, 1, false));
    peer.ack(7, Status::Done).await;
    peer.quiet(Duration::from_millis(300)).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
}

/// Hashing: the hash is done, and the list fits in the room left → the
/// chunk list goes out, its records the file's chunks (Listed).
#[tokio::test(start_paused = true)]
async fn hashing_a_list_that_fits_goes_out() {
    let (mut rig, peer, content, list) = listed(SideHooks::default(), 2).await;
    let want = digest_bytes(&content);
    assert_eq!(list.start.total as usize, want.chunks.len());
    assert_eq!(list.records(), want.chunks.len());
    assert_eq!(
        list.start.stat.as_ref().expect("a stat").size,
        content.len() as u64
    );
    assert_eq!(
        list.start
            .whole_hash
            .as_ref()
            .expect("a whole-file hash")
            .bytes,
        want.hash.to_vec()
    );
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Hashing: the hash is done, but the list does not fit yet → it is queued
/// (Waiting for room); then `ListRoom` frees room for it → it goes out
/// (Listed).
#[tokio::test(start_paused = true)]
async fn waiting_for_room_sends_once_room_comes() {
    let (a, b) = (bytes(SEVERAL, 3), bytes(2 * SEVERAL, 4));
    let (na, nb) = (digest_bytes(&a).chunks.len(), digest_bytes(&b).chunks.len());
    // `b`'s list is the longer, so a queue that once held `nb` records
    // held `b`'s: it was hashed and queued. The quiet after checks it
    // then waits for room.
    assert!(nb > na);
    let room = nb;
    let queued = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let hooks = SideHooks {
        list_budget: Some(room as u64),
        lists_ahead_peak: Some(queued.clone()),
        ..SideHooks::default()
    };
    let files: &[(&str, &[u8])] = &[("a", &a), ("b", &b)];
    let (mut rig, mut peer) = sender_seeded(files, archive, hooks).await;
    peer.plan(1, "a", Action::Whole).await;
    peer.plan(2, "b", Action::Whole).await;
    assert_eq!(peer.expect_list(1).await.records(), na);
    within("b's list queued", async {
        while queued.load(std::sync::atomic::Ordering::SeqCst) < nb as u64 {
            real_sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    peer.quiet(Duration::from_millis(300)).await;
    peer.room(na as u64).await;
    assert_eq!(peer.expect_list(2).await.records(), nb);
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Hashing: the list is longer than all the room a connection has →
/// `SourceError` (Given up).
#[tokio::test(start_paused = true)]
async fn hashing_a_list_beyond_all_room_gives_up() {
    let hooks = SideHooks {
        list_budget: Some(2),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _) = planned(hooks, 5).await;
    let e = expect_sent!(peer, SourceError);
    assert_eq!(e.file_id, 1);
    assert!(e.message.contains("beyond the session's room"), "{e:?}");
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(
        outcome.errors.iter().any(|(p, _)| p.as_bytes() == b"a"),
        "{:?}",
        outcome.errors
    );
}

/// A `during_hash` hook that, once armed, rewrites source file `a` under
/// the root (set once the rig is built) in the middle of its next read,
/// with other bytes of another length; and the arm.
struct ChangeMidRead {
    hook: crate::hasher::HashHook,
    root: std::sync::Arc<std::sync::OnceLock<std::path::PathBuf>>,
    armed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ChangeMidRead {
    fn new(seed: u32) -> Self {
        let root = std::sync::Arc::new(std::sync::OnceLock::<std::path::PathBuf>::new());
        let armed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (at, arm) = (root.clone(), armed.clone());
        // Called with 0 before the open, and after each read: only a read
        // that has begun counts.
        let hook: crate::hasher::HashHook = std::sync::Arc::new(move |path, read| {
            if read > 0
                && path.as_bytes() == b"a"
                && arm.swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                let root = at.get().expect("the root is set");
                std::fs::write(root.join("a"), bytes(SEVERAL + 4096, seed)).expect("rewrite a");
            }
        });
        ChangeMidRead { hook, root, armed }
    }

    fn arm(&self) {
        self.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A sender with `a` (SEVERAL bytes from `seed`) held at its `n`-th hash,
/// after its stat; the gate, and the hook that changes `a` mid-read once
/// armed (to bytes from `seed + 1`).
async fn hash_held(n: u32, seed: u32) -> (Gate, ChangeMidRead, Rig, FakeReceiver) {
    let (gate, hold) = Gate::hold_from(Step::Hash, n);
    let change = ChangeMidRead::new(seed + 1);
    let hooks = SideHooks {
        hold: Some(hold),
        during_hash: Some(change.hook.clone()),
        ..SideHooks::default()
    };
    let content = bytes(SEVERAL, seed);
    let files: &[(&str, &[u8])] = &[("a", &content)];
    let (rig, mut peer) = sender_seeded(files, archive, hooks).await;
    change.root.set(rig.t.root().to_path_buf()).unwrap();
    peer.plan(1, "a", Action::Whole).await;
    (gate, change, rig, peer)
}

/// Hashing: the file changed while it was hashed, retry left → it is
/// hashed again from a fresh stat (Hashing): one chunk list goes out, of
/// the new content, and it is sent and placed as usual.
#[tokio::test(start_paused = true)]
async fn hashing_a_change_meanwhile_hashes_again() {
    let (gate, change, mut rig, mut peer) = hash_held(1, 6).await;
    gate.reached().await;
    change.arm();
    gate.open();
    let list = peer.expect_list(1).await;
    let new = bytes(SEVERAL + 4096, 7);
    let want = digest_bytes(&new);
    assert_eq!(
        list.start.stat.as_ref().expect("a stat").size,
        new.len() as u64
    );
    assert_eq!(list.records(), want.chunks.len());
    let all: Vec<u32> = (0..want.chunks.len() as u32).collect();
    peer.need(1, 1, &all).await;
    assert_eq!(peer.data(1, &want, &all).await, new);
    peer.may_place(1, 1).await;
    assert!(!expect_sent!(peer, PlaceVerdict).changed);
    peer.ack(1, Status::Done).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Hashing: the file changed while it was hashed, retry spent →
/// `SourceError` (Given up). The retry is spent on a hash mismatch first.
#[tokio::test(start_paused = true)]
async fn hashing_a_change_after_the_retry_gives_up() {
    let (gate, change, mut rig, mut peer) = hash_held(2, 8).await;
    peer.expect_list(1).await;
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    gate.reached().await;
    change.arm();
    gate.open();
    let e = expect_sent!(peer, SourceError);
    assert!(e.message.contains("changed while it was hashed"), "{e:?}");
    assert!(e.message.contains("(after retry)"), "{e:?}");
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Hashing: the hash fails otherwise (unreadable, gone, no longer a
/// regular file) → `SourceError` (Given up), and the error is reported.
#[tokio::test(start_paused = true)]
async fn hashing_a_read_error_gives_up() {
    let hooks = SideHooks {
        fail: Some(fail_at(Step::Hash)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _) = planned(hooks, 10).await;
    let e = expect_sent!(peer, SourceError);
    assert!(e.message.contains("Hash fails"), "{e:?}");
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(
        outcome.errors.iter().any(|(p, _)| p.as_bytes() == b"a"),
        "{:?}",
        outcome.errors
    );
}

/// (none): `PlanItem` naming the root → `SourceError` (Given up).
#[tokio::test(start_paused = true)]
async fn planning_the_root_gives_up() {
    let (mut rig, mut peer) = sender(archive, SideHooks::default()).await;
    peer.plan(1, "", Action::Whole).await;
    let e = expect_sent!(peer, SourceError);
    assert_eq!(e.file_id, 1);
    assert!(e.message.contains("not a listed regular file"), "{e:?}");
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// (none): `PlanItem` that breaks the rules → protocol error: `Error`,
/// and the session ends. `plan` makes the receiver's plans; the message
/// must contain `why`.
async fn planning_fails_the_session(plans: &[(u64, &str)], why: &str) {
    let files: &[(&str, &[u8])] = &[("a", b"a"), ("b", b"b")];
    let (mut rig, mut peer) = sender_seeded(files, archive, SideHooks::default()).await;
    for &(id, rel) in plans {
        peer.plan(id, rel, Action::Whole).await;
    }
    let (e, err) = peer.failed(&mut rig).await;
    assert!(e.message.contains(why), "{e:?}");
    assert!(format!("{err:#}").contains(why), "{err:#}");
}

/// Any but an end: `FileAck DONE` before `PlaceVerdict` said to place
/// the file → protocol error (#823): the receiver places only on our word.
#[tokio::test(start_paused = true)]
async fn file_ack_done_before_the_verdict_fails_the_session() {
    let (mut rig, mut peer, _) = planned(SideHooks::default(), 41).await;
    peer.expect_list(1).await;
    peer.ack(1, Status::Done).await;
    let why = "FileAck DONE for file id 1 before PlaceVerdict";
    let (e, err) = peer.failed(&mut rig).await;
    assert!(e.message.contains(why), "{e:?}");
    assert!(format!("{err:#}").contains(why), "{err:#}");
}

#[tokio::test(start_paused = true)]
async fn planning_a_used_file_id_fails_the_session() {
    planning_fails_the_session(&[(1, "a"), (1, "b")], "duplicate file id 1").await;
}

/// Planning: a path that is no path inside a tree → protocol error; one
/// with a name this system cannot hold (on Windows, `a:b`) → protocol
/// error, naming why.
#[tokio::test(start_paused = true)]
async fn planning_an_invalid_path_fails_the_session() {
    planning_fails_the_session(&[(1, "../a")], "invalid path").await;
    if matches!(
        crate::platform::Platform::CURRENT,
        crate::platform::Platform::Windows
    ) {
        planning_fails_the_session(&[(1, "a:b")], "invalid path: ").await;
    }
}

/// Any state: a control frame with no message in it → protocol error.
#[tokio::test(start_paused = true)]
async fn a_frame_with_no_message_fails_the_session() {
    let (mut rig, mut peer) = sender_seeded(&[("a", b"a")], archive, SideHooks::default()).await;
    peer.send_empty().await;
    let (e, err) = peer.failed(&mut rig).await;
    let why = "a frame with no message for this role";
    assert!(e.message.contains(why), "{e:?}");
    assert!(format!("{err:#}").contains(why), "{err:#}");
}

#[tokio::test(start_paused = true)]
async fn planning_an_oversized_path_fails_the_session() {
    let long = "x".repeat(64 * 1024 + 1);
    planning_fails_the_session(&[(1, &long)], "has a path of 65537 bytes").await;
}

#[tokio::test(start_paused = true)]
async fn planning_an_unlisted_path_fails_the_session() {
    planning_fails_the_session(&[(1, "nope")], "did not list as a regular file").await;
}

#[tokio::test(start_paused = true)]
async fn planning_a_file_twice_fails_the_session() {
    planning_fails_the_session(&[(1, "a"), (2, "a")], "or one already planned").await;
}

/// A sender with `a` planned and its list read, held at its `n`-th send.
async fn send_held(n: u32, seed: u32) -> (Gate, Rig, FakeReceiver, Vec<u8>) {
    let (gate, hold) = Gate::hold_from(Step::Send, n);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (rig, peer, content, _) = listed(hooks, seed).await;
    (gate, rig, peer, content)
}

/// Rewrites source file `a` with other bytes, of another length.
fn change(rig: &Rig, seed: u32) -> Vec<u8> {
    let content = bytes(SEVERAL + 4096, seed);
    std::fs::write(rig.t.root().join("a"), &content).expect("rewrite a");
    content
}

/// Listed: `ChunkBasis` for a chunk of the list → kept for the next
/// request, which sends that chunk as operations against it.
#[tokio::test(start_paused = true)]
async fn listed_a_basis_is_used_by_the_next_request() {
    let (mut rig, mut peer, content, _) = listed(SideHooks::default(), 20).await;
    let c = digest_bytes(&content).chunks[0];
    let old = &content[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
    let basis = crate::delta::Basis::sign(c.offset, old).to_wire(1, 0);
    peer.send(receiver_frame::Msg::ChunkBasis(basis)).await;
    peer.need(1, 1, &[0]).await;
    let g = peer.stream().await;
    assert_eq!(g.file_id, 1);
    assert!(g.ops > 0, "sent against the basis: {g:?}");
    assert!(g.data.is_empty(), "{g:?}");
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Sends a `ChunkBasis` for chunk 0 of `content` (file 1): a request that
/// used it would send the chunk as operations.
async fn basis_for_chunk_0(peer: &mut FakeReceiver, content: &[u8]) {
    let c = digest_bytes(content).chunks[0];
    let old = &content[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
    let basis = crate::delta::Basis::sign(c.offset, old).to_wire(1, 0);
    peer.send(receiver_frame::Msg::ChunkBasis(basis)).await;
}

/// Listed: an empty `NeedChunks` drops the bases: the next request for
/// the chunk gets it raw.
#[tokio::test(start_paused = true)]
async fn listed_an_empty_request_drops_the_bases() {
    let (mut rig, mut peer, content, _) = listed(SideHooks::default(), 27).await;
    basis_for_chunk_0(&mut peer, &content).await;
    peer.need(1, 1, &[]).await;
    peer.need(1, 1, &[0]).await;
    let d = digest_bytes(&content);
    assert_eq!(peer.data(1, &d, &[0]).await.len(), d.chunks[0].len as usize);
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: a malformed `ChunkBasis` → dropped: the chunk goes raw.
#[tokio::test(start_paused = true)]
async fn listed_a_malformed_basis_is_dropped() {
    let (mut rig, mut peer, content, _) = listed(SideHooks::default(), 21).await;
    let d = digest_bytes(&content);
    let c = d.chunks[0];
    let old = &content[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
    let mut basis = crate::delta::Basis::sign(c.offset, old).to_wire(1, 0);
    basis.block = 7;
    peer.send(receiver_frame::Msg::ChunkBasis(basis)).await;
    peer.need(1, 1, &[0]).await;
    assert_eq!(peer.data(1, &d, &[0]).await, old);
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: `NeedChunks` about the latest list, naming chunks → exactly
/// those chunks go out on data streams.
#[tokio::test(start_paused = true)]
async fn listed_a_request_sends_the_chunks() {
    let (mut rig, mut peer, content, _) = listed(SideHooks::default(), 22).await;
    let d = digest_bytes(&content);
    peer.need(1, 1, &[0, 2]).await;
    let got = peer.data(1, &d, &[0, 2]).await;
    let (c0, c2) = (d.chunks[0], d.chunks[2]);
    let mut want = content[c0.offset as usize..(c0.offset + u64::from(c0.len)) as usize].to_vec();
    want.extend_from_slice(&content[c2.offset as usize..(c2.offset + u64::from(c2.len)) as usize]);
    assert_eq!(got, want);
    peer.no_data(Duration::from_millis(300)).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: `NeedChunks` while a send still runs → sent after it; and a
/// send ends with more asked for meanwhile → those go out. One send task
/// at a time.
#[tokio::test(start_paused = true)]
async fn listed_a_request_during_a_send_follows_it() {
    let (gate, mut rig, mut peer, content) = send_held(1, 23).await;
    let d = digest_bytes(&content);
    peer.need(1, 1, &[0]).await;
    gate.reached().await;
    peer.need(1, 1, &[1]).await;
    peer.settled().await;
    peer.no_data(Duration::from_millis(300)).await;
    assert_eq!(gate.count(), 1, "a second send started meanwhile");
    gate.open();
    assert_eq!(
        peer.data(1, &d, &[0, 1]).await.len(),
        (d.chunks[0].len + d.chunks[1].len) as usize
    );
    assert_eq!(gate.count(), 2);
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: an empty `NeedChunks` (the receiver holds the content) → no
/// data; the sender waits for `MayPlace`.
#[tokio::test(start_paused = true)]
async fn listed_an_empty_request_waits_for_may_place() {
    let (mut rig, mut peer, _, _) = listed(SideHooks::default(), 24).await;
    peer.need(1, 1, &[]).await;
    peer.no_data(Duration::from_millis(300)).await;
    peer.quiet(Duration::from_millis(1)).await;
    peer.may_place(1, 1).await;
    assert!(!expect_sent!(peer, PlaceVerdict).changed);
    peer.ack(1, Status::Done).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: a send finds the file changed, retry left →
/// `WithdrawChunkList`, and it is hashed again (Hashing): a new list.
#[tokio::test(start_paused = true)]
async fn listed_a_send_that_finds_a_change_hashes_again() {
    let (gate, mut rig, mut peer, _) = send_held(1, 25).await;
    peer.need(1, 1, &[0]).await;
    gate.reached().await;
    let new = change(&rig, 26);
    gate.open();
    expect_sent!(peer, WithdrawChunkList);
    let list = peer.expect_list(1).await;
    assert_eq!(
        list.start.stat.as_ref().expect("a stat").size,
        new.len() as u64
    );
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: `FileAck HASH_MISMATCH`, retry left → `WithdrawChunkList`, and
/// it is hashed again (Hashing): a new list.
#[tokio::test(start_paused = true)]
async fn listed_a_hash_mismatch_hashes_again() {
    let (mut rig, mut peer, content, _) = listed(SideHooks::default(), 27).await;
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    let list = peer.expect_list(1).await;
    assert_eq!(list.records(), digest_bytes(&content).chunks.len());
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: `FileAck HASH_MISMATCH`, retry spent → `SourceError` (Given
/// up).
#[tokio::test(start_paused = true)]
async fn listed_a_second_mismatch_gives_up() {
    let (mut rig, mut peer, _, _) = listed(SideHooks::default(), 28).await;
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    peer.expect_list(1).await;
    peer.ack(1, Status::HashMismatch).await;
    let e = expect_sent!(peer, SourceError);
    assert_eq!(e.message, "whole-file hash mismatch (after retry)");
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(
        outcome.errors.iter().any(|(p, _)| p.as_bytes() == b"a"),
        "{:?}",
        outcome.errors
    );
}

/// Listed: a send finds the file changed, retry spent → `SourceError`
/// (Given up).
#[tokio::test(start_paused = true)]
async fn listed_a_change_found_by_a_send_after_the_retry_gives_up() {
    let (gate, mut rig, mut peer, _) = send_held(1, 29).await;
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    peer.expect_list(1).await;
    peer.need(1, 2, &[0]).await;
    gate.reached().await;
    change(&rig, 30);
    gate.open();
    let e = expect_sent!(peer, SourceError);
    assert!(e.message.contains("(after retry)"), "{e:?}");
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: a send fails otherwise, a read error → `SourceError` (Given
/// up).
#[tokio::test(start_paused = true)]
async fn listed_a_read_error_gives_up() {
    let hooks = SideHooks {
        fail: Some(fail_at(Step::Send)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _, _) = listed(hooks, 31).await;
    peer.need(1, 1, &[0]).await;
    let e = expect_sent!(peer, SourceError);
    assert!(e.message.contains("Send fails"), "{e:?}");
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: a send fails otherwise, the receiver stops a stream with an
/// error → `SourceError` (Given up).
#[tokio::test(start_paused = true)]
async fn listed_a_stopped_stream_gives_up() {
    let (mut rig, mut peer, _, _) = listed(SideHooks::default(), 32).await;
    // The stop must reach the sender before its write of the chunk is
    // acknowledged; on the simulated link it does, as the chunk's bytes go
    // in one write.
    peer.stop_streams_with(1);
    peer.need(1, 1, &[0]).await;
    expect_sent!(peer, SourceError);
    assert_eq!(peer.stream().await.stopped, Some(1));
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Listed: `MayPlace` about the latest list → the checks start
/// (Checking): no verdict while they are held.
#[tokio::test(start_paused = true)]
async fn listed_may_place_starts_the_checks() {
    let (gate, hold) = Gate::hold(Step::Check);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _, _) = listed(hooks, 33).await;
    peer.need(1, 1, &[]).await;
    peer.may_place(1, 1).await;
    gate.reached().await;
    peer.quiet(Duration::from_millis(300)).await;
    gate.open();
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.gen, v.changed), (1, false));
    peer.ack(1, Status::Done).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// A sender with `a` planned, its list read and an empty request made,
/// held at its checks: the gate, the rig, the receiver.
async fn check_held(seed: u32) -> (Gate, Rig, FakeReceiver) {
    let (gate, hold) = Gate::hold(Step::Check);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (rig, mut peer, _, _) = listed(hooks, seed).await;
    peer.need(1, 1, &[]).await;
    (gate, rig, peer)
}

/// Checking: the source is as it was hashed → `PlaceVerdict`, unchanged
/// (Placing).
#[tokio::test(start_paused = true)]
async fn checking_an_unchanged_source_lets_it_be_placed() {
    let (gate, mut rig, mut peer) = check_held(40).await;
    peer.may_place(1, 1).await;
    gate.reached().await;
    gate.open();
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.file_id, v.gen, v.changed), (1, 1, false));
    peer.ack(1, Status::Done).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Checking: the source changed, retry left → `PlaceVerdict`, changed,
/// then `WithdrawChunkList`; it is hashed again (Hashing).
#[tokio::test(start_paused = true)]
async fn checking_a_changed_source_hashes_again() {
    let (gate, mut rig, mut peer) = check_held(41).await;
    peer.may_place(1, 1).await;
    gate.reached().await;
    let new = change(&rig, 42);
    gate.open();
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.gen, v.changed), (1, true));
    expect_sent!(peer, WithdrawChunkList);
    let list = peer.expect_list(1).await;
    assert_eq!(
        list.start.stat.as_ref().expect("a stat").size,
        new.len() as u64
    );
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Checking: the source is gone, retry spent → `PlaceVerdict`, changed,
/// then `SourceError` (Given up).
#[tokio::test(start_paused = true)]
async fn checking_a_change_after_the_retry_gives_up() {
    let (gate, hold) = Gate::hold(Step::Check);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _, _) = listed(hooks, 43).await;
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    peer.expect_list(1).await;
    peer.need(1, 2, &[]).await;
    peer.may_place(1, 2).await;
    gate.reached().await;
    std::fs::remove_file(rig.t.root().join("a")).expect("remove a");
    gate.open();
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.gen, v.changed), (2, true));
    let e = expect_sent!(peer, SourceError);
    assert!(e.message.contains("(after retry)"), "{e:?}");
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Checking: a send finds the file changed → the checks stop; `PlaceVerdict`,
/// changed; then as in Listed: `WithdrawChunkList` and a new list. The
/// checks, let go afterwards, answer nothing more.
#[tokio::test(start_paused = true)]
async fn checking_a_send_that_finds_a_change_stops_the_checks() {
    let (sends, hold_send) = Gate::hold_from(Step::Send, 2);
    let (checks, hold_check) = Gate::hold(Step::Check);
    let hooks = SideHooks {
        hold: Some(holds(hold_send, hold_check)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, content, _) = listed(hooks, 44).await;
    let d = digest_bytes(&content);
    let all: Vec<u32> = (0..d.chunks.len() as u32).collect();
    peer.need(1, 1, &all).await;
    assert_eq!(peer.data(1, &d, &all).await, content);
    // The receiver asks again for a chunk; that send is held.
    peer.need(1, 1, &[0]).await;
    sends.reached().await;
    peer.may_place(1, 1).await;
    checks.reached().await;
    change(&rig, 45);
    sends.open();
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.gen, v.changed), (1, true));
    expect_sent!(peer, WithdrawChunkList);
    peer.expect_list(1).await;
    checks.open();
    peer.quiet(Duration::from_millis(300)).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Checking: a second `MayPlace` for the same list → protocol error.
#[tokio::test(start_paused = true)]
async fn checking_a_second_may_place_fails_the_session() {
    let (gate, mut rig, mut peer) = check_held(46).await;
    peer.may_place(1, 1).await;
    gate.reached().await;
    peer.may_place(1, 1).await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains("a second MayPlace"), "{e:?}");
}

/// Placing: a second `MayPlace` for the same list → protocol error.
#[tokio::test(start_paused = true)]
async fn placing_a_second_may_place_fails_the_session() {
    let (mut rig, mut peer, _, _) = listed(SideHooks::default(), 47).await;
    peer.need(1, 1, &[]).await;
    peer.may_place(1, 1).await;
    assert!(!expect_sent!(peer, PlaceVerdict).changed);
    peer.may_place(1, 1).await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains("a second MayPlace"), "{e:?}");
}

/// Placing: `FileAck DONE` → the file is placed (Placed): what comes
/// for it later is ignored.
#[tokio::test(start_paused = true)]
async fn placing_done_ends_the_file() {
    let (mut rig, mut peer, _, _) = listed(SideHooks::default(), 48).await;
    peer.need(1, 1, &[]).await;
    peer.may_place(1, 1).await;
    assert!(!expect_sent!(peer, PlaceVerdict).changed);
    peer.ack(1, Status::Done).await;
    peer.need(1, 1, &[0]).await;
    peer.no_data(Duration::from_millis(300)).await;
    peer.quiet(Duration::from_millis(1)).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
}

/// Placing: a send fails → nothing: the receiver has every chunk.
#[tokio::test(start_paused = true)]
async fn placing_a_failed_send_changes_nothing() {
    let (mut rig, mut peer, content, _) = listed(SideHooks::default(), 49).await;
    let d = digest_bytes(&content);
    let all: Vec<u32> = (0..d.chunks.len() as u32).collect();
    peer.need(1, 1, &all).await;
    peer.data(1, &d, &all).await;
    peer.may_place(1, 1).await;
    assert!(!expect_sent!(peer, PlaceVerdict).changed);
    peer.until_sends_handled(1).await;
    let before = peer.sends_handled();
    // The stop must reach the sender before its write of the chunk is
    // acknowledged; on the simulated link it does, as the chunk's bytes go
    // in one write.
    peer.stop_streams_with(1);
    peer.need(1, 1, &[0]).await;
    assert_eq!(peer.stream().await.stopped, Some(1));
    // The failed send's result is handled in Placing, before the ack.
    peer.until_sends_handled(before + 1).await;
    peer.ack(1, Status::Done).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
}

/// Spends the file's retry on a hash mismatch: `WithdrawChunkList`, and
/// list 2 read.
async fn spend_the_retry(peer: &mut FakeReceiver) {
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    peer.expect_list(1).await;
}

/// Any but an end: `NeedChunks` about an older list → dropped; one about
/// the latest is answered.
#[tokio::test(start_paused = true)]
async fn a_request_about_an_older_list_is_dropped() {
    let (mut rig, mut peer, content, _) = listed(SideHooks::default(), 60).await;
    spend_the_retry(&mut peer).await;
    // The bases sent before it go with it.
    basis_for_chunk_0(&mut peer, &content).await;
    peer.need(1, 1, &[0]).await;
    peer.no_data(Duration::from_millis(300)).await;
    let d = digest_bytes(&content);
    peer.need(1, 2, &[0]).await;
    assert_eq!(peer.data(1, &d, &[0]).await.len(), d.chunks[0].len as usize);
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Any but an end: `NeedChunks` about the latest list while a retry is
/// under way → dropped.
#[tokio::test(start_paused = true)]
async fn a_request_during_a_retry_is_dropped() {
    let (gate, hold) = Gate::hold_from(Step::Hash, 2);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, content, _) = listed(hooks, 61).await;
    // The retry drops this basis itself; one sent during the retry is
    // ignored (the file has no list then). So the request's own drop of
    // the bases cannot be seen here: the chunk goes raw either way.
    basis_for_chunk_0(&mut peer, &content).await;
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    gate.reached().await;
    peer.need(1, 1, &[0]).await;
    peer.no_data(Duration::from_millis(300)).await;
    gate.open();
    peer.expect_list(1).await;
    peer.no_data(Duration::from_millis(300)).await;
    let d = digest_bytes(&content);
    peer.need(1, 2, &[0]).await;
    assert_eq!(peer.data(1, &d, &[0]).await.len(), d.chunks[0].len as usize);
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Any but an end: `MayPlace` about an older list → `PlaceVerdict`,
/// changed; no new retry.
#[tokio::test(start_paused = true)]
async fn may_place_about_an_older_list_answers_changed() {
    let (mut rig, mut peer, _, _) = listed(SideHooks::default(), 62).await;
    spend_the_retry(&mut peer).await;
    peer.may_place(1, 1).await;
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.gen, v.changed), (1, true));
    peer.quiet(Duration::from_millis(300)).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Any but an end: `MayPlace` about the latest list while a retry is under
/// way → `PlaceVerdict`, changed; no new retry.
#[tokio::test(start_paused = true)]
async fn may_place_during_a_retry_answers_changed() {
    let (gate, hold) = Gate::hold_from(Step::Hash, 2);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _, _) = listed(hooks, 63).await;
    peer.ack(1, Status::HashMismatch).await;
    expect_sent!(peer, WithdrawChunkList);
    gate.reached().await;
    peer.may_place(1, 1).await;
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.gen, v.changed), (1, true));
    peer.quiet(Duration::from_millis(300)).await;
    gate.open();
    peer.expect_list(1).await;
    peer.quiet(Duration::from_millis(300)).await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Any but an end: `FileAck WRITE_ERROR` → the error is reported (Failed).
#[tokio::test(start_paused = true)]
async fn a_write_error_fails_the_file() {
    let (mut rig, mut peer, _, _) = listed(SideHooks::default(), 64).await;
    peer.ack_with(1, Status::WriteError, "disk full").await;
    peer.quiet(Duration::from_millis(300)).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(
        outcome
            .errors
            .iter()
            .any(|(p, m)| p.as_bytes() == b"a" && m == "receiver: disk full"),
        "{:?}",
        outcome.errors
    );
}

/// Any but an end: frames that break the rules → protocol error: `Error`,
/// and the session ends. `a` is listed (list 1 sent) and `frames` sent;
/// the message must contain `why`.
async fn listed_then_fails(hooks: SideHooks, frames: Vec<receiver_frame::Msg>, why: &str) {
    let (mut rig, mut peer, _, _) = listed(hooks, 65).await;
    for f in frames {
        peer.send(f).await;
    }
    let (e, err) = peer.failed(&mut rig).await;
    assert!(e.message.contains(why), "{e:?}");
    assert!(format!("{err:#}").contains(why), "{err:#}");
}

fn need_frame(list: u32, chunk_idx: Vec<u32>) -> receiver_frame::Msg {
    receiver_frame::Msg::Need(NeedChunks {
        file_id: 1,
        chunk_idx,
        list,
        ..NeedChunks::default()
    })
}

#[tokio::test(start_paused = true)]
async fn a_request_for_a_list_never_sent_fails_the_session() {
    let frames = vec![need_frame(2, vec![0])];
    listed_then_fails(SideHooks::default(), frames, "which has had 1 lists").await;
}

#[tokio::test(start_paused = true)]
async fn may_place_for_a_list_never_sent_fails_the_session() {
    let frames = vec![receiver_frame::Msg::MayPlace(MayPlace {
        file_id: 1,
        gen: 2,
    })];
    listed_then_fails(SideHooks::default(), frames, "which has had 1 lists").await;
}

#[tokio::test(start_paused = true)]
async fn may_place_for_a_file_never_planned_fails_the_session() {
    let frames = vec![receiver_frame::Msg::MayPlace(MayPlace {
        file_id: 9,
        gen: 1,
    })];
    listed_then_fails(SideHooks::default(), frames, "which was never planned").await;
}

/// Any state: `NeedChunks`, `ChunkBasis` or `FileAck` for a file id
/// never planned → protocol error, as `MayPlace` is.
#[tokio::test(start_paused = true)]
async fn frames_for_a_file_never_planned_fail_the_session() {
    let need = receiver_frame::Msg::Need(NeedChunks {
        file_id: 9,
        list: 1,
        chunk_idx: vec![0],
        ..NeedChunks::default()
    });
    let basis = receiver_frame::Msg::ChunkBasis(crate::delta::Basis::sign(0, b"old").to_wire(9, 0));
    let ack = receiver_frame::Msg::Ack(FileAck {
        file_id: 9,
        status: Status::WriteError as i32,
        ..FileAck::default()
    });
    for (frame, what) in [
        (need, "NeedChunks"),
        (basis, "ChunkBasis"),
        (ack, "FileAck"),
    ] {
        let why = format!("{what} for file id 9, which was never planned");
        listed_then_fails(SideHooks::default(), vec![frame], &why).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_past_its_limits_fails_the_session() {
    let n = crate::session::limits::NEED_PIECE as u32;
    let frames = vec![need_frame(1, (0..=n).collect())];
    listed_then_fails(SideHooks::default(), frames, "chunks (at most").await;
}

#[tokio::test(start_paused = true)]
async fn a_request_holding_too_much_fails_the_session() {
    let n = crate::part_file::MAX_HELD_CHUNKS as u32;
    let frames = vec![receiver_frame::Msg::Need(NeedChunks {
        file_id: 1,
        chunk_idx: vec![0],
        list: 1,
        held: (0..=n).map(|i| (i, 1)).collect(),
    })];
    listed_then_fails(SideHooks::default(), frames, "partial chunks").await;
}

#[tokio::test(start_paused = true)]
async fn an_ack_without_a_status_fails_the_session() {
    let frames = vec![receiver_frame::Msg::Ack(FileAck {
        file_id: 1,
        ..FileAck::default()
    })];
    listed_then_fails(SideHooks::default(), frames, "with status 0").await;
}

#[tokio::test(start_paused = true)]
async fn room_past_the_start_fails_the_session() {
    let frames = vec![receiver_frame::Msg::ListRoom(ListRoom {
        records: 1_000_000,
    })];
    listed_then_fails(SideHooks::default(), frames, "list room beyond the budget").await;
}

#[tokio::test(start_paused = true)]
async fn bases_over_the_budget_fail_the_session() {
    let hooks = SideHooks {
        basis_budget: Some(64),
        ..SideHooks::default()
    };
    let content = bytes(SEVERAL, 65);
    let d = digest_bytes(&content);
    let basis = |i: usize| {
        let c = d.chunks[i];
        let old = &content[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
        receiver_frame::Msg::ChunkBasis(
            crate::delta::Basis::sign(c.offset, old).to_wire(1, i as u32),
        )
    };
    listed_then_fails(
        hooks,
        vec![basis(0), basis(1)],
        "chunk bases above the budget",
    )
    .await;
}

/// Given up: `MayPlace` → `PlaceVerdict`, changed.
#[tokio::test(start_paused = true)]
async fn given_up_may_place_answers_changed() {
    let hooks = SideHooks {
        fail: Some(fail_at(Step::Hash)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _) = planned(hooks, 66).await;
    expect_sent!(peer, SourceError);
    peer.may_place(1, 1).await;
    let v = expect_sent!(peer, PlaceVerdict);
    assert_eq!((v.file_id, v.gen, v.changed), (1, 1, true));
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Any end: anything else about the file (`NeedChunks`, `ChunkBasis`,
/// `FileAck`) → ignored, after Placed and after Given up.
#[tokio::test(start_paused = true)]
async fn an_ended_file_ignores_what_comes_later() {
    let content = bytes(SEVERAL, 67);
    let files: &[(&str, &[u8])] = &[("a", &content), ("b", &content)];
    let hooks = SideHooks {
        fail: Some(std::sync::Arc::new(|s, p| {
            s == Step::Hash && p.as_bytes() == b"b"
        })),
        ..SideHooks::default()
    };
    let (mut rig, mut peer) = sender_seeded(files, archive, hooks).await;
    peer.plan(1, "a", Action::Whole).await;
    peer.expect_list(1).await;
    peer.need(1, 1, &[]).await;
    peer.may_place(1, 1).await;
    assert!(!expect_sent!(peer, PlaceVerdict).changed);
    peer.ack(1, Status::Done).await;
    peer.plan(2, "b", Action::Whole).await;
    expect_sent!(peer, SourceError);
    let c = digest_bytes(&content).chunks[0];
    let old = &content[c.offset as usize..(c.offset + u64::from(c.len)) as usize];
    for id in [1, 2] {
        let basis = crate::delta::Basis::sign(c.offset, old).to_wire(id, 0);
        peer.send(receiver_frame::Msg::ChunkBasis(basis)).await;
        peer.need(id, 1, &[0]).await;
        peer.ack(id, Status::Done).await;
        peer.ack_with(id, Status::WriteError, "late").await;
    }
    peer.no_data(Duration::from_millis(300)).await;
    peer.quiet(Duration::from_millis(1)).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(
        outcome.errors.iter().all(|(_, m)| !m.contains("late")),
        "{:?}",
        outcome.errors
    );
}

/// Any end: a late hash or send for a file that has ended → ignored. The
/// file fails (`FileAck WRITE_ERROR`, Failed) while its hash or its send
/// is held; let go, neither sends anything nor adds an error.
async fn late_work_is_ignored(step: Step, seed: u32) {
    let (gate, hold) = Gate::hold(step);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, _) = planned(hooks, seed).await;
    if step == Step::Send {
        peer.expect_list(1).await;
        peer.need(1, 1, &[0]).await;
    }
    gate.reached().await;
    peer.ack_with(1, Status::WriteError, "disk full").await;
    peer.quiet(Duration::from_millis(300)).await;
    gate.open();
    peer.quiet(Duration::from_millis(300)).await;
    peer.no_data(Duration::from_millis(1)).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert_eq!(
        outcome
            .errors
            .iter()
            .map(|(_, m)| m.as_str())
            .collect::<Vec<_>>(),
        ["receiver: disk full"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_file_ignores_its_late_hash() {
    late_work_is_ignored(Step::Hash, 68).await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_file_ignores_its_late_send() {
    late_work_is_ignored(Step::Send, 69).await;
}

/// The clock is paused and the network simulated for the sender too.
#[tokio::test(start_paused = true)]
async fn the_clock_is_paused_for_the_sender_too() {
    let (mut rig, mut peer) = sender(|_| {}, SideHooks::default()).await;
    let start = std::time::Instant::now();
    tokio::time::sleep(Duration::from_secs(120)).await;
    let real = start.elapsed();
    assert!(real < Duration::from_secs(60), "{real:?}");
    peer.listing_end().await;
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}
