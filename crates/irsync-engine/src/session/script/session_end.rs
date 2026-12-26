//! The end of a session ("The session on the receiver" and "The session
//! on the sender" in `book/src/reference/protocol.md`): `--paranoid`'s
//! final re-check, `-H`'s link check and `SessionDone`, against a
//! scripted peer.

use std::time::Duration;

use irsync_proto::v1::{
    file_ack::Status, link_changed::Name, plan_item::Action, receiver_frame, sender_frame,
    CheckLink, CheckLinksEnd, LinkChanged, LinksChecked, PathError, RecheckChanged, RecheckDone,
    SessionDone, SourceError, SourceStat,
};

use super::{
    archive, bytes, receiver, receiver_seeded, sender_incomplete, sender_linked, sender_seeded,
    FakeReceiver, FakeSender, Rig, SEVERAL,
};
use crate::session::engine::{PeerError, RoleOpts, TransportError};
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
    assert!(
        done.vanished.is_empty() && done.errors.is_empty(),
        "{done:?}"
    );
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
    assert!(
        done.vanished.is_empty() && done.errors.is_empty(),
        "{done:?}"
    );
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
    assert_eq!(
        list.start.stat.as_ref().expect("a stat").size,
        a2.len() as u64
    );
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

/// The rig with `--paranoid`: a `Recheck` the test sent with `send` is
/// not sent again by [`FakeReceiver::finish`].
#[tokio::test(start_paused = true)]
async fn finish_knows_a_recheck_sent_directly() {
    let a = bytes(SEVERAL, 11);
    let (mut rig, mut peer) = placed(&[("a", &a)]).await;
    peer.send(receiver_frame::Msg::Recheck(irsync_proto::v1::Recheck {}))
        .await;
    peer.expect_recheck().await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert_eq!(outcome.exit_code(), 0, "{:?}", outcome.errors);
}

/// The rig with `-H`: [`FakeReceiver::finish`] ends the link check
/// itself, and the role still ends.
#[tokio::test(start_paused = true)]
async fn finish_does_the_link_check_itself() {
    let (mut rig, peer, _) = linked(&["b"]).await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert_eq!(outcome.exit_code(), 0, "{:?}", outcome.errors);
}

/// An archive run with `-H`: hard links kept, and checked before they
/// are made.
fn hard_links(o: &mut RoleOpts) {
    archive(o);
    o.preserve.hard_links = true;
    o.check_links = true;
}

/// A `-H` sender with source file `a` and these other names of it, its
/// listing over, and `a` planned as file 1 and listed: the rig, the
/// receiver and the stat `a` was hashed under (its list's), which the
/// receiver asks about each name with.
async fn linked(names: &[&str]) -> (Rig, FakeReceiver, SourceStat) {
    let a = bytes(SEVERAL, 20);
    let links: Vec<(&str, &str)> = names.iter().map(|n| (*n, "a")).collect();
    let (rig, mut peer) =
        sender_linked(&[("a", &a)], &links, hard_links, SideHooks::default()).await;
    peer.listing_end().await;
    peer.plan(1, "a", Action::Whole).await;
    let want = peer.expect_list(1).await.start.stat.expect("a stat");
    place(&mut peer, 1).await;
    (rig, peer, want)
}

/// Replaces name `rel` with a file of its own, of other bytes.
fn unlink(rig: &Rig, rel: &str, seed: u32) {
    let p = rig.t.root().join(rel);
    std::fs::remove_file(&p).expect("remove the name");
    std::fs::write(&p, bytes(SEVERAL + 4096, seed)).expect("write the name");
}

/// Checking links: `CheckLink` for a name that is still the file it was
/// hashed as → no answer; `CheckLinksEnd` → only `LinksChecked`.
#[tokio::test(start_paused = true)]
async fn check_link_for_an_unchanged_name_answers_nothing() {
    let (mut rig, mut peer, want) = linked(&["b"]).await;
    peer.check_link("b", want).await;
    peer.check_links_end().await;
    assert!(peer.expect_links_checked().await.is_empty());
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
}

/// Checking links: a name that is now a regular file of its own →
/// `LinkChanged` with its entry; its `PlanItem` is then admitted once,
/// with no retry left, and a second one is a protocol error.
#[tokio::test(start_paused = true)]
async fn check_link_for_a_name_now_its_own_file_sends_its_entry() {
    let (mut rig, mut peer, want) = linked(&["b"]).await;
    unlink(&rig, "b", 21);
    peer.check_link("b", want).await;
    peer.check_links_end().await;
    let got = peer.expect_links_checked().await;
    let [Name::Entry(e)] = &got[..] else {
        panic!("expected b's entry, got {got:?}");
    };
    assert_eq!((&e.path[..], e.size), (&b"b"[..], SEVERAL as u64 + 4096));
    peer.plan(2, "b", Action::Whole).await;
    peer.expect_list(2).await;
    peer.ack(2, Status::HashMismatch).await;
    let e = expect_sent!(peer, SourceError);
    assert_eq!(e.message, "whole-file hash mismatch (after retry)");
    peer.plan(3, "b", Action::Whole).await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains("protocol error"), "{e:?}");
}

