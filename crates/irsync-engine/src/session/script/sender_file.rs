//! The sender's file states ("A file on the sender" in
//! `book/src/reference/protocol.md`), one test per row, against a scripted
//! receiver.

use std::time::Duration;

use irsync_proto::chunk::digest_bytes;
use irsync_proto::v1::{file_ack::Status, plan_item::Action};

use super::{archive, bytes, sender, sender_seeded, SEVERAL};
use crate::session::SideHooks;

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
