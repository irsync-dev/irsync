//! The receiver's file states ("A file on the receiver" in
//! `book/src/reference/protocol.md`), one test per row, against a scripted
//! sender.

use std::time::Duration;

use irsync_proto::v1::{file_ack::Status, plan_item::Action};

use super::{
    archive, bytes, fail_at, receiver, receiver_linked, receiver_seeded, seen, verdict, Gate, List,
    SEVERAL,
};
use crate::fs::paths::RelPath;
use crate::session::SideHooks;
use crate::session::{EventLog, Step};

/// `l` with its whole-file hash spoiled.
fn spoiled(mut l: List) -> List {
    if let Some(irsync_proto::v1::sender_frame::Msg::ChunkListStart(s)) = l.msgs.first_mut() {
        s.whole_hash.as_mut().expect("a whole-file hash").bytes[0] ^= 0xff;
    }
    l
}

/// Sets the mtime of `path` to `secs` after the epoch.
fn set_mtime(path: &std::path::Path, secs: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

/// The `.part` files and other leftovers in `root`, besides `keep`.
fn leftovers(root: &std::path::Path, keep: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !keep.contains(&n.as_str()))
        .collect();
    names.sort();
    names
}

/// The rig itself: a sender that lists nothing ends the session.
#[tokio::test(start_paused = true)]
async fn an_empty_listing_ends_the_session() {
    let (mut rig, mut peer) = receiver(|_| {}, SideHooks::default()).await;
    peer.end_listing().await;
    let (done, outcome) = peer.finish(&mut rig).await;
    assert_eq!(done.files_placed, 0);
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    outcome.expect("the role ends cleanly");
}

/// The receiver's own listing is drained, so its walk never stalls.
#[tokio::test(start_paused = true)]
async fn a_receiver_with_files_of_its_own_still_ends() {
    let seed: &[(&str, &[u8])] = &[("a", b"1"), ("b", b"22"), ("c", b"333")];
    let (mut rig, mut peer) = receiver_seeded(seed, |_| {}, SideHooks::default()).await;
    peer.end_listing().await;
    let (done, outcome) = peer.finish(&mut rig).await;
    assert_eq!(done.files_placed, 0);
    outcome.expect("the role ends cleanly");
}

/// A receiver that never answers fails the test within 5 s of real time.
#[tokio::test(start_paused = true)]
#[should_panic(expected = "within 5 s")]
async fn the_rig_fails_fast_when_the_receiver_is_silent() {
    let (_rig, mut peer) = receiver(|_| {}, SideHooks::default()).await;
    let m = peer.recv().await;
    // It has nothing to say before the sender's listing ends; a frame here
    // fails the test with another message.
    panic!("unexpected {m:?}");
}

/// Planning: `WHOLE` is decided → `PlanItem` (Requested); then every
/// state of a plain transfer, through Placed: `NeedChunks` for every chunk,
/// `MayPlace`, and once the verdict is in, `FileAck DONE` and the list's
/// room back in `ListRoom`.
#[tokio::test(start_paused = true)]
async fn planning_whole_file_goes_to_placed() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    let content = bytes(SEVERAL, 1);
    peer.write("a", &content);
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.path, b"a");
    assert_eq!(plan.action, Action::Whole as i32);
    let list = peer.chunk_list(plan.file_id, "a");
    let n = list.digest.chunks.len() as u32;
    assert!(n > 1, "a file of several chunks");
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    assert_eq!(need.file_id, plan.file_id);
    assert_eq!(need.list, 1);
    assert_eq!(need.chunk_idx, (0..n).collect::<Vec<_>>());
    assert!(need.held.is_empty());
    peer.data(plan.file_id, &list.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    assert_eq!(may.file_id, plan.file_id);
    peer.send(verdict(plan.file_id, may.gen, false)).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(
        (ack.file_id, ack.status),
        (plan.file_id, Status::Done as i32)
    );
    assert_eq!(ack.matched, 0);
    assert!(!ack.in_place, "a transferred file");
    let room = expect_msg!(peer, ListRoom);
    assert_eq!(room.records, u64::from(n));
    let root = rig.t.root().to_path_buf();
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
    assert_eq!(std::fs::read(root.join("a")).unwrap(), content);
    assert_eq!(leftovers(&root, &["a"]), Vec::<String>::new());
}

/// Planning: the content is up to date → nothing is sent (Up to date).
#[tokio::test(start_paused = true)]
async fn planning_up_to_date_sends_nothing() {
    let content = bytes(10_000, 2);
    let seed: &[(&str, &[u8])] = &[("a", &content)];
    let (mut rig, mut peer) = receiver_seeded(seed, archive, SideHooks::default()).await;
    peer.write("a", &content);
    peer.same_mtime("a", &rig.t.root().join("a"));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let (done, outcome) = peer.finish(&mut rig).await;
    let o = outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 0);
    assert_eq!(o.files_skipped, 1);
}

/// The session's counts for the metrics grow as the receiver works, so a
/// session that fails still has them (#1203): an entry counts as listed
/// once planned, a file as skipped once found up to date, and as created
/// only once placed.
#[tokio::test(start_paused = true)]
async fn the_metrics_counts_grow_as_the_work_is_done() {
    use crate::session::counts::Counts;
    let same = bytes(10_000, 3);
    let seed: &[(&str, &[u8])] = &[("a", &same)];
    let (mut rig, mut peer) = receiver_seeded(seed, archive, SideHooks::default()).await;
    peer.write("a", &same);
    peer.same_mtime("a", &rig.t.root().join("a"));
    peer.write("b", &bytes(1000, 4));
    peer.listing(vec![peer.entry("a"), peer.entry("b")]).await;
    peer.end_listing().await;
    let counts = rig.t.ctx.busy.clone();
    // The two files and the root.
    let listed = crate::scan::ListStats {
        reg: 2,
        dir: 1,
        ..Default::default()
    };
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.path, b"b");
    assert_eq!(
        counts.counts.get(),
        Counts::new(&listed, 1, 0),
        "not placed yet"
    );
    let list = peer.chunk_list(plan.file_id, "b");
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    peer.data(plan.file_id, &list.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(plan.file_id, may.gen, false)).await;
    expect_msg!(peer, Ack);
    expect_msg!(peer, ListRoom);
    let placed = Counts::new(&listed, 1, 1).with_transferred(1);
    assert_eq!(counts.counts.get(), placed, "placed");
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(counts.counts.get(), placed);
}

