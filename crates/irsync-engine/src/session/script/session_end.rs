//! The end of a session ("The session on the receiver" and "The session
//! on the sender" in `book/src/reference/protocol.md`): `--paranoid`'s
//! final re-check, `-H`'s link check and `SessionDone`, against a
//! scripted peer.

use irsync_proto::v1::{file_ack::Status, plan_item::Action, receiver_frame, SessionDone};

use super::{archive, bytes, sender_seeded, FakeReceiver, Rig, SEVERAL};
use crate::session::engine::RoleOpts;
use crate::session::SideHooks;

/// An archive run with `--paranoid`.
fn paranoid(o: &mut RoleOpts) {
    archive(o);
    o.settle = true;
}

/// Places file `file_id` as a receiver that holds every chunk: an empty
/// request, `MayPlace`, the verdict (unchanged), `FileAck DONE`.
async fn place(peer: &mut FakeReceiver, file_id: u64) {
    peer.need(file_id, 1, &[]).await;
    peer.may_place(file_id, 1).await;
    let v = expect_sent!(peer, PlaceVerdict);
    assert!(!v.changed, "{v:?}");
    peer.ack(file_id, Status::Done).await;
}

/// A `--paranoid` sender with these source files, its listing over, and
/// `a` planned as file 1, listed and placed.
async fn placed(files: &[(&str, &[u8])]) -> (Rig, FakeReceiver) {
    let (rig, mut peer) = sender_seeded(files, paranoid, SideHooks::default()).await;
    peer.listing_end().await;
    peer.plan(1, "a", Action::Whole).await;
    peer.expect_list(1).await;
    place(&mut peer, 1).await;
    (rig, peer)
}

/// Rewrites source file `rel` with other bytes, of another length.
fn rewrite(rig: &Rig, rel: &str, seed: u32) -> Vec<u8> {
    let content = bytes(SEVERAL + 4096, seed);
    std::fs::write(rig.t.root().join(rel), &content).expect("rewrite");
    content
}

/// Waiting for the receiver: `Recheck` with nothing changed → only
/// `RecheckDone`, empty.
#[tokio::test(start_paused = true)]
async fn recheck_with_nothing_changed_sends_only_recheck_done() {
    let a = bytes(SEVERAL, 1);
    let (mut rig, mut peer) = placed(&[("a", &a)]).await;
    peer.recheck().await;
    let (changed, done) = peer.expect_recheck().await;
    assert!(changed.is_empty(), "{changed:?}");
    assert!(done.vanished.is_empty() && done.errors.is_empty(), "{done:?}");
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert_eq!(outcome.exit_code(), 0, "{:?}", outcome.errors);
}

/// Waiting for the receiver: `Recheck` → `RecheckChanged` for each file
/// it listed or sent that changed since: `a`, sent, and `b`, listed but
/// never planned, each with its size now.
#[tokio::test(start_paused = true)]
async fn recheck_sends_a_changed_file_again() {
    let (a, b) = (bytes(SEVERAL, 2), bytes(SEVERAL, 3));
    let (mut rig, mut peer) = placed(&[("a", &a), ("b", &b)]).await;
    let (a2, b2) = (rewrite(&rig, "a", 4), rewrite(&rig, "b", 5));
    peer.recheck().await;
    let (changed, done) = peer.expect_recheck().await;
    let got: Vec<(&[u8], u64)> = changed.iter().map(|e| (&e.path[..], e.size)).collect();
    assert_eq!(
        got,
        [(&b"a"[..], a2.len() as u64), (&b"b"[..], b2.len() as u64)]
    );
    assert!(done.vanished.is_empty() && done.errors.is_empty(), "{done:?}");
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
}

