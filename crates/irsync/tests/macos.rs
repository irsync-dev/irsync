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

const NFC: &str = "r\u{e9}sum\u{e9}";
const NFD: &str = "re\u{301}sume\u{301}";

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
    let h = Harness::new().await;
    for name in ["Readme", NFD, "STRASSE"] {
        fs::write(h.local.path().join(name), name).unwrap();
    }
    for run in ["first", "second"] {
        let mut local = h.local_side();
        local.hooks.inject_listing = Some(Arc::new(|e: &FileEntry| {
            // Each sorts right after the name it is the other spelling of.
            let other = match &e.path[..] {
                b"Readme" => "readme",
                b"STRASSE" => "stra\u{df}e",
                p if p == NFD.as_bytes() => NFC,
                _ => return Vec::new(),
            };
            vec![FileEntry {
                path: other.as_bytes().to_vec(),
                ..e.clone()
            }]
        }));
        let out = within60(h.run_side(&archive_opts(), Flow::Push, local))
            .await
            .expect("session");
        let mut got: Vec<(String, String)> = out
            .errors
            .iter()
            .map(|(p, m)| (String::from_utf8(p.as_bytes().to_vec()).unwrap(), m.clone()))
            .collect();
        got.sort();
        let case = "receiver: differs only by case from";
        assert_eq!(
            got,
            [
                ("readme".into(), format!("{case} Readme")),
                (
                    NFC.to_string(),
                    format!("receiver: differs only by Unicode form from {NFD}")
                ),
                ("stra\u{df}e".into(), format!("{case} STRASSE")),
            ],
            "{run}"
        );
        let mut names: Vec<String> = fs::read_dir(h.export.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["Readme", "STRASSE", NFD], "{run}");
        for name in names {
            assert_eq!(
                fs::read_to_string(h.export.path().join(&name)).unwrap(),
                name
            );
        }
    }
}