/// Checking links: a name that is gone → `LinkChanged` with the name,
/// failed.
#[tokio::test(start_paused = true)]
async fn check_link_for_a_name_gone_sends_failed() {
    let (mut rig, mut peer, want) = linked(&["b"]).await;
    std::fs::remove_file(rig.t.root().join("b")).expect("remove b");
    peer.check_link("b", want).await;
    peer.check_links_end().await;
    let got = peer.expect_links_checked().await;
    assert!(
        matches!(&got[..], [Name::Failed(p)] if p == b"b"),
        "{got:?}"
    );
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

/// Checking links: several names, then `CheckLinksEnd` → an answer for
/// each, in order, and `LinksChecked` after the last. `c` is still a
/// name of `a`, but taking `b` and `d` off `a` moved its change time
/// (and link count): no longer the file `a` was hashed as, it goes back
/// with its entry too.
#[tokio::test(start_paused = true)]
async fn check_links_end_answers_the_rest_then_links_checked() {
    let (mut rig, mut peer, want) = linked(&["b", "c", "d"]).await;
    // NTFS stamps change times with the system clock's tick (about 16 ms),
    // and some Linux file systems coarsely too: wait past it, so taking a
    // name off `a` moves its change time.
    std::thread::sleep(std::time::Duration::from_millis(40));
    unlink(&rig, "b", 22);
    std::fs::remove_file(rig.t.root().join("d")).expect("remove d");
    for n in ["b", "c", "d"] {
        peer.check_link(n, want).await;
    }
    peer.check_links_end().await;
    let got = peer.expect_links_checked().await;
    assert!(
        matches!(&got[..], [Name::Entry(b), Name::Entry(c), Name::Failed(d)]
            if b.path == b"b" && c.path == b"c" && d == b"d"),
        "{got:?}"
    );
    peer.finish(&mut rig).await.expect("the role ends cleanly");
}

fn check_link(path: &[u8], want: Option<SourceStat>) -> receiver_frame::Msg {
    receiver_frame::Msg::CheckLink(CheckLink {
        path: path.to_vec(),
        want,
    })
}

fn links_end() -> receiver_frame::Msg {
    receiver_frame::Msg::CheckLinksEnd(CheckLinksEnd {})
}

fn any_stat() -> Option<SourceStat> {
    Some(SourceStat::default())
}

/// Any state: `CheckLink` without `-H` → protocol error.
#[tokio::test(start_paused = true)]
async fn check_link_without_dash_h_fails() {
    fails(
        archive,
        vec![check_link(b"a", any_stat())],
        "CheckLink without -H",
    )
    .await;
}

/// Any state: `CheckLinksEnd` without `-H` → protocol error.
#[tokio::test(start_paused = true)]
async fn check_links_end_without_dash_h_fails() {
    fails(archive, vec![links_end()], "CheckLinksEnd without -H").await;
}

/// Checking links: `CheckLink` after `CheckLinksEnd` → protocol error.
#[tokio::test(start_paused = true)]
async fn check_link_after_the_end_fails() {
    let frames = vec![links_end(), check_link(b"a", any_stat())];
    fails(hard_links, frames, "CheckLink after CheckLinksEnd").await;
}

/// Checking links: `CheckLink` without a stat → protocol error.
#[tokio::test(start_paused = true)]
async fn check_link_without_a_path_or_stat_fails() {
    let why = "CheckLink without a path or a stat";
    fails(hard_links, vec![check_link(b"a", None)], why).await;
}

/// Checking links: a second `CheckLinksEnd` → protocol error.
#[tokio::test(start_paused = true)]
async fn a_second_check_links_end_fails() {
    fails(
        hard_links,
        vec![links_end(), links_end()],
        "a second CheckLinksEnd",
    )
    .await;
}

/// Checking links: `CheckLink` with a path that is no path inside a tree
/// → protocol error; one with a name this system cannot hold (on Windows,
/// `a:b`) → protocol error, naming why.
#[tokio::test(start_paused = true)]
async fn check_link_with_an_invalid_path_fails() {
    let frames = vec![check_link(b"../a", any_stat())];
    fails(hard_links, frames, "CheckLink without a path or a stat").await;
    if matches!(
        crate::platform::Platform::CURRENT,
        crate::platform::Platform::Windows
    ) {
        let frames = vec![check_link(b"a:b", any_stat())];
        fails(hard_links, frames, "CheckLink with an invalid path").await;
    }
}

/// Any state: `CheckLink` with a path longer than any `PlanItem` may
/// name → protocol error, before anything else is looked at.
#[tokio::test(start_paused = true)]
async fn check_link_with_a_too_long_path_fails() {
    let long = vec![b'x'; 64 * 1024 + 1];
    let why = "CheckLink with a path of 65537 bytes";
    fails(archive, vec![check_link(&long, any_stat())], why).await;
}

/// Waiting for the receiver: `SessionDone` before `CheckLinksEnd`, with
/// `-H` → protocol error.
#[tokio::test(start_paused = true)]
async fn session_done_before_check_links_end_fails() {
    fails(hard_links, vec![done()], "without the link check (-H)").await;
}

/// `--paranoid` and `-H`.
fn paranoid_links(o: &mut RoleOpts) {
    hard_links(o);
    o.settle = true;
}

/// Any state: `CheckLink` or `CheckLinksEnd` before `RecheckDone`, with
/// `--paranoid` → protocol error (#823): links are checked after the
/// re-check, as a file it sends again may be a link's target.
#[tokio::test(start_paused = true)]
async fn link_frames_before_recheck_done_fail() {
    let frames = vec![check_link(b"a", any_stat())];
    fails(paranoid_links, frames, "CheckLink before RecheckDone").await;
    let why = "CheckLinksEnd before RecheckDone";
    fails(paranoid_links, vec![links_end()], why).await;
}

fn plan_a() -> receiver_frame::Msg {
    receiver_frame::Msg::Plan(irsync_proto::v1::PlanItem {
        file_id: 1,
        path: b"a".to_vec(),
        action: Action::Whole as i32,
        ..Default::default()
    })
}

/// Any state: `SessionDone` with a file still in flight → protocol error
/// (#823).
#[tokio::test(start_paused = true)]
async fn session_done_with_a_file_in_flight_fails() {
    fails(
        archive,
        vec![plan_a(), done()],
        "SessionDone with files in flight",
    )
    .await;
}

fn totals() -> receiver_frame::Msg {
    receiver_frame::Msg::ResumeTotals(irsync_proto::v1::ResumeTotals::default())
}

/// Any state: `ResumeTotals` twice, or after a `PlanItem` → protocol error
/// (#823).
#[tokio::test(start_paused = true)]
async fn resume_totals_twice_or_late_fails() {
    let why = "ResumeTotals twice, or after a PlanItem";
    fails(archive, vec![totals(), totals()], why).await;
    fails(archive, vec![plan_a(), totals()], why).await;
}

/// Waiting for the receiver: its own listing ends incomplete → the
/// session goes on, and ends with that error.
#[tokio::test(start_paused = true)]
async fn an_incomplete_listing_from_the_receiver_is_an_error() {
    let a = bytes(SEVERAL, 30);
    let (mut rig, mut peer) = sender_incomplete(&[("a", &a)], archive, SideHooks::default()).await;
    peer.listing_end().await;
    let outcome = peer.finish(&mut rig).await.expect("the role ends cleanly");
    assert!(
        outcome
            .errors
            .iter()
            .any(|(p, m)| p.as_bytes().is_empty() && m == "the receiver's listing is incomplete"),
        "{:?}",
        outcome.errors
    );
}

/// Waiting for the receiver: `SessionDone` → the role ends, with the
/// receiver's errors and the paths it deleted.
#[tokio::test(start_paused = true)]
async fn session_done_brings_the_receivers_errors_and_deletions() {
    let a = bytes(SEVERAL, 31);
    let (mut rig, mut peer) = sender_seeded(&[("a", &a)], archive, SideHooks::default()).await;
    peer.listing_end().await;
    let done = SessionDone {
        errors: vec![PathError {
            path: b"x".to_vec(),
            message: "boom".into(),
        }],
        deleted_paths: vec![b"old".to_vec()],
        ..SessionDone::default()
    };
    let outcome = peer
        .finish_with(&mut rig, done)
        .await
        .expect("the role ends cleanly");
    assert!(
        outcome
            .errors
            .iter()
            .any(|(p, m)| p.as_bytes() == b"x" && m == "receiver: boom"),
        "{:?}",
        outcome.errors
    );
    let deleted: Vec<&[u8]> = outcome.deleted.iter().map(|p| p.as_bytes()).collect();
    assert_eq!(deleted, [&b"old"[..]]);
}

/// Any state: `Error` from the receiver → the session ends with it. (The
/// sender still sends an `Error` of its own, "peer error: …", on the way
/// out; the book does not say either way, so the test does not hold it to
/// one.)
#[tokio::test(start_paused = true)]
async fn an_error_from_the_receiver_ends_the_session() {
    let (mut rig, mut peer, _) = linked(&[]).await;
    peer.send(receiver_frame::Msg::Error(irsync_proto::v1::Error {
        message: "boom".into(),
        ..Default::default()
    }))
    .await;
    let (outcome, rest) = peer.role_end_and_rest(&mut rig).await;
    let err = outcome.expect_err("the session fails");
    assert!(
        err.downcast_ref::<PeerError>()
            .is_some_and(|e| e.0 == "boom"),
        "{err:#}"
    );
    // Not answered with an `Error` of its own: the peer has given up.
    assert!(
        !rest
            .iter()
            .any(|m| matches!(m, sender_frame::Msg::Error(_))),
        "{rest:?}"
    );
}

/// Any state: the receiver ends its control stream without `SessionDone`
/// → transport error.
#[tokio::test(start_paused = true)]
async fn the_receiver_ending_its_stream_is_a_transport_error() {
    let (mut rig, mut peer, _) = linked(&[]).await;
    peer.end_ctl();
    let err = peer
        .role_end(&mut rig)
        .await
        .expect_err("the session fails");
    assert!(err.downcast_ref::<TransportError>().is_some(), "{err:#}");
}

// The receiver's side.

/// A `--paranoid` receiver whose sender listed source file `a` and
/// delivered it: the rig, the sender and `a`'s file id. The receiver's
/// `Recheck` is not read yet.
async fn delivered(seed: u32) -> (Rig, FakeSender, u64) {
    let (rig, mut peer) = receiver(paranoid, SideHooks::default()).await;
    peer.write("a", &bytes(SEVERAL, seed));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    peer.deliver(plan.file_id, "a").await;
    (rig, peer, plan.file_id)
}

/// [`delivered`], and the receiver's `Recheck` read.
async fn rechecking(seed: u32) -> (Rig, FakeSender, u64) {
    let (rig, mut peer, id) = delivered(seed).await;
    expect_msg!(peer, Recheck);
    (rig, peer, id)
}

/// Transferring: nothing in flight or waiting, `--paranoid` → `Recheck`,
/// once and only then (Re-checking); `RecheckDone` → `SessionDone`.
#[tokio::test(start_paused = true)]
async fn once_nothing_is_in_flight_the_receiver_asks_for_the_recheck() {
    // `deliver` reads every frame of the file's path: a `Recheck` among
    // them would fail it.
    let (mut rig, mut peer, _) = delivered(40).await;
    expect_msg!(peer, Recheck);
    peer.quiet(Duration::from_millis(300)).await;
    peer.recheck_done(&[]).await;
    let (done, outcome) = peer.finish(&mut rig).await;
    assert_eq!(outcome.expect("the role ends cleanly").exit_code(), 0);
    assert_eq!(done.files_placed, 1);
}

/// Re-checking: `RecheckChanged` for a file it placed → plans it again
/// under a new file id above every earlier one (and, in the file table,
/// Placed → Planning); the new content is placed.
#[tokio::test(start_paused = true)]
async fn recheck_changed_plans_the_file_again() {
    let (mut rig, mut peer, id) = rechecking(41).await;
    let content = bytes(SEVERAL + 4096, 42);
    peer.write("a", &content);
    peer.recheck_changed("a").await;
    peer.recheck_done(&[]).await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.path, b"a");
    assert!(plan.file_id > id, "{} after {id}", plan.file_id);
    peer.deliver(plan.file_id, "a").await;
    let root = rig.t.root().to_path_buf();
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 2);
    assert_eq!(std::fs::read(root.join("a")).unwrap(), content);
}

