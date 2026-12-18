//! The sender's file states ("A file on the sender" in
//! `book/src/reference/protocol.md`), one test per row, against a scripted
//! receiver.

use std::time::Duration;

use irsync_proto::chunk::digest_bytes;
use irsync_proto::v1::{file_ack::Status, plan_item::Action};

use super::{
    archive, bytes, fail_at, sender, sender_seeded, FakeReceiver, Gate, Rig, SentList, SEVERAL,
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
    let (a, b) = (bytes(SEVERAL, 3), bytes(SEVERAL, 4));
    let (na, nb) = (digest_bytes(&a).chunks.len(), digest_bytes(&b).chunks.len());
    let room = na.max(nb);
    assert!(na + nb > room);
    let hooks = SideHooks {
        list_budget: Some(room as u64),
        ..SideHooks::default()
    };
    let files: &[(&str, &[u8])] = &[("a", &a), ("b", &b)];
    let (mut rig, mut peer) = sender_seeded(files, archive, hooks).await;
    peer.plan(1, "a", Action::Whole).await;
    peer.plan(2, "b", Action::Whole).await;
    assert_eq!(peer.expect_list(1).await.records(), na);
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

#[tokio::test(start_paused = true)]
async fn planning_a_used_file_id_fails_the_session() {
    planning_fails_the_session(&[(1, "a"), (1, "b")], "duplicate file id 1").await;
}

#[tokio::test(start_paused = true)]
async fn planning_an_invalid_path_fails_the_session() {
    planning_fails_the_session(&[(1, "../a")], "invalid path").await;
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