/// Planning: this is a dry run → nothing is sent (Up to date), and
/// nothing is written.
#[tokio::test(start_paused = true)]
async fn planning_a_dry_run_sends_nothing() {
    let (mut rig, mut peer) = receiver(
        |o| {
            archive(o);
            o.dry_run = true;
        },
        SideHooks::default(),
    )
    .await;
    peer.write("a", &bytes(1000, 70));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let root = rig.t.root().to_path_buf();
    let (done, outcome) = peer.finish(&mut rig).await;
    let o = outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 0);
    // Only a file already up to date counts as skipped; this one would be
    // sent.
    assert_eq!(o.files_skipped, 0);
    assert!(!root.join("a").exists());
}

/// Planning: only the metadata differs → it is applied; nothing is sent
/// (Up to date).
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn planning_metadata_only_applies_it() {
    let content = bytes(10_000, 3);
    let seed: &[(&str, &[u8])] = &[("a", &content)];
    let (mut rig, mut peer) = receiver_seeded(seed, archive, SideHooks::default()).await;
    let dest = rig.t.root().join("a");
    crate::platform::set_mode_path(&dest, 0o600).unwrap();
    peer.write("a", &content);
    let src = peer.src.path().join("a");
    crate::platform::set_mode_path(&src, 0o644).unwrap();
    peer.same_mtime("a", &dest);
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 0);
    let mode = crate::platform::mode_of(&std::fs::metadata(&dest).unwrap()) & 0o777;
    assert_eq!(mode, 0o644);
}

/// Planning: a file is requested only while fewer files than the limit are
/// in flight.
#[tokio::test(start_paused = true)]
async fn planning_waits_for_room_in_flight() {
    let hooks = SideHooks {
        max_inflight: Some(1),
        ..SideHooks::default()
    };
    let (mut rig, mut peer) = receiver(archive, hooks).await;
    peer.write("a", &bytes(1000, 4));
    peer.write("b", &bytes(1000, 5));
    peer.listing(vec![peer.entry("a"), peer.entry("b")]).await;
    peer.end_listing().await;
    let a = expect_msg!(peer, Plan);
    assert_eq!(a.path, b"a");
    peer.quiet(Duration::from_millis(300)).await;
    peer.deliver(a.file_id, "a").await;
    let b = expect_msg!(peer, Plan);
    assert_eq!(b.path, b"b");
    peer.deliver(b.file_id, "b").await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 2);
}

/// Opening: `DELTA`, and the destination already holds the content →
/// an empty `NeedChunks`, then `MayPlace` (Confirming); settled in place
/// once the verdict is in.
#[tokio::test(start_paused = true)]
async fn opening_delta_identical_settles_after_the_verdict() {
    let content = bytes(SEVERAL, 6);
    let seed: &[(&str, &[u8])] = &[("a", &content)];
    let (mut rig, mut peer) = receiver_seeded(seed, archive, SideHooks::default()).await;
    let dest = rig.t.root().join("a");
    peer.write("a", &content);
    set_mtime(&peer.src.path().join("a"), 2_000_000_000);
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.action, Action::Delta as i32);
    let list = peer.chunk_list(plan.file_id, "a");
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    assert!(need.chunk_idx.is_empty(), "{need:?}");
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(plan.file_id, may.gen, false)).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::Done as i32);
    assert_eq!(ack.matched, content.len() as u64);
    assert!(ack.in_place, "an identical file is left in place");
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        list.digest.chunks.len() as u64
    );
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    // Settled in place: no file was transferred.
    assert_eq!(done.files_placed, 0);
    let mtime = std::fs::metadata(&dest).unwrap().modified().unwrap();
    assert_eq!(
        mtime,
        std::time::UNIX_EPOCH + Duration::from_secs(2_000_000_000)
    );
}

/// Opening: `DELTA`, the destination holds the content but has a second
/// link → not settled in place (its metadata would reach the other name):
/// the file is rebuilt and placed under `a` alone.
#[tokio::test(start_paused = true)]
async fn opening_delta_identical_with_two_links_is_rebuilt() {
    let content = bytes(SEVERAL, 7);
    let seed: &[(&str, &[u8])] = &[("a", &content)];
    let (mut rig, mut peer) =
        receiver_linked(seed, &[("b", "a")], archive, SideHooks::default()).await;
    let root = rig.t.root().to_path_buf();
    let before = std::fs::metadata(root.join("b"))
        .unwrap()
        .modified()
        .unwrap();
    peer.write("a", &content);
    set_mtime(&peer.src.path().join("a"), 2_000_000_000);
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.action, Action::Delta as i32);
    peer.deliver(plan.file_id, "a").await;
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(std::fs::read(root.join("a")).unwrap(), content);
    let b = RelPath::new(b"b").unwrap();
    let b_entry = crate::fs::meta::lstat_entry(&root, &b).expect("stat b");
    assert_eq!(b_entry.nlink, 1, "a is no longer a link of b");
    let b_mtime = std::fs::metadata(root.join("b"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(b_mtime, before, "b keeps its own metadata");
}

/// Opening: every chunk is already there, adopted from earlier progress →
/// an empty `NeedChunks` (Verifying). The earlier progress is a `.part`
/// kept after a first whole-file hash mismatch (Verifying: the first
/// mismatch → `HASH_MISMATCH`, Requested).
#[tokio::test(start_paused = true)]
async fn opening_adopted_chunks_go_straight_to_verifying() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    peer.write("a", &bytes(SEVERAL, 7));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    let first = spoiled(peer.chunk_list(plan.file_id, "a"));
    peer.send_list(&first).await;
    let need = expect_msg!(peer, Need);
    peer.data(plan.file_id, &first.digest, &need.chunk_idx)
        .await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::HashMismatch as i32);
    peer.quiet(Duration::from_millis(300)).await;
    let second = peer.chunk_list(plan.file_id, "a");
    peer.send_list(&second).await;
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.list, 2);
    assert!(need.chunk_idx.is_empty(), "{need:?}");
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(plan.file_id, may.gen, false)).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::Done as i32);
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        second.digest.chunks.len() as u64
    );
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
}

/// Opening: `DELTA` with chunks missing → only the changed chunks are
/// asked for (Receiving); the rest come from the old file.
#[tokio::test(start_paused = true)]
async fn delta_asks_only_for_changed_chunks() {
    let old = bytes(4 * 1024 * 1024, 8);
    let mut new = old.clone();
    for b in &mut new[2 * 1024 * 1024..2 * 1024 * 1024 + 4096] {
        *b ^= 0x5a;
    }
    let seed: &[(&str, &[u8])] = &[("a", &old)];
    let (mut rig, mut peer) = receiver_seeded(seed, archive, SideHooks::default()).await;
    peer.write("a", &new);
    set_mtime(&peer.src.path().join("a"), 2_000_000_000);
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.action, Action::Delta as i32);
    let list = peer.chunk_list(plan.file_id, "a");
    let n = list.digest.chunks.len();
    peer.send_list(&list).await;
    let (asked, may) = peer.serve(plan.file_id, &list.digest).await;
    assert!(!asked.is_empty() && asked.len() < n, "{asked:?} of {n}");
    peer.send(verdict(plan.file_id, may.gen, false)).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::Done as i32);
    assert_eq!(expect_msg!(peer, ListRoom).records, n as u64);
    let root = rig.t.root().to_path_buf();
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(std::fs::read(root.join("a")).unwrap(), new);
}