/// Waiting for the receiver: `Recheck` with `a` gone → `RecheckDone`
/// names it vanished, and so does the outcome (exit 24).
#[tokio::test(start_paused = true)]
async fn recheck_counts_a_vanished_file() {
    let a = bytes(SEVERAL, 6);
    let (mut rig, mut peer) = placed(&[("a", &a)]).await;
    std::fs::remove_file(rig.t.root().join("a")).expect("remove a");
    peer.recheck().await;
    let (changed, done) = peer.expect_recheck().await;
    assert!(changed.is_empty(), "{changed:?}");
    assert_eq!(done.vanished, [b"a".to_vec()]);
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert_eq!(outcome.vanished.len(), 1, "{:?}", outcome.vanished);
    assert_eq!(outcome.vanished[0].as_bytes(), b"a");
    assert_eq!(outcome.exit_code(), 24);
}

/// (none): a `PlanItem` for a file the re-check sent again is admitted,
/// its retry already used: a hash mismatch gives it up.
#[tokio::test(start_paused = true)]
async fn a_plan_after_recheck_changed_has_no_retry() {
    let a = bytes(SEVERAL, 7);
    let (mut rig, mut peer) = placed(&[("a", &a)]).await;
    let a2 = rewrite(&rig, "a", 8);
    peer.recheck().await;
    let (changed, _) = peer.expect_recheck().await;
    assert_eq!(changed.len(), 1, "{changed:?}");
    peer.plan(2, "a", Action::Whole).await;
    let list = peer.expect_list(2).await;
    assert_eq!(list.start.stat.as_ref().expect("a stat").size, a2.len() as u64);
    peer.ack(2, Status::HashMismatch).await;
    let e = expect_sent!(peer, SourceError);
    assert_eq!(e.file_id, 2);
    assert_eq!(e.message, "whole-file hash mismatch (after retry)");
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(
        outcome.errors.iter().any(|(p, _)| p.as_bytes() == b"a"),
        "{:?}",
        outcome.errors
    );
}

/// A sender with `opts`, its listing over, that gets `frames`: the
/// session fails with an `Error` whose message contains `why`.
async fn fails(opts: fn(&mut RoleOpts), frames: Vec<receiver_frame::Msg>, why: &str) {
    let a = bytes(SEVERAL, 9);
    let (mut rig, mut peer) = sender_seeded(&[("a", &a)], opts, SideHooks::default()).await;
    peer.listing_end().await;
    for f in frames {
        peer.send(f).await;
    }
    let (e, err) = peer.failed(&mut rig).await;
    assert!(e.message.contains(why), "{e:?}");
    assert!(format!("{err:#}").contains(why), "{err:#}");
}

fn recheck() -> receiver_frame::Msg {
    receiver_frame::Msg::Recheck(irsync_proto::v1::Recheck {})
}

fn done() -> receiver_frame::Msg {
    receiver_frame::Msg::Done(SessionDone::default())
}

/// Any state: `Recheck` without `--paranoid` → protocol error.
#[tokio::test(start_paused = true)]
async fn recheck_without_paranoid_fails() {
    fails(archive, vec![recheck()], "Recheck without --paranoid").await;
}

/// Any state: a second `Recheck` → protocol error.
#[tokio::test(start_paused = true)]
async fn a_second_recheck_fails() {
    fails(paranoid, vec![recheck(), recheck()], "a second Recheck").await;
}

/// Waiting for the receiver: `SessionDone` before `Recheck`, with
/// `--paranoid` → protocol error.
#[tokio::test(start_paused = true)]
async fn session_done_before_recheck_fails() {
    fails(paranoid, vec![done()], "without the final re-check").await;
}

/// The rig with `--paranoid`: [`FakeReceiver::finish`] does the re-check
/// itself, and the role still ends.
#[tokio::test(start_paused = true)]
async fn finish_does_the_recheck_itself() {
    let a = bytes(SEVERAL, 10);
    let (mut rig, peer) = placed(&[("a", &a)]).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert_eq!(outcome.exit_code(), 0, "{:?}", outcome.errors);
}
