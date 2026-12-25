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

/// Pairs of names a Mac takes for one, from a source that holds both (here
/// a crafted listing): the first arrives, the second fails against it, and
/// the next run changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_second_name_of_a_pair_fails() {
    // Each pair in a folder of its own, the name that sorts first first.
    let pairs = [
        ("a/Readme", "a/readme", "case"),
        ("b/STRASSE", "b/stra\u{df}e", "case"),
        (
            "c/re\u{301}sume\u{301}",
            "c/r\u{e9}sum\u{e9}",
            "Unicode form",
        ),
    ];
    let h = Harness::new().await;
    for (first, _, _) in pairs {
        let p = h.local.path().join(first);
        fs::create_dir(p.parent().unwrap()).unwrap();
        fs::write(p, first).unwrap();
    }
    for run in ["first", "second"] {
        let mut local = h.local_side();
        local.hooks.inject_listing = Some(Arc::new(move |e: &FileEntry| {
            pairs
                .iter()
                .filter(|(first, _, _)| e.path == first.as_bytes())
                .map(|(_, second, _)| FileEntry {
                    path: second.as_bytes().to_vec(),
                    ..e.clone()
                })
                .collect()
        }));
        let out = within60(h.run_side(&archive_opts(), Flow::Push, local))
            .await
            .expect("session");
        let got: Vec<(&[u8], String)> = out
            .errors
            .iter()
            .map(|(p, m)| (p.as_bytes(), m.clone()))
            .collect();
        let want = pairs.map(|(first, second, what)| {
            let msg = format!("receiver: differs only by {what} from {first}");
            (second.as_bytes(), msg)
        });
        assert_eq!(got, want, "{run}");
        for (first, _, _) in pairs {
            let p = h.export.path().join(first);
            let there: Vec<_> = fs::read_dir(p.parent().unwrap())
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            assert_eq!(there, std::slice::from_ref(&p), "{run}");
            assert_eq!(fs::read_to_string(p).unwrap(), first, "{run}");
        }
    }
}