/// Opening: another writer holds the `.part` (for 60 s; here, as the hook
/// sets, 100 ms) → `FileAck WRITE_ERROR`, "part file busy" (Failed).
#[tokio::test(start_paused = true)]
async fn opening_a_busy_part_fails_the_file() {
    let hooks = SideHooks {
        part_busy_wait: Some(Duration::from_millis(100)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer) = receiver(archive, hooks).await;
    peer.write("a", &bytes(1000, 9));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    let part = std::fs::File::create(rig.t.root().join(".irsync.a.part")).unwrap();
    crate::platform::try_lock_file(&part).expect("lock the .part");
    let list = peer.chunk_list(plan.file_id, "a");
    peer.send_list(&list).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::WriteError as i32);
    assert!(ack.message.contains(crate::part_file::PART_BUSY), "{ack:?}");
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        list.digest.chunks.len() as u64
    );
    drop(part);
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 0);
}

/// Opening: the open fails for another reason → `FileAck WRITE_ERROR`
/// (Failed).
#[tokio::test(start_paused = true)]
async fn opening_fails_for_another_reason() {
    let hooks = SideHooks {
        fail: Some(fail_at(Step::Open)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer) = receiver(archive, hooks).await;
    peer.write("a", &bytes(1000, 10));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    let list = peer.chunk_list(plan.file_id, "a");
    peer.send_list(&list).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::WriteError as i32);
    assert!(ack.message.starts_with("opening partial file"), "{ack:?}");
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        list.digest.chunks.len() as u64
    );
    let (done, _) = peer.finish(&mut rig).await;
    assert_eq!(done.files_placed, 0);
}

/// Opening: the open ends, but a newer chunk list arrived meanwhile → this
/// writer is dropped and the newer list opened. And: Opening..Placing, a
/// new list is complete → kept, the latest only.
#[tokio::test(start_paused = true)]
async fn opening_a_newer_list_reopens_for_it() {
    let (gate, hold) = Gate::hold(Step::Open);
    let log = EventLog::default();
    let hooks = SideHooks {
        hold: Some(hold),
        events: Some(log.clone()),
        ..SideHooks::default()
    };
    let (mut rig, mut peer) = receiver(archive, hooks).await;
    peer.write("a", &bytes(SEVERAL, 11));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    peer.send_list(&peer.chunk_list(plan.file_id, "a")).await;
    gate.reached().await;
    peer.write("a", &bytes(SEVERAL, 12));
    peer.send_list(&peer.chunk_list(plan.file_id, "a")).await;
    let latest = bytes(SEVERAL, 13);
    peer.write("a", &latest);
    let third = peer.chunk_list(plan.file_id, "a");
    peer.send_list(&third).await;
    // The receiver has taken all three lists while the first opens.
    seen(&log, "part:a", 3).await;
    gate.open();
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.list, 3);
    peer.data(plan.file_id, &third.digest, &need.chunk_idx)
        .await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(plan.file_id, may.gen, false)).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::Done as i32);
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        third.digest.chunks.len() as u64
    );
    let root = rig.t.root().to_path_buf();
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(std::fs::read(root.join("a")).unwrap(), latest);
}

/// A file of exactly three chunks of the source's `rel`: list, plan and
/// the first `NeedChunks` (Receiving).
async fn receiving(hooks: SideHooks, seed: u32) -> (super::Rig, super::FakeSender, u64, List) {
    let (rig, mut peer) = receiver(archive, hooks).await;
    peer.write("a", &bytes(SEVERAL, seed));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    let list = peer.chunk_list(plan.file_id, "a");
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    assert_eq!(need.chunk_idx.len(), list.digest.chunks.len());
    (rig, peer, plan.file_id, list)
}

/// Receiving: every chunk is written and verified → no more data streams
/// for the file are taken (Verifying): one sent after stops at once, with
/// code 0.
#[tokio::test(start_paused = true)]
async fn receiving_all_chunks_moves_to_verifying() {
    let (gate, _, mut rig, mut peer, id, list) = held_at(Step::Verify, 20).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    gate.reached().await;
    assert_eq!(peer.data_answer(id, &list.digest, 0).await, Some(0));
    gate.open();
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    // Placed: the index records the file with the list's whole-file hash.
    let e = indexed(&rig, "a").expect("an index record for a");
    assert_eq!(e.digest.expect("a digest").hash, list.digest.hash);
}

/// Receiving: every data stream has ended with a chunk still missing → it
/// is asked for again, with the bytes already held.
#[tokio::test(start_paused = true)]
async fn receiving_missing_chunks_are_asked_again_with_held() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 21).await;
    let last = list.digest.chunks.len() as u32 - 1;
    peer.data(id, &list.digest, &(0..last).collect::<Vec<_>>())
        .await;
    peer.data_short(id, &list.digest, last, 1000).await;
    let need = expect_msg!(peer, Need);
    assert_eq!(need.chunk_idx, vec![last]);
    assert_eq!(need.held.get(&last), Some(&1000));
    peer.data_from(id, &list.digest, last, 1000).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
}

/// Receiving: a chunk whose bytes do not match its hash is not a write
/// error: it is asked for again.
#[tokio::test(start_paused = true)]
async fn receiving_wrong_bytes_are_asked_again() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 22).await;
    let last = list.digest.chunks.len() as u32 - 1;
    peer.data(id, &list.digest, &(0..last).collect::<Vec<_>>())
        .await;
    peer.data_wrong(id, &list.digest, last).await;
    let need = expect_msg!(peer, Need);
    assert_eq!(need.chunk_idx, vec![last]);
    peer.data(id, &list.digest, &[last]).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
}

/// Receiving: still missing after 3 re-requests → `FileAck WRITE_ERROR`,
/// "incomplete after retries" (Failed).
#[tokio::test(start_paused = true)]
async fn receiving_gives_up_after_three_rerequests() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 23).await;
    let last = list.digest.chunks.len() as u32 - 1;
    peer.data(id, &list.digest, &(0..last).collect::<Vec<_>>())
        .await;
    peer.data_short(id, &list.digest, last, 0).await;
    for _ in 0..3 {
        let need = expect_msg!(peer, Need);
        assert_eq!(need.chunk_idx, vec![last]);
        peer.data_short(id, &list.digest, last, 0).await;
    }
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::WriteError as i32);
    assert_eq!(ack.message, "incomplete after retries");
    expect_msg!(peer, ListRoom);
    let (done, _) = peer.finish(&mut rig).await;
    assert!(
        done.errors.iter().any(|e| e.path == b"a"),
        "{:?}",
        done.errors
    );
}

