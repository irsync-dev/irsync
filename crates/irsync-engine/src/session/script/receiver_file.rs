//! The receiver's file states ("A file on the receiver" in
//! `book/src/reference/protocol.md`), one test per row, against a scripted
//! sender.

use std::time::Duration;

use super::{receiver, receiver_seeded};
use crate::session::SideHooks;

/// The rig itself: a sender that lists nothing ends the session.
#[tokio::test(start_paused = true)]
async fn an_empty_listing_ends_the_session() {
    let (rig, mut peer) = receiver(|_| {}, SideHooks::default()).await;
    peer.end_listing().await;
    let (done, outcome) = peer.finish(rig).await;
    assert_eq!(done.files_placed, 0);
    assert!(done.errors.is_empty(), "{:?}", done.errors);
    outcome.expect("the role ends cleanly");
}

/// The receiver's own listing is drained, so its walk never stalls.
#[tokio::test(start_paused = true)]
async fn a_receiver_with_files_of_its_own_still_ends() {
    let seed: &[(&str, &[u8])] = &[("a", b"1"), ("b", b"22"), ("c", b"333")];
    let (rig, mut peer) = receiver_seeded(seed, |_| {}, SideHooks::default()).await;
    peer.end_listing().await;
    let (done, outcome) = peer.finish(rig).await;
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

/// The clock is paused and the network simulated: two minutes of waiting,
/// past QUIC's idle timeout, take far less real time, and the connection
/// outlives them.
#[tokio::test(start_paused = true)]
async fn the_clock_is_paused_and_the_network_simulated() {
    let (rig, mut peer) = receiver(|_| {}, SideHooks::default()).await;
    let start = std::time::Instant::now();
    tokio::time::sleep(Duration::from_secs(120)).await;
    let real = start.elapsed();
    eprintln!("120 s of the paused clock took {real:?}");
    assert!(real < Duration::from_secs(60), "{real:?}");
    peer.end_listing().await;
    let (_, outcome) = peer.finish(rig).await;
    outcome.expect("the role ends cleanly");
}