/// Re-checking: `RecheckChanged` for a path planned as a directory, for
/// a file that failed, or for a path never listed → ignored.
#[tokio::test(start_paused = true)]
async fn recheck_changed_for_a_path_not_planned_as_a_file_is_ignored() {
    let (mut rig, mut peer) = receiver(paranoid, SideHooks::default()).await;
    peer.write("a", &bytes(1000, 43));
    std::fs::create_dir(peer.src.path().join("d")).expect("make d");
    peer.write("f", &bytes(1000, 44));
    peer.listing(vec![peer.entry("a"), peer.entry("d"), peer.entry("f")])
        .await;
    peer.end_listing().await;
    let a = expect_msg!(peer, Plan);
    let f = expect_msg!(peer, Plan);
    assert_eq!(f.path, b"f");
    peer.send(sender_frame::Msg::SourceError(SourceError {
        file_id: f.file_id,
        message: "gone".into(),
    }))
    .await;
    peer.deliver(a.file_id, "a").await;
    expect_msg!(peer, Recheck);
    let as_file = |path: &[u8]| {
        let mut e = peer.entry("a");
        e.path = path.to_vec();
        sender_frame::Msg::RecheckChanged(RecheckChanged { entry: Some(e) })
    };
    for m in [as_file(b"d"), as_file(b"f"), as_file(b"never")] {
        peer.send(m).await;
    }
    peer.quiet(Duration::from_millis(300)).await;
    peer.recheck_done(&[]).await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
}

