//! A whole-file hash mismatch: the receiver verified every chunk, but the
//! hash folded from them is not the one the chunk list gave. The receiver
//! answers `FileAck HASH_MISMATCH` and keeps the `.part`; the sender offers
//! the file once more with a fresh chunk list. A second mismatch gives the
//! file up with exit 23 (#807).
//!
//! The sender's frame hook spoils the whole-file hash in `ChunkListStart`,
//! so the real check on the receiver fails as it would for a corrupted
//! write that every chunk hash missed.

mod common;

use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use common::{archive_opts, within30, Flow, Harness};
use irsync_proto::v1::file_ack::Status;
use irsync_proto::v1::receiver_frame::Msg as R;
use irsync_proto::v1::sender_frame::Msg as S;

const SIZE: usize = 1024 * 1024;

/// Deterministic pseudo-random bytes.
fn data(n: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(1);
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

/// What the run saw on the wire.
#[derive(Default)]
struct Seen {
    /// `ChunkListStart`s the sender sent.
    lists: AtomicU32,
    /// `FileAck HASH_MISMATCH`es the receiver sent.
    mismatches: AtomicU32,
}

/// Syncs a new `x.bin` (a `WHOLE` file) for `flow`, with the whole-file
/// hash of the first `spoil` chunk lists spoiled. Returns the outcome and
/// the file's content.
async fn run(
    h: &Harness,
    flow: Flow,
    spoil: u32,
    seen: Arc<Seen>,
) -> (irsync_engine::session::Outcome, Vec<u8>) {
    let content = data(SIZE, 11);
    fs::write(h.src(flow).join("x.bin"), &content).unwrap();
    let s = seen.clone();
    let sender: irsync_engine::session::SenderFrameHook = Arc::new(move |m| match m {
        S::ChunkListStart(mut c) => {
            let n = s.lists.fetch_add(1, Ordering::SeqCst) + 1;
            if n <= spoil {
                let hash = c
                    .whole_hash
                    .as_mut()
                    .expect("a WHOLE list has a whole-file hash");
                hash.bytes[0] ^= 0xff;
            }
            vec![S::ChunkListStart(c)]
        }
        m => vec![m],
    });
    let r = seen.clone();
    let receiver: irsync_engine::session::ReceiverFrameHook = Arc::new(move |m| {
        if let R::Ack(a) = &m {
            if a.status == Status::HashMismatch as i32 {
                r.mismatches.fetch_add(1, Ordering::SeqCst);
            }
        }
        vec![m]
    });
    let mut local = h.local_side();
    match flow {
        Flow::Push => {
            local.hooks.tamper_sender_frames = Some(sender);
            h.daemon.hooks.lock().unwrap().tamper_receiver_frames = Some(receiver);
        }
        Flow::Pull => {
            h.daemon.hooks.lock().unwrap().tamper_sender_frames = Some(sender);
            local.hooks.tamper_receiver_frames = Some(receiver);
        }
    }
    let out = h.run_side(&archive_opts(), flow, local).await.unwrap();
    (out, content)
}

async fn one_mismatch_is_retried_for(flow: Flow) {
    let h = Harness::new().await;
    let seen = Arc::new(Seen::default());
    let (out, content) = run(&h, flow, 1, seen.clone()).await;
    assert_eq!(out.exit_code(), 0, "{:?}", out.errors);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(seen.mismatches.load(Ordering::SeqCst), 1);
    assert_eq!(
        seen.lists.load(Ordering::SeqCst),
        2,
        "one list, then one more"
    );
    assert!(
        fs::read(h.dst(flow).join("x.bin")).unwrap() == content,
        "the placed file differs from the source"
    );
    assert!(!h.dst(flow).join(".irsync.x.bin.part").exists());
}

async fn two_mismatches_fail_for(flow: Flow) {
    let h = Harness::new().await;
    let seen = Arc::new(Seen::default());
    let (out, _) = run(&h, flow, u32::MAX, seen.clone()).await;
    assert_eq!(out.exit_code(), 23, "{:?}", out.errors);
    assert_eq!(seen.mismatches.load(Ordering::SeqCst), 2);
    assert_eq!(seen.lists.load(Ordering::SeqCst), 2, "no third list");
    // One line for the file: the receiver's "after retry" or the
    // sender's "(after retry)", whichever side reports it.
    assert_eq!(out.errors.len(), 1, "{:?}", out.errors);
    let (path, msg) = &out.errors[0];
    assert_eq!(path.as_bytes(), b"x.bin");
    assert!(msg.contains("whole-file hash mismatch"), "{msg}");
    assert!(msg.contains("after retry"), "{msg}");
    assert!(
        !h.dst(flow).join("x.bin").exists(),
        "a file that failed was placed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_mismatch_is_retried_on_push() {
    within30(one_mismatch_is_retried_for(Flow::Push)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_mismatch_is_retried_on_pull() {
    within30(one_mismatch_is_retried_for(Flow::Pull)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_mismatches_fail_with_23_on_push() {
    within30(two_mismatches_fail_for(Flow::Push)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_mismatches_fail_with_23_on_pull() {
    within30(two_mismatches_fail_for(Flow::Pull)).await;
}