/// Receiving: writing a chunk fails (a disk error) → `FileAck
/// WRITE_ERROR` (Failed).
#[tokio::test(start_paused = true)]
async fn receiving_a_write_error_fails_the_file() {
    let hooks = SideHooks {
        fail: Some(fail_at(Step::Write)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, id, list) = receiving(hooks, 24).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::WriteError as i32, "{ack:?}");
    expect_msg!(peer, ListRoom);
    let (done, _) = peer.finish(&mut rig).await;
    assert_eq!(done.files_placed, 0);
}

/// Receiving: a new chunk list is complete → the writer is closed and the
/// file opened for the new list (Opening, then Receiving again).
#[tokio::test(start_paused = true)]
async fn receiving_a_new_list_reopens() {
    let (mut rig, mut peer, id, _) = receiving(SideHooks::default(), 25).await;
    let new = bytes(SEVERAL, 26);
    peer.write("a", &new);
    let second = peer.chunk_list(id, "a");
    peer.send_list(&second).await;
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.list, 2);
    peer.data(id, &second.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let root = rig.t.root().to_path_buf();
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(std::fs::read(root.join("a")).unwrap(), new);
}

/// Verifying: `MayPlace` carries the number of the list it is about: a
/// later list's `MayPlace` has a higher one. (Confirming: `PlaceVerdict`,
/// changed → Requested, on the way.)
#[tokio::test(start_paused = true)]
async fn verifying_sends_may_place_with_the_list_number() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 30).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    let first = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, first.gen, true)).await;
    peer.quiet(Duration::from_millis(300)).await;
    let second = peer.chunk_list(id, "a");
    peer.send_list(&second).await;
    let (need, _) = expect_after_room!(peer, Need);
    peer.data(id, &second.digest, &need.chunk_idx).await;
    let again = expect_msg!(peer, MayPlace);
    assert!(again.gen > first.gen, "{first:?} then {again:?}");
    peer.send(verdict(id, again.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
}

/// A receiver holding files at `step`, logging its events, with one file
/// in Receiving (see [`receiving`]).
async fn held_at(
    step: Step,
    seed: u32,
) -> (Gate, EventLog, super::Rig, super::FakeSender, u64, List) {
    let (gate, hold) = Gate::hold(step);
    let log = EventLog::default();
    let hooks = SideHooks {
        hold: Some(hold),
        events: Some(log.clone()),
        ..SideHooks::default()
    };
    let (rig, peer, id, list) = receiving(hooks, seed).await;
    (gate, log, rig, peer, id, list)
}

/// Verifying: the `.part` is verified, but a newer list has started → the
/// `.part` is deleted and the newer list opened: every chunk is asked
/// for again, and no `MayPlace` goes out for the old list.
#[tokio::test(start_paused = true)]
async fn verifying_a_newer_list_drops_the_verified_part() {
    let (gate, log, mut rig, mut peer, id, list) = held_at(Step::Verify, 31).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    gate.reached().await;
    let second = peer.chunk_list(id, "a");
    peer.send_list(&second).await;
    seen(&log, "part:a", 2).await;
    gate.open();
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.list, 2);
    assert_eq!(need.chunk_idx, all);
    peer.data(id, &second.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
}

/// Verifying: the whole-file hash does not match a second time →
/// `HASH_MISMATCH` and the error recorded (Failed).
#[tokio::test(start_paused = true)]
async fn verifying_a_second_mismatch_fails_the_file() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 33).await;
    drop(list);
    let first = spoiled(peer.chunk_list(id, "a"));
    let all: Vec<u32> = (0..first.digest.chunks.len() as u32).collect();
    // The list already sent was a good one: this test sends spoiled ones.
    peer.send_list(&first).await;
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.chunk_idx, all);
    peer.data(id, &first.digest, &all).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::HashMismatch as i32);
    peer.send_list(&spoiled(peer.chunk_list(id, "a"))).await;
    let (need, _) = expect_after_room!(peer, Need);
    assert!(
        need.chunk_idx.is_empty(),
        "the kept .part is adopted: {need:?}"
    );
    let (ack, _) = expect_after_room!(peer, Ack);
    assert_eq!(ack.status, Status::HashMismatch as i32);
    expect_msg!(peer, ListRoom);
    let root = rig.t.root().to_path_buf();
    let (done, _) = peer.finish(&mut rig).await;
    assert!(
        done.errors.iter().any(|e| e.path == b"a"),
        "{:?}",
        done.errors
    );
    assert!(!root.join("a").exists());
}

/// Verifying: the check fails for another reason → `FileAck WRITE_ERROR`
/// (Failed).
#[tokio::test(start_paused = true)]
async fn verifying_fails_for_another_reason() {
    let hooks = SideHooks {
        fail: Some(fail_at(Step::Verify)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, id, list) = receiving(hooks, 34).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::WriteError as i32, "{ack:?}");
    expect_msg!(peer, ListRoom);
    let (done, _) = peer.finish(&mut rig).await;
    assert_eq!(done.files_placed, 0);
}

/// The receiver's index record of `rel`.
fn indexed(rig: &super::Rig, rel: &str) -> Option<crate::index::IndexEntry> {
    let key = rig.t.ctx.key(&RelPath::new(rel.as_bytes()).unwrap());
    rig.t.ctx.index().read(|r| r.get_entry(&key)).unwrap()
}

/// Whether the receiver's index holds a progress record for `rel`.
fn progress_recorded(rig: &super::Rig, rel: &str) -> bool {
    let key = rig.t.ctx.key(&RelPath::new(rel.as_bytes()).unwrap());
    rig.t
        .ctx
        .index()
        .read(|r| r.partial(&key))
        .unwrap()
        .is_some()
}

/// The `.part` of `a` in `root`.
fn part_of_a(rig: &super::Rig) -> std::path::PathBuf {
    rig.t.root().join(".irsync.a.part")
}

/// Confirming: `PlaceVerdict`, unchanged, about the current list → placed:
/// the verified `.part` waits until then and is renamed into place.
#[tokio::test(start_paused = true)]
async fn confirming_unchanged_starts_placing() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 40).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    let may = expect_msg!(peer, MayPlace);
    assert!(part_of_a(&rig).exists());
    assert!(!rig.t.root().join("a").exists());
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    assert!(!part_of_a(&rig).exists());
    assert!(rig.t.root().join("a").exists());
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
}

