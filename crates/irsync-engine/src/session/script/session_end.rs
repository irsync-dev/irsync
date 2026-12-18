//! The end of a session ("The session on the receiver" and "The session
//! on the sender" in `book/src/reference/protocol.md`): `--paranoid`'s
//! final re-check, `-H`'s link check and `SessionDone`, against a
//! scripted peer.

use std::time::Duration;

use irsync_proto::v1::{
    file_ack::Status, link_changed::Name, plan_item::Action, receiver_frame, sender_frame,
    CheckLink, CheckLinksEnd, PathError, RecheckChanged, RecheckDone, SessionDone, SourceError,
    SourceStat,
};

use super::{
    archive, bytes, receiver, sender_incomplete, sender_linked, sender_seeded, FakeReceiver,
    FakeSender, Rig, SEVERAL,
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
    assert!(matches!(&got[..], [Name::Failed(p)] if p == b"b"), "{got:?}");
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
    unlink(&rig, "b", 22);
    std::fs::remove_file(rig.t.root().join("d")).expect("remove d");
    for n in ["b", "c", "d"] {
        peer.check_link(n, want.clone()).await;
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
    fails(archive, vec![check_link(b"a", any_stat())], "CheckLink without -H").await;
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
    fails(hard_links, vec![links_end(), links_end()], "a second CheckLinksEnd").await;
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
    let outcome = peer.finish_with(&mut rig, done).await.expect("the role ends cleanly");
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
    let err = peer.role_end(&mut rig).await.expect_err("the session fails");
    assert!(
        err.downcast_ref::<PeerError>().is_some_and(|e| e.0 == "boom"),
        "{err:#}"
    );
}

/// Any state: the receiver ends its control stream without `SessionDone`
/// → transport error.
#[tokio::test(start_paused = true)]
async fn the_receiver_ending_its_stream_is_a_transport_error() {
    let (mut rig, mut peer, _) = linked(&[]).await;
    peer.end_ctl();
    let err = peer.role_end(&mut rig).await.expect_err("the session fails");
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
        done.errors.iter().any(|e| e.path == b"a" && e.message == "sender: boom"),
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
    assert!(e.message.contains("a second RecheckChanged for one path"), "{e:?}");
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