/// Re-checking: `RecheckDone` naming a vanished file → noted (exit 24).
#[tokio::test(start_paused = true)]
async fn recheck_done_notes_vanished_files() {
    let (mut rig, mut peer, _) = rechecking(45).await;
    peer.recheck_done(&["a"]).await;
    let (_, outcome) = peer.finish(&mut rig).await;
    let outcome = outcome.expect("the role ends cleanly");
    let vanished: Vec<&[u8]> = outcome.vanished.iter().map(|p| p.as_bytes()).collect();
    assert_eq!(vanished, [&b"a"[..]]);
    assert_eq!(outcome.exit_code(), 24);
}

/// Re-checking: `RecheckDone` with files the sender could not stat →
/// errors (exit 23).
#[tokio::test(start_paused = true)]
async fn recheck_done_notes_files_it_could_not_stat() {
    let (mut rig, mut peer, _) = rechecking(46).await;
    peer.send(sender_frame::Msg::RecheckDone(RecheckDone {
        errors: vec![PathError {
            path: b"a".to_vec(),
            message: "boom".into(),
        }],
        ..RecheckDone::default()
    }))
    .await;
    let (done, outcome) = peer.finish(&mut rig).await;
    assert!(
        done.errors
            .iter()
            .any(|e| e.path == b"a" && e.message == "sender: boom"),
        "{:?}",
        done.errors
    );
    assert_eq!(outcome.expect("the role ends cleanly").exit_code(), 23);
}