/// Confirming: `PlaceVerdict`, changed → the verified `.part` is deleted
/// and the file waits for a new list (Requested), which it then fetches
/// whole.
#[tokio::test(start_paused = true)]
async fn confirming_changed_waits_for_a_new_list() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 41).await;
    // The last chunk comes over 2 s after the others, so the writer
    // records its progress: the verdict below must drop that record too.
    let last = list.digest.chunks.len() as u32 - 1;
    peer.data(id, &list.digest, &(0..last).collect::<Vec<_>>())
        .await;
    peer.data_short(id, &list.digest, last, 1000).await;
    assert_eq!(expect_msg!(peer, Need).chunk_idx, vec![last]);
    tokio::time::advance(Duration::from_secs(3)).await;
    peer.data_from(id, &list.digest, last, 1000).await;
    let may = expect_msg!(peer, MayPlace);
    assert!(progress_recorded(&rig, "a"), "progress is recorded");
    peer.send(verdict(id, may.gen, true)).await;
    peer.quiet(Duration::from_millis(300)).await;
    assert!(!part_of_a(&rig).exists());
    assert!(
        !progress_recorded(&rig, "a"),
        "the progress record is dropped"
    );
    let new = bytes(SEVERAL, 42);
    peer.write("a", &new);
    let second = peer.chunk_list(id, "a");
    peer.send_list(&second).await;
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.list, 2);
    assert_eq!(need.chunk_idx.len(), second.digest.chunks.len());
    peer.data(id, &second.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let root = rig.t.root().to_path_buf();
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(std::fs::read(root.join("a")).unwrap(), new);
}

/// Confirming: `PlaceVerdict`, changed, for a destination that already
/// holds the content → it is let go, untouched, until a new list comes.
#[tokio::test(start_paused = true)]
async fn confirming_changed_on_an_identical_destination_lets_it_go() {
    let content = bytes(SEVERAL, 43);
    let seed: &[(&str, &[u8])] = &[("a", &content)];
    let (mut rig, mut peer) = receiver_seeded(seed, archive, SideHooks::default()).await;
    let dest = rig.t.root().join("a");
    let before = std::fs::metadata(&dest).unwrap().modified().unwrap();
    peer.write("a", &content);
    set_mtime(&peer.src.path().join("a"), 2_000_000_000);
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let id = expect_msg!(peer, Plan).file_id;
    peer.send_list(&peer.chunk_list(id, "a")).await;
    assert!(expect_msg!(peer, Need).chunk_idx.is_empty());
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, true)).await;
    peer.quiet(Duration::from_millis(300)).await;
    assert_eq!(
        std::fs::metadata(&dest).unwrap().modified().unwrap(),
        before
    );
    let second = peer.chunk_list(id, "a");
    peer.send_list(&second).await;
    let (need, _) = expect_after_room!(peer, Need);
    assert!(need.chunk_idx.is_empty(), "{need:?}");
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    let after = std::fs::metadata(&dest).unwrap().modified().unwrap();
    assert_eq!(
        after,
        std::time::UNIX_EPOCH + Duration::from_secs(2_000_000_000)
    );
}

/// Confirming: `PlaceVerdict`, either answer, but a newer list has started
/// → as for changed, then the newer list opens: no `FileAck DONE` for the
/// old one.
async fn a_newer_list_wins_over_the_verdict(changed: bool, seed: u32) {
    let log = EventLog::default();
    let hooks = SideHooks {
        events: Some(log.clone()),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, id, list) = receiving(hooks, seed).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    let may = expect_msg!(peer, MayPlace);
    let new = bytes(SEVERAL, seed + 1);
    peer.write("a", &new);
    let second = peer.chunk_list(id, "a");
    peer.send_list(&second).await;
    seen(&log, "part:a", 2).await;
    peer.send(verdict(id, may.gen, changed)).await;
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.list, 2);
    peer.data(id, &second.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let root = rig.t.root().to_path_buf();
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(std::fs::read(root.join("a")).unwrap(), new);
}

#[tokio::test(start_paused = true)]
async fn confirming_a_newer_list_wins_over_an_unchanged_verdict() {
    a_newer_list_wins_over_the_verdict(false, 44).await;
}

#[tokio::test(start_paused = true)]
async fn confirming_a_newer_list_wins_over_a_changed_verdict() {
    a_newer_list_wins_over_the_verdict(true, 46).await;
}

/// Placing: the rename or the metadata fails → `FileAck WRITE_ERROR`
/// (Failed).
#[tokio::test(start_paused = true)]
async fn placing_failure_sends_write_error() {
    let hooks = SideHooks {
        fail: Some(fail_at(Step::Commit)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, id, list) = receiving(hooks, 48).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::WriteError as i32, "{ack:?}");
    expect_msg!(peer, ListRoom);
    let (done, _) = peer.finish(&mut rig).await;
    assert_eq!(done.files_placed, 0);
}

/// Placing, and a new list is complete meanwhile → the file is placed and
/// the list dropped: `FileAck DONE`, both lists' room back, no request.
#[tokio::test(start_paused = true)]
async fn placing_drops_a_list_that_comes_meanwhile() {
    let (gate, log, mut rig, mut peer, id, list) = held_at(Step::Commit, 49).await;
    let all: Vec<u32> = (0..list.digest.chunks.len() as u32).collect();
    peer.data(id, &list.digest, &all).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    gate.reached().await;
    peer.write("a", &bytes(SEVERAL, 50));
    let second = peer.chunk_list(id, "a");
    peer.send_list(&second).await;
    seen(&log, "part:a", 2).await;
    gate.open();
    let (ack, mut room) = expect_after_room!(peer, Ack);
    assert_eq!(ack.status, Status::Done as i32);
    room += expect_msg!(peer, ListRoom).records;
    let both = (list.digest.chunks.len() + second.digest.chunks.len()) as u64;
    assert_eq!(room, both);
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
}

/// Requested: a part of a chunk list is malformed (here a gap) →
/// `FileAck WRITE_ERROR`, and the list's room back (Failed).
#[tokio::test(start_paused = true)]
async fn requested_a_malformed_list_fails_the_file() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    peer.write("a", &bytes(SEVERAL, 60));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let id = expect_msg!(peer, Plan).file_id;
    let list = peer.chunk_list_parts(id, "a", 1);
    let total = list.digest.chunks.len() as u64;
    assert!(total >= 3);
    peer.send(list.msgs[0].clone()).await;
    // The second part skipped: the third leaves a gap.
    peer.send(list.msgs[2].clone()).await;
    let ack = expect_msg!(peer, Ack);
    assert_eq!(ack.status, Status::WriteError as i32, "{ack:?}");
    assert_eq!(expect_msg!(peer, ListRoom).records, total);
    let (done, _) = peer.finish(&mut rig).await;
    assert!(
        done.errors.iter().any(|e| e.path == b"a"),
        "{:?}",
        done.errors
    );
}

