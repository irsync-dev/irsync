//! `-z`: the side that sends the file data compresses each piece (zstd),
//! on a push and on a pull, and the receiver places the same bytes.

mod common;

use std::fs;

use common::{archive_opts, assert_trees_equal, within30, Flow, Harness};

const MIB: usize = 1024 * 1024;

/// Deterministic pseudo-random bytes, which do not compress.
fn noise(n: usize, seed: u32) -> Vec<u8> {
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

/// Text-like bytes: words picked pseudo-randomly from a small list, which
/// compress to well under half.
fn text(n: usize, seed: u32) -> Vec<u8> {
    const WORDS: [&str; 16] = [
        "chunk ",
        "piece ",
        "file ",
        "stream ",
        "sender ",
        "receiver ",
        "the ",
        "a ",
        "of ",
        "resume\n",
        "network ",
        "data ",
        "bytes ",
        "hash ",
        "zstd ",
        "link ",
    ];
    let pick = noise(n, seed);
    let mut out = Vec::with_capacity(n + 16);
    let mut i = 0;
    while out.len() < n {
        out.extend_from_slice(WORDS[(pick[i] & 15) as usize].as_bytes());
        i += 1;
    }
    out.truncate(n);
    out
}

fn compress_opts() -> irsync_engine::options::SyncOptions {
    let mut o = archive_opts();
    o.compress = true;
    o
}

/// Writes a text file and a noise file into `dir`: `2 * size` bytes,
/// half of which compress.
fn fill(dir: &std::path::Path, size: usize) {
    fs::write(dir.join("text.log"), text(size, 3)).unwrap();
    fs::write(dir.join("noise.bin"), noise(size, 4)).unwrap();
}

/// With `-z` the text half crosses the network compressed and the noise
/// half as it is, in both directions; the copies are byte for byte the
/// source's.
async fn compressed(flow: Flow) {
    within30(async {
        let h = Harness::new().await;
        let size = 2 * MIB;
        fill(h.src(flow), size);
        let out = h
            .run(&compress_opts(), flow)
            .await
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.files_transferred, 2);
        assert_trees_equal(h.src(flow), h.dst(flow), &archive_opts().preserve);
        // File data is counted before compression (rsync's "Literal
        // data"); what crossed the network shows in the stream bytes.
        assert!(out.bytes_transferred >= 2 * size as u64);
        let wire = match flow {
            Flow::Push => out.bytes_sent,
            Flow::Pull => out.bytes_received,
        };
        // The noise as it is, the text at well under half.
        assert!(wire >= size as u64, "{wire} bytes: noise was shrunk?");
        assert!(
            wire < (size + size / 2) as u64,
            "{wire} bytes of file data for {} bytes",
            2 * size
        );
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_is_compressed() {
    compressed(Flow::Push).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pull_is_compressed() {
    compressed(Flow::Pull).await;
}

/// Without `-z` the same files cross the network as they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_the_flag_nothing_is_compressed() {
    within30(async {
        let flow = Flow::Pull;
        let h = Harness::new().await;
        let size = 2 * MIB;
        fill(h.src(flow), size);
        let out = h
            .run(&archive_opts(), flow)
            .await
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(out.bytes_transferred >= 2 * size as u64);
        assert!(out.bytes_received >= 2 * size as u64);
        assert_trees_equal(h.src(flow), h.dst(flow), &archive_opts().preserve);
    })
    .await;
}

/// A data stream cut short after two chunks: the receiver keeps the
/// pieces that arrived (each decompressed on its own), asks again for the
/// rest, and the file arrives whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_stream_is_re_requested_with_compression() {
    within30(async {
        let flow = Flow::Push;
        let h = Harness::new().await;
        fs::write(h.src(flow).join("big.log"), text(4 * MIB, 9)).unwrap();
        let hook = irsync_engine::data_stream::TruncateHook::once(2);
        let mut local = h.local_side();
        local.hooks.truncate_streams = Some(hook.clone());
        let out = h
            .run_side(&compress_opts(), flow, local)
            .await
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert_eq!(hook.fired(), 1, "the stream was never cut");
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_trees_equal(h.src(flow), h.dst(flow), &archive_opts().preserve);
    })
    .await;
}

/// Without `-z`, a push into an empty destination sends little more than
/// the data, as rsync's `sent` figure does (#387): the trailer counts the
/// session's frames, not QUIC's packets, which the UDP counts hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sent_counts_stream_bytes_not_udp_bytes() {
    within30(async {
        let h = Harness::new().await;
        let size = 2 * MIB;
        fill(h.src(Flow::Push), size);
        let out = h
            .run(&archive_opts(), Flow::Push)
            .await
            .unwrap_or_else(|e| panic!("{e:#}"));
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let data = 2 * size as u64;
        assert!(out.bytes_sent >= data, "{} for {data}", out.bytes_sent);
        // Per 64 KiB piece a few bytes of framing; the listing and the
        // control frames of two files are well under a KiB.
        assert!(
            out.bytes_sent < data + data / 200 + 4096,
            "{} for {data}",
            out.bytes_sent
        );
        assert!(
            out.wire_sent > out.bytes_sent,
            "UDP {} below the frames' {}",
            out.wire_sent,
            out.bytes_sent
        );
    })
    .await;
}