/// A `--paranoid` receiver past its `Recheck` (`settle`), or with its one
/// file still in flight (Transferring), that gets `frames`: the session
/// fails with an `Error` whose message contains `why`.
async fn receiver_fails(settle: bool, frames: Vec<sender_frame::Msg>, why: &str) {
    let (mut rig, mut peer) = if settle {
        let (rig, peer, _) = rechecking(47).await;
        (rig, peer)
    } else {
        let (rig, mut peer) = receiver(paranoid, SideHooks::default()).await;
        peer.write("a", &bytes(1000, 47));
        peer.listing(vec![peer.entry("a")]).await;
        peer.end_listing().await;
        expect_msg!(peer, Plan);
        (rig, peer)
    };
    for f in frames {
        peer.send(f).await;
    }
    let (e, err) = peer.failed(&mut rig).await;
    assert!(e.message.contains(why), "{e:?}");
    assert!(format!("{err:#}").contains(why), "{err:#}");
}

fn changed(entry: Option<irsync_proto::v1::FileEntry>) -> sender_frame::Msg {
    sender_frame::Msg::RecheckChanged(RecheckChanged { entry })
}

/// Re-checking: a second `RecheckChanged` for one path → protocol error.
#[tokio::test(start_paused = true)]
async fn a_second_recheck_changed_for_one_path_fails() {
    let (mut rig, mut peer, _) = rechecking(48).await;
    peer.recheck_changed("a").await;
    peer.recheck_changed("a").await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(
        e.message.contains("a second RecheckChanged for one path"),
        "{e:?}"
    );
}

/// Re-checking: `RecheckChanged` without an entry, or with a
/// directory's → protocol error.
#[tokio::test(start_paused = true)]
async fn recheck_changed_without_a_regular_entry_fails() {
    let why = "RecheckChanged without a regular file's entry";
    receiver_fails(true, vec![changed(None)], why).await;
    let root = irsync_proto::v1::FileEntry {
        kind: irsync_proto::v1::file_entry::Kind::Directory as i32,
        path: b"a".to_vec(),
        ..Default::default()
    };
    receiver_fails(true, vec![changed(Some(root))], why).await;
}

/// Re-checking: `RecheckChanged` with a path that is no path inside a tree
/// → protocol error.
#[tokio::test(start_paused = true)]
async fn recheck_changed_with_an_invalid_path_fails() {
    let e = irsync_proto::v1::FileEntry {
        kind: irsync_proto::v1::file_entry::Kind::Regular as i32,
        path: b"../a".to_vec(),
        ..Default::default()
    };
    let why = "RecheckChanged with an invalid path";
    receiver_fails(true, vec![changed(Some(e))], why).await;
}

/// Any state but Done: `RecheckChanged` outside Re-checking → protocol
/// error.
#[tokio::test(start_paused = true)]
async fn recheck_changed_outside_the_recheck_fails() {
    let e = irsync_proto::v1::FileEntry {
        kind: irsync_proto::v1::file_entry::Kind::Regular as i32,
        path: b"a".to_vec(),
        ..Default::default()
    };
    let why = "RecheckChanged outside the final re-check";
    receiver_fails(false, vec![changed(Some(e))], why).await;
}