/// Requested to Placing: `WithdrawChunkList` → the list being assembled is
/// dropped and its room returned; the file goes on with a new list.
#[tokio::test(start_paused = true)]
async fn withdraw_drops_a_list_being_assembled() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    peer.write("a", &bytes(SEVERAL, 61));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let id = expect_msg!(peer, Plan).file_id;
    let parts = peer.chunk_list_parts(id, "a", 1);
    let total = parts.digest.chunks.len() as u64;
    peer.send(parts.msgs[0].clone()).await;
    peer.send(irsync_proto::v1::sender_frame::Msg::WithdrawChunkList(
        irsync_proto::v1::WithdrawChunkList { file_id: id },
    ))
    .await;
    assert_eq!(expect_msg!(peer, ListRoom).records, total);
    let list = peer.chunk_list(id, "a");
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    // A withdrawal counts against the limit on lists, not as a list.
    assert_eq!(need.list, 2);
    peer.data(id, &list.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
}

/// Requested to Placing: `SourceError` → the writer is dropped and the
/// sender's reason recorded; no `FileAck` (Given up). What it wrote stays
/// in the `.part` for a later run.
#[tokio::test(start_paused = true)]
async fn source_error_gives_the_file_up() {
    let (mut rig, mut peer, id, list) = receiving(SideHooks::default(), 62).await;
    peer.data(id, &list.digest, &[0]).await;
    peer.send(irsync_proto::v1::sender_frame::Msg::SourceError(
        irsync_proto::v1::SourceError {
            file_id: id,
            message: "gone".into(),
        },
    ))
    .await;
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        list.digest.chunks.len() as u64
    );
    // No `FileAck`: the next frame ends the session, its only file given up.
    let (done, _) = peer.finish(&mut rig).await;
    let e = done
        .errors
        .iter()
        .find(|e| e.path == b"a")
        .expect("an error for a");
    assert_eq!(e.message, "sender: gone");
    assert!(part_of_a(&rig).exists(), "the .part stays for a later run");
}

/// The rig: a file in a subfolder is sent like one at the top.
#[tokio::test(start_paused = true)]
async fn a_file_in_a_subfolder_is_delivered() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    peer.write("d/x", &bytes(1000, 65));
    peer.listing(vec![peer.entry("d"), peer.entry("d/x")]).await;
    peer.end_listing().await;
    let plan = expect_msg!(peer, Plan);
    assert_eq!(plan.path, b"d/x");
    peer.deliver(plan.file_id, "d/x").await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
}

/// The sender's `SourceError` for `file_id`.
fn gone(file_id: u64) -> irsync_proto::v1::sender_frame::Msg {
    irsync_proto::v1::sender_frame::Msg::SourceError(irsync_proto::v1::SourceError {
        file_id,
        message: "gone".into(),
    })
}

/// A receiver with `hooks` and two files planned: `a` (`SEVERAL` bytes
/// from `seed`) and `b`, which keeps the session going while `a` is given
/// up. The rig, the sender, `a`'s id and list (not sent), and `b`'s id.
async fn a_and_b(hooks: SideHooks, seed: u32) -> (super::Rig, super::FakeSender, u64, List, u64) {
    let (rig, mut peer) = receiver(archive, hooks).await;
    peer.write("a", &bytes(SEVERAL, seed));
    peer.write("b", &bytes(1000, seed + 1));
    peer.listing(vec![peer.entry("a"), peer.entry("b")]).await;
    peer.end_listing().await;
    let a = expect_msg!(peer, Plan);
    let b = expect_msg!(peer, Plan);
    assert_eq!(a.path, b"a");
    let list = peer.chunk_list(a.file_id, "a");
    (rig, peer, a.file_id, list, b.file_id)
}

/// Gives up file `id` (list `list`) while `gate` holds one of its steps,
/// then lets the step end and waits until its result is handled: for a
/// file no longer in the table, so it is ignored. Then file `b` is sent:
/// placed, with no `FileAck` for `id`, and the one error the sender's.
/// The rig, to look at the destination.
async fn given_up_while_held(
    gate: Gate,
    mut rig: super::Rig,
    mut peer: super::FakeSender,
    id: u64,
    list: &List,
    b: u64,
) -> super::Rig {
    gate.reached().await;
    peer.send(gone(id)).await;
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        list.digest.chunks.len() as u64
    );
    let before = peer.results_handled();
    gate.open();
    peer.until_results_handled(before + 1).await;
    peer.deliver(b, "b").await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 1);
    let errors: Vec<_> = done.errors.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(errors, ["sender: gone"]);
    rig
}

/// Receiving, the report held: every chunk is in, but the receiver does
/// not ask to place the file until the report goes on.
#[tokio::test(start_paused = true)]
async fn a_held_report_keeps_the_file_receiving() {
    let (gate, hold) = Gate::hold(Step::Report);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, a, list, b) = a_and_b(hooks, 86).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    peer.data(a, &list.digest, &need.chunk_idx).await;
    gate.reached().await;
    peer.quiet(Duration::from_millis(300)).await;
    gate.open();
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(a, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    peer.deliver(b, "b").await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 2);
}

/// Receiving, every chunk in, given up before the report: the report is
/// ignored.
#[tokio::test(start_paused = true)]
async fn a_late_ready_for_a_given_up_file_is_ignored() {
    let (gate, hold) = Gate::hold(Step::Report);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (rig, mut peer, a, list, b) = a_and_b(hooks, 88).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    peer.data(a, &list.digest, &need.chunk_idx).await;
    let rig = given_up_while_held(gate, rig, peer, a, &list, b).await;
    assert!(!rig.t.root().join("a").exists(), "a was placed");
}

/// Receiving, the streams ended with a chunk missing, given up before the
/// report: the report is ignored, and nothing is asked again.
#[tokio::test(start_paused = true)]
async fn a_late_drain_for_a_given_up_file_is_ignored() {
    let (gate, hold) = Gate::hold(Step::Report);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (rig, mut peer, a, list, b) = a_and_b(hooks, 90).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    let (last, rest) = need.chunk_idx.split_last().expect("chunks");
    peer.data(a, &list.digest, rest).await;
    peer.data_wrong(a, &list.digest, *last).await;
    let rig = given_up_while_held(gate, rig, peer, a, &list, b).await;
    assert!(!rig.t.root().join("a").exists(), "a was placed");
}

