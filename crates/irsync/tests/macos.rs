//! What only a Mac receiver does, end to end: each test is a real sync
//! between two directories in one process (a daemon's export and a
//! client's tree), through the helpers in `tests/common`.
#![cfg(target_os = "macos")]

mod common;

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use common::{archive_opts, Flow, Harness};
use irsync_proto::v1::FileEntry;

async fn within60<F: std::future::Future>(f: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(60), f)
        .await
        .expect("test timed out after 60 s")
}

/// Names a Mac cannot hold (here a crafted listing: half of a UTF-16 pair,
/// as Windows sends it, and a byte that is no text) fail by themselves with
/// a plain message, and the rest arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn names_that_are_not_utf8_fail_by_themselves() {
    const BAD: [&[u8]; 2] = [b"good\xed\xb8\xafp", b"good\xff"];
    let h = Harness::new().await;
    fs::write(h.local.path().join("good"), b"good").unwrap();
    fs::write(h.local.path().join("later"), b"later").unwrap();
    let mut local = h.local_side();
    local.hooks.inject_listing = Some(Arc::new(|e: &FileEntry| {
        if e.path == b"good" {
            BAD.iter()
                .map(|p| FileEntry {
                    path: p.to_vec(),
                    ..e.clone()
                })
                .collect()
        } else {
            Vec::new()
        }
    }));
    let out = within60(h.run_side(&archive_opts(), Flow::Push, local))
        .await
        .expect("session");
    let got: Vec<(&[u8], &str)> = out
        .errors
        .iter()
        .map(|(p, m)| (p.as_bytes(), m.as_str()))
        .collect();
    assert_eq!(
        got,
        BAD.map(|p| (p, "receiver: not a valid name on this system"))
    );
    assert_eq!(fs::read(h.export.path().join("good")).unwrap(), b"good");
    assert_eq!(fs::read(h.export.path().join("later")).unwrap(), b"later");
    assert_eq!(fs::read_dir(h.export.path()).unwrap().count(), 2);
}