/// Any state but Done: `RecheckDone` outside Re-checking → protocol
/// error.
#[tokio::test(start_paused = true)]
async fn recheck_done_outside_the_recheck_fails() {
    let done = sender_frame::Msg::RecheckDone(RecheckDone::default());
    let why = "RecheckDone outside the final re-check";
    receiver_fails(false, vec![done], why).await;
}

/// The number of names destination file `rel` has.
fn nlink(rig: &Rig, rel: &str) -> u32 {
    let rel = crate::fs::paths::RelPath::new(rel.as_bytes()).expect("a relative path");
    crate::fs::meta::lstat_entry(rig.t.root(), &rel)
        .expect("stat a destination file")
        .nlink
}

/// A receiver with `opts` whose sender lists source file `a` and these
/// other names of it, as `-H` lists them (hard links to `a`), and plans
/// `a` alone: the rig, the sender and `a`'s `PlanItem`.
async fn links_listed(
    opts: fn(&mut RoleOpts),
    names: &[&str],
    seed: u32,
) -> (Rig, FakeSender, irsync_proto::v1::PlanItem) {
    let (rig, mut peer) = receiver(opts, SideHooks::default()).await;
    peer.write("a", &bytes(SEVERAL, seed));
    let mut entries = vec![peer.entry("a")];
    for n in names {
        peer.hard_link(n, "a");
        entries.push(peer.link_entry(n, "a"));
    }
    entries[0].nlink = names.len() as u32 + 1;
    peer.listing(entries).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.path, b"a");
    (rig, peer, plan)
}

/// [`links_listed`] with `-H`, `a` delivered and the receiver's
/// `CheckLink`s and `CheckLinksEnd` read: the rig, the sender and the
/// `want` of each `CheckLink`, by name.
async fn link_check(names: &[&str], seed: u32) -> (Rig, FakeSender, Vec<(Vec<u8>, SourceStat)>) {
    let (rig, peer, asked, _) = link_check_sent(names, seed).await;
    (rig, peer, asked)
}

/// [`link_check`], with the stat `a`'s chunk list carried.
async fn link_check_sent(
    names: &[&str],
    seed: u32,
) -> (Rig, FakeSender, Vec<(Vec<u8>, SourceStat)>, SourceStat) {
    let (rig, mut peer, plan) = links_listed(hard_links, names, seed).await;
    let list = peer.chunk_list(plan.file_id, "a");
    let stat = match &list.msgs[0] {
        sender_frame::Msg::ChunkListStart(s) => s.stat.expect("a stat"),
        other => panic!("expected ChunkListStart, got {other:?}"),
    };
    peer.deliver_list(plan.file_id, &list).await;
    let asked = asks(&mut peer).await;
    (rig, peer, asked, stat)
}

/// The receiver's `CheckLink`s up to its `CheckLinksEnd`: name and `want`.
async fn asks(peer: &mut FakeSender) -> Vec<(Vec<u8>, SourceStat)> {
    let mut asked = Vec::new();
    loop {
        match peer.recv().await {
            receiver_frame::Msg::CheckLink(c) => asked.push((c.path, c.want.expect("a stat"))),
            receiver_frame::Msg::CheckLinksEnd(_) => return asked,
            other => panic!("expected CheckLink or CheckLinksEnd, got {other:?}"),
        }
    }
}

/// Transferring: nothing in flight or waiting, `-H` → a `CheckLink` for
/// each link to a file sent in this session, with the stat its target's
/// chunk list carried, then `CheckLinksEnd` (Checking links).
#[tokio::test(start_paused = true)]
async fn once_nothing_is_in_flight_the_receiver_asks_about_each_link() {
    let (mut rig, mut peer, asked, want) = link_check_sent(&["b", "c"], 50).await;
    assert_eq!(asked, [(b"b".to_vec(), want), (b"c".to_vec(), want)]);
    peer.links_checked().await;
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
}

/// Transferring: a link whose target was up to date (not sent in this
/// session) → not asked about; `CheckLinksEnd` alone.
#[tokio::test(start_paused = true)]
async fn a_link_to_a_file_not_sent_is_not_asked_about() {
    let content = bytes(10_000, 51);
    let seed: &[(&str, &[u8])] = &[("a", &content)];
    let (mut rig, mut peer) = receiver_seeded(seed, hard_links, SideHooks::default()).await;
    peer.write("a", &content);
    peer.same_mtime("a", &rig.t.root().join("a"));
    peer.hard_link("b", "a");
    let mut a = peer.entry("a");
    a.nlink = 2;
    peer.listing(vec![a, peer.link_entry("b", "a")]).await;
    peer.end_listing().await;
    assert!(asks(&mut peer).await.is_empty());
    peer.links_checked().await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 0);
    assert_eq!(nlink(&rig, "a"), 2);
}