/// Receiving, the streams ended with a chunk missing, and the sender sends
/// that chunk anyway, unasked: the file is complete, and its writer taken
/// for checking, before the drain report is handled. The drain finds no
/// writer and asks for nothing; the file is checked and placed.
#[tokio::test(start_paused = true)]
async fn a_drain_after_the_file_is_complete_asks_for_nothing() {
    let (drained, hold_drained) = Gate::hold_only(Step::Report, 1);
    let (ready, hold_ready) = Gate::hold_only(Step::Report, 2);
    let hooks = SideHooks {
        hold: Some(Gate::both(hold_drained, hold_ready)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, a, list, b) = a_and_b(hooks, 98).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    let (last, rest) = need.chunk_idx.split_last().expect("chunks");
    peer.data(a, &list.digest, rest).await;
    peer.data_wrong(a, &list.digest, *last).await;
    drained.reached().await;
    peer.data(a, &list.digest, &[*last]).await;
    ready.reached().await;
    let before = peer.results_handled();
    drained.open();
    peer.until_results_handled(before + 1).await;
    ready.open();
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(a, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    peer.deliver(b, "b").await;
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 2);
}

/// After a newer list `newer` (number `n`, content `latest`) for `a`:
/// it is requested, sent, placed; then `b` too.
async fn newer_list_placed(
    mut rig: super::Rig,
    mut peer: super::FakeSender,
    a: u64,
    newer: &List,
    n: u32,
    latest: &[u8],
    b: u64,
) {
    let (need, _) = expect_after_room!(peer, Need);
    assert_eq!(need.list, n);
    peer.data(a, &newer.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(a, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    peer.deliver(b, "b").await;
    let root = rig.t.root().to_path_buf();
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 2);
    assert_eq!(std::fs::read(root.join("a")).unwrap(), latest);
}

/// The report for list 1 held, list 1 replaced by list 2 meanwhile: the
/// late report is ignored, and list 2 is received and placed.
async fn late_report_for_an_older_list(drained: bool, seed: u32) {
    let (gate, hold) = Gate::hold(Step::Report);
    let log = EventLog::default();
    let hooks = SideHooks {
        hold: Some(hold),
        events: Some(log.clone()),
        ..SideHooks::default()
    };
    let (rig, mut peer, a, list, b) = a_and_b(hooks, seed).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    if drained {
        let (last, rest) = need.chunk_idx.split_last().expect("chunks");
        peer.data(a, &list.digest, rest).await;
        peer.data_wrong(a, &list.digest, *last).await;
    } else {
        peer.data(a, &list.digest, &need.chunk_idx).await;
    }
    gate.reached().await;
    let latest = bytes(SEVERAL, seed + 50);
    peer.write("a", &latest);
    let newer = peer.chunk_list(a, "a");
    peer.send_list(&newer).await;
    // The receiver has moved on to list 2 before list 1's report comes.
    // Its open waits for list 1's writer, which the held report still has.
    super::seen_real(&log, "chunklist:a", 2).await;
    gate.open();
    newer_list_placed(rig, peer, a, &newer, 2, &latest, b).await;
}

/// Receiving, every chunk of list 1 in, list 2 comes before the report:
/// the report is ignored.
#[tokio::test(start_paused = true)]
async fn a_late_ready_for_an_older_list_is_ignored() {
    late_report_for_an_older_list(false, 92).await;
}

/// Receiving, list 1's streams ended with a chunk missing, list 2 comes
/// before the report: the report is ignored; nothing is asked again of
/// list 1.
#[tokio::test(start_paused = true)]
async fn a_late_drain_for_an_older_list_is_ignored() {
    late_report_for_an_older_list(true, 94).await;
}

/// Verifying, a whole-file hash mismatch, and a newer list came while the
/// check ran: no `HASH_MISMATCH`, which the sender would take as one of the
/// newer list (#811); the newer list is received and placed.
#[tokio::test(start_paused = true)]
async fn a_mismatch_with_a_newer_list_waiting_goes_on_with_it() {
    let (gate, hold) = Gate::hold(Step::Verify);
    let log = EventLog::default();
    let hooks = SideHooks {
        hold: Some(hold),
        events: Some(log.clone()),
        ..SideHooks::default()
    };
    let (rig, mut peer, a, list, b) = a_and_b(hooks, 96).await;
    let list = spoiled(list);
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    peer.data(a, &list.digest, &need.chunk_idx).await;
    gate.reached().await;
    let latest = bytes(SEVERAL, 146);
    peer.write("a", &latest);
    let newer = peer.chunk_list(a, "a");
    peer.send_list(&newer).await;
    // Taken while the check runs, and kept for after it.
    seen(&log, "part:a", 2).await;
    gate.open();
    // An `Ack` before the newer list's `NeedChunks` fails here.
    newer_list_placed(rig, peer, a, &newer, 2, &latest, b).await;
}

/// Opening, given up meanwhile: the open's result is ignored.
#[tokio::test(start_paused = true)]
async fn a_late_open_for_a_given_up_file_is_ignored() {
    let (gate, hold) = Gate::hold(Step::Open);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (rig, mut peer, a, list, b) = a_and_b(hooks, 80).await;
    peer.send_list(&list).await;
    let rig = given_up_while_held(gate, rig, peer, a, &list, b).await;
    assert!(!rig.t.root().join("a").exists(), "a was placed");
}

/// Verifying, given up meanwhile: the check's result is ignored.
#[tokio::test(start_paused = true)]
async fn a_late_verify_for_a_given_up_file_is_ignored() {
    let (gate, hold) = Gate::hold(Step::Verify);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (rig, mut peer, a, list, b) = a_and_b(hooks, 82).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    peer.data(a, &list.digest, &need.chunk_idx).await;
    let rig = given_up_while_held(gate, rig, peer, a, &list, b).await;
    assert!(!rig.t.root().join("a").exists(), "a was placed");
}

/// Placing (the sender has said to place the file), then `SourceError`
/// for it: a sender may not give up a file it let be placed → protocol
/// error.
#[tokio::test(start_paused = true)]
async fn a_source_error_while_placing_fails_the_session() {
    let (gate, hold) = Gate::hold(Step::Commit);
    let hooks = SideHooks {
        hold: Some(hold),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, a, list, _) = a_and_b(hooks, 84).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    peer.data(a, &list.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(a, may.gen, false)).await;
    gate.reached().await;
    peer.send(gone(a)).await;
    let (e, err) = peer.failed(&mut rig).await;
    let why = format!("SourceError for file id {a}, which is being placed");
    assert!(e.message.contains(&why), "{e:?}");
    assert!(format!("{err:#}").contains(&why), "{err:#}");
}

/// Placing (`St::Placing`): a file whose placing ends while the session
/// shuts down after a failure is placed and recorded as done, so the next
/// connection does not plan it again.
#[tokio::test(start_paused = true)]
async fn a_file_placed_while_shutting_down_is_recorded_done() {
    let (commit, hold_commit) = Gate::hold(Step::Commit);
    let (shut, hold_shut) = Gate::hold(Step::ShutDown);
    let hooks = SideHooks {
        hold: Some(Gate::both(hold_commit, hold_shut)),
        ..SideHooks::default()
    };
    let (mut rig, mut peer, a, list, _) = a_and_b(hooks, 86).await;
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    peer.data(a, &list.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(a, may.gen, false)).await;
    commit.reached().await;
    // A `SourceError` while placing fails the session; the placing ends
    // only once the main loop has stopped.
    peer.send(gone(a)).await;
    shut.reached().await;
    commit.open();
    shut.open();
    peer.failed(&mut rig).await;
    assert_eq!(
        std::fs::read(rig.t.root().join("a")).unwrap(),
        bytes(SEVERAL, 86),
        "a is placed"
    );
    let progress = stored(&rig).progress;
    assert!(progress.done_file_ids.contains(&a), "{progress:?}");
}

/// The session record the receiver stored.
fn stored(rig: &super::Rig) -> crate::session::record::SessionRecord {
    let id = rig.t.ctx.session_id;
    let row = rig
        .t
        .ctx
        .index()
        .lock()
        .unwrap()
        .load_session_by_id(&id)
        .unwrap()
        .expect("a stored session");
    crate::session::record::SessionRecord::from_row(&row).unwrap()
}

/// Any state: late events are ignored. A `PlaceVerdict` not waited for
/// (Receiving) or about another list (Confirming); after the file is
/// placed, a chunk list for it (its room goes back) and a data stream for
/// it (stopped with code 0). A second file keeps the session going.
#[tokio::test(start_paused = true)]
async fn late_events_are_ignored() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    peer.write("a", &bytes(SEVERAL, 63));
    peer.write("b", &bytes(1000, 64));
    peer.listing(vec![peer.entry("a"), peer.entry("b")]).await;
    peer.end_listing().await;
    let a = expect_msg!(peer, Plan);
    let b = expect_msg!(peer, Plan);
    assert_eq!(
        (a.path.as_slice(), b.path.as_slice()),
        (&b"a"[..], &b"b"[..])
    );
    let id = a.file_id;
    let list = peer.chunk_list(id, "a");
    peer.send_list(&list).await;
    let need = expect_msg!(peer, Need);
    // Receiving: a verdict not waited for. The receiver handles control
    // frames in order, so once `b`'s list is answered, the verdict has been
    // handled, before any of `a`'s data is sent.
    peer.send(verdict(id, 1, false)).await;
    let b_list = peer.chunk_list(b.file_id, "b");
    peer.send_list(&b_list).await;
    let b_need = expect_msg!(peer, Need);
    assert_eq!(b_need.file_id, b.file_id);
    peer.data(id, &list.digest, &need.chunk_idx).await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(id, may.gen + 7, false)).await;
    peer.quiet(Duration::from_millis(300)).await;
    peer.send(verdict(id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let late = peer.chunk_list(id, "a");
    peer.send_list(&late).await;
    assert_eq!(
        expect_msg!(peer, ListRoom).records,
        late.digest.chunks.len() as u64
    );
    assert_eq!(peer.data_answer(id, &list.digest, 0).await, Some(0));
    // A verdict, and a part of a list, for the placed file.
    peer.send(verdict(id, may.gen, false)).await;
    let parts = peer.chunk_list_parts(id, "a", 1);
    peer.send(parts.msgs[1].clone()).await;
    peer.data(b.file_id, &b_list.digest, &b_need.chunk_idx)
        .await;
    let may = expect_msg!(peer, MayPlace);
    peer.send(verdict(b.file_id, may.gen, false)).await;
    assert_eq!(expect_msg!(peer, Ack).status, Status::Done as i32);
    expect_msg!(peer, ListRoom);
    let (done, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
    assert_eq!(done.files_placed, 2);
}

/// Any state: a chunk list for a file id never planned → `Error`; the
/// session fails.
#[tokio::test(start_paused = true)]
async fn a_list_for_a_file_never_planned_fails_the_session() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    peer.write("a", &bytes(1000, 64));
    peer.send_list(&peer.chunk_list(999, "a")).await;
    let (e, err) = peer.failed(&mut rig).await;
    assert!(e.message.contains("never planned"), "{e:?}");
    assert!(format!("{err:#}").contains("never planned"), "{err:#}");
}

/// Any state: a later part of a chunk list for a file id never planned →
/// `Error`; the session fails.
#[tokio::test(start_paused = true)]
async fn a_list_part_for_a_file_never_planned_fails_the_session() {
    let (mut rig, mut peer) = receiver(archive, SideHooks::default()).await;
    peer.write("a", &bytes(SEVERAL, 67));
    let parts = peer.chunk_list_parts(999, "a", 1);
    peer.send(parts.msgs[1].clone()).await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains("never planned"), "{e:?}");
}

/// Any state: a fourth list for one file → `Error`; the session fails.
#[tokio::test(start_paused = true)]
async fn a_fourth_list_fails_the_session() {
    let (mut rig, mut peer, id, _) = receiving(SideHooks::default(), 65).await;
    for _ in 0..3 {
        peer.send_list(&peer.chunk_list(id, "a")).await;
    }
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains("more than 3 chunk lists"), "{e:?}");
}

/// Any state: a list larger than the room granted → `Error`; the session
/// fails.
#[tokio::test(start_paused = true)]
async fn a_list_beyond_the_room_fails_the_session() {
    let hooks = SideHooks {
        list_budget: Some(2),
        ..SideHooks::default()
    };
    let (mut rig, mut peer) = receiver(archive, hooks).await;
    peer.write("a", &bytes(SEVERAL, 66));
    peer.listing(vec![peer.entry("a")]).await;
    peer.end_listing().await;
    let id = expect_msg!(peer, Plan).file_id;
    peer.send_list(&peer.chunk_list(id, "a")).await;
    let (e, _) = peer.failed(&mut rig).await;
    assert!(e.message.contains("beyond the granted room"), "{e:?}");
}

/// The clock is paused and the network simulated: two minutes of waiting,
/// past QUIC's idle timeout, take far less real time, and the connection
/// outlives them.
#[tokio::test(start_paused = true)]
async fn the_clock_is_paused_and_the_network_simulated() {
    let (mut rig, mut peer) = receiver(|_| {}, SideHooks::default()).await;
    let start = std::time::Instant::now();
    tokio::time::sleep(Duration::from_secs(120)).await;
    let real = start.elapsed();
    eprintln!("120 s of the paused clock took {real:?}");
    assert!(real < Duration::from_secs(60), "{real:?}");
    peer.end_listing().await;
    let (_, outcome) = peer.finish(&mut rig).await;
    outcome.expect("the role ends cleanly");
}