/// Transferring: a link whose target failed → not asked about; the link
/// fails in the link pass.
#[tokio::test(start_paused = true)]
async fn a_link_to_a_failed_file_is_not_asked_about() {
    let (mut rig, mut peer, plan) = links_listed(hard_links, &["b"], 52).await;
    peer.send(sender_frame::Msg::SourceError(SourceError {
        file_id: plan.file_id,
        message: "gone".into(),
    }))
    .await;
    assert!(asks(&mut peer).await.is_empty());
    peer.links_checked().await;
    let (done, _) = peer.finish(&mut rig).await;
    assert!(
        done.errors.iter().any(|e| e.path == b"b"),
        "{:?}",
        done.errors
    );
}

/// Transferring: a link whose target was placed, then sent again after
/// the re-check, and failed then → not asked about; the link fails.
#[tokio::test(start_paused = true)]
async fn a_link_to_a_file_that_failed_when_sent_again_is_not_asked_about() {
    fn both(o: &mut RoleOpts) {
        hard_links(o);
        o.settle = true;
    }
    let (mut rig, mut peer, plan) = links_listed(both, &["b"], 60).await;
    peer.deliver(plan.file_id, "a").await;
    expect_msg!(peer, Recheck);
    peer.recheck_changed("a").await;
    peer.recheck_done(&[]).await;
    let again = expect_msg!(peer, Plan);
    peer.send(sender_frame::Msg::SourceError(SourceError {
        file_id: again.file_id,
        message: "gone".into(),
    }))
    .await;
    assert!(asks(&mut peer).await.is_empty());
    peer.links_checked().await;
    let (done, _) = peer.finish(&mut rig).await;
    assert!(
        done.errors.iter().any(|e| e.path == b"b"),
        "{:?}",
        done.errors
    );
}

/// `--paranoid` and `-H`: `Recheck` first; the `CheckLink`s only once
/// `RecheckDone` is in (Re-checked → Checking links).
#[tokio::test(start_paused = true)]
async fn with_paranoid_the_recheck_comes_first() {
    fn both(o: &mut RoleOpts) {
        hard_links(o);
        o.settle = true;
    }
    let (mut rig, mut peer, plan) = links_listed(both, &["b"], 53).await;
    peer.deliver(plan.file_id, "a").await;
    expect_msg!(peer, Recheck);
    peer.quiet(Duration::from_millis(300)).await;
    peer.recheck_done(&[]).await;
    assert_eq!(asks(&mut peer).await.len(), 1);
    peer.links_checked().await;
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
}

/// Checking links: `LinksChecked` → the links are made (Links checked,
/// then Finishing): `a` and `b` are one file.
#[tokio::test(start_paused = true)]
async fn links_checked_lets_the_links_be_made() {
    let (mut rig, mut peer, asked) = link_check(&["b"], 54).await;
    assert_eq!(asked.len(), 1);
    peer.links_checked().await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    assert_eq!((nlink(&rig, "a"), nlink(&rig, "b")), (2, 2));
}

/// Checking links: `LinkChanged` with a regular file's entry → the name is
/// not linked but planned and sent as a file of its own.
#[tokio::test(start_paused = true)]
async fn link_changed_with_an_entry_sends_the_name_as_a_file() {
    let (mut rig, mut peer, _) = link_check(&["b"], 55).await;
    std::fs::remove_file(peer.src.path().join("b")).expect("unlink b");
    let content = bytes(SEVERAL + 4096, 56);
    peer.write("b", &content);
    peer.link_changed_entry("b").await;
    peer.links_checked().await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.path, b"b");
    peer.deliver(plan.file_id, "b").await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    assert_eq!(std::fs::read(rig.t.root().join("b")).unwrap(), content);
    assert_eq!((nlink(&rig, "a"), nlink(&rig, "b")), (1, 1));
}

/// Checking links: `LinkChanged` `failed` → the name is not linked; it
/// fails in the link pass.
#[tokio::test(start_paused = true)]
async fn link_changed_failed_leaves_the_name_unlinked() {
    let (mut rig, mut peer, _) = link_check(&["b"], 57).await;
    peer.link_changed_failed("b").await;
    peer.links_checked().await;
    let (done, _) = peer.finish(&mut rig).await;
    assert!(
        done.errors
            .iter()
            .any(|e| e.path == b"b" && e.message.contains("changed during the sync")),
        "{:?}",
        done.errors
    );
    assert!(!rig.t.root().join("b").exists());
    assert_eq!(nlink(&rig, "a"), 1);
}

/// A `-H` receiver past its `CheckLinksEnd` (name `b` asked about), or
/// (`!checking`) with `a` still in flight, that gets `frames`: the
/// session fails with an `Error` whose message contains `why`.
async fn link_check_fails(checking: bool, frames: Vec<sender_frame::Msg>, why: &str) {
    let (mut rig, mut peer) = if checking {
        let (rig, peer, _) = link_check(&["b"], 58).await;
        (rig, peer)
    } else {
        let (rig, peer, _) = links_listed(hard_links, &["b"], 58).await;
        (rig, peer)
    };
    for f in frames {
        peer.send(f).await;
    }
    let (e, err) = peer.failed(&mut rig).await;
    assert!(e.message.contains(why), "{e:?}");
    assert!(format!("{err:#}").contains(why), "{err:#}");
}

fn link_changed(name: Option<Name>) -> sender_frame::Msg {
    sender_frame::Msg::LinkChanged(LinkChanged { name })
}

fn failed(rel: &str) -> sender_frame::Msg {
    link_changed(Some(Name::Failed(rel.as_bytes().to_vec())))
}

/// Checking links: `LinkChanged` for a name not being linked → protocol
/// error.
#[tokio::test(start_paused = true)]
async fn link_changed_for_a_name_not_being_linked_fails() {
    let why = "LinkChanged for a name not being linked";
    link_check_fails(true, vec![failed("zzz")], why).await;
}

/// Checking links: a second `LinkChanged` for one name → protocol error:
/// a second `failed`; an entry after a `failed`; or anything after its
/// entry, which took it off the names being linked.
#[tokio::test(start_paused = true)]
async fn a_second_link_changed_for_one_name_fails() {
    let why = "a second LinkChanged for one name";
    link_check_fails(true, vec![failed("b"), failed("b")], why).await;
    let (mut rig, mut peer, _) = link_check(&["b"], 59).await;
    peer.link_changed_failed("b").await;
    peer.link_changed_entry("b").await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains(why), "{e:?}");
    let (mut rig, mut peer, _) = link_check(&["b"], 59).await;
    peer.link_changed_entry("b").await;
    peer.link_changed_failed("b").await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains("for a name not being linked"), "{e:?}");
}

/// Checking links: `LinkChanged` with an entry of another kind, without
/// a name, or with an invalid path → protocol error.
#[tokio::test(start_paused = true)]
async fn link_changed_with_another_kind_fails() {
    let dir = irsync_proto::v1::FileEntry {
        kind: irsync_proto::v1::file_entry::Kind::Directory as i32,
        path: b"b".to_vec(),
        ..Default::default()
    };
    let frames = vec![link_changed(Some(Name::Entry(dir)))];
    link_check_fails(true, frames, "LinkChanged with an entry of another kind").await;
    link_check_fails(true, vec![link_changed(None)], "LinkChanged without a name").await;
    let why = "LinkChanged with an invalid path";
    link_check_fails(true, vec![failed("../b")], why).await;
}

/// Any state but Done: `LinkChanged` outside Checking links → protocol
/// error.
#[tokio::test(start_paused = true)]
async fn link_changed_outside_the_check_fails() {
    let why = "LinkChanged outside the link check";
    link_check_fails(false, vec![failed("b")], why).await;
}

/// Any state but Done: `LinksChecked` outside Checking links → protocol
/// error.
#[tokio::test(start_paused = true)]
async fn links_checked_outside_the_check_fails() {
    let m = sender_frame::Msg::LinksChecked(LinksChecked {});
    link_check_fails(false, vec![m], "LinksChecked outside the link check").await;
}

/// Any state but Done: `Error` from the sender → the session ends with
/// it.
#[tokio::test(start_paused = true)]
async fn an_error_from_the_sender_ends_the_session() {
    let (mut rig, mut peer, _) = links_listed(archive, &[], 61).await;
    peer.send(sender_frame::Msg::Error(irsync_proto::v1::Error {
        message: "boom".into(),
        ..Default::default()
    }))
    .await;
    let (outcome, rest) = peer.role_end_and_rest(&mut rig).await;
    let err = outcome.expect_err("the session fails");
    assert!(
        err.downcast_ref::<PeerError>()
            .is_some_and(|e| e.0 == "boom"),
        "{err:#}"
    );
    // Not answered with an `Error` of its own: the peer has given up.
    assert!(
        !rest
            .iter()
            .any(|m| matches!(m, receiver_frame::Msg::Error(_))),
        "{rest:?}"
    );
}

/// Any state but Done: the sender ends its control stream without the
/// session being over → transport error.
#[tokio::test(start_paused = true)]
async fn the_sender_ending_its_stream_is_a_transport_error() {
    let (mut rig, mut peer, _) = links_listed(archive, &[], 62).await;
    peer.end_ctl();
    let err = peer
        .role_end(&mut rig)
        .await
        .expect_err("the session fails");
    assert!(err.downcast_ref::<TransportError>().is_some(), "{err:#}");
}
