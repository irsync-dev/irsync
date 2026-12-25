//! Names a receiver's directory takes for one (`Dir::folding`), end to end:
//! real syncs onto a directory that is made to fold as a Mac's does
//! (`SideHooks::folding`). The source holds both names of a pair, so these
//! run where a directory can. The same on real volumes: `macos.rs`,
//! `volumes.rs` and `windows.rs`.
#![cfg(not(any(windows, target_os = "macos")))]

mod common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::{Flow, Harness};
use irsync_cli::cli::{Args, FromArgs};
use irsync_engine::options::SyncOptions;
use irsync_engine::platform::Folding;
use irsync_engine::session::Outcome;

const NFC: &str = "r\u{e9}sum\u{e9}";
const NFD: &str = "re\u{301}sume\u{301}";
const MAC: Folding = Folding {
    case: true,
    forms: true,
};

/// Pulls the export with `-a` and `extra` onto the client's tree, whose
/// directories fold as `folding` says.
async fn pull(h: &Harness, extra: &[&str], folding: Folding) -> Outcome {
    let mut v = vec!["irsync", "-a"];
    v.extend_from_slice(extra);
    v.extend_from_slice(&["host:m/", "dst/"]);
    let opts = SyncOptions::from_args(&Args::try_parse_from(v).unwrap());
    let mut local = h.local_side();
    local.hooks.folding = Some(folding);
    tokio::time::timeout(
        Duration::from_secs(60),
        h.run_side(&opts, Flow::Pull, local),
    )
    .await
    .expect("test timed out after 60 s")
    .expect("session")
}

fn put(root: &Path, files: &[(&str, &str)]) {
    for (p, c) in files {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }
}

/// The names in `dir` with the contents of each file, sorted.
fn held(dir: &Path) -> Vec<(String, String)> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| {
            let text = fs::read_to_string(e.path()).unwrap_or_else(|_| "(dir)".into());
            (e.file_name().into_string().unwrap(), text)
        })
        .collect();
    v.sort();
    v
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

fn errors(out: &Outcome) -> Vec<(String, String)> {
    out.errors
        .iter()
        .map(|(p, m)| (String::from_utf8(p.as_bytes().to_vec()).unwrap(), m.clone()))
        .collect()
}

/// The second name of a pair fails by itself, naming the first, and the
/// first stays as it is, on this run and on the next.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_second_name_of_a_pair_fails() {
    let h = Harness::new().await;
    put(
        h.export.path(),
        &[
            ("Readme", "upper"),
            ("readme", "lower"),
            (NFC, "nfc"),
            (NFD, "nfd"),
        ],
    );
    for run in ["first", "second"] {
        let out = pull(&h, &["--delete"], MAC).await;
        assert_eq!(
            errors(&out),
            [
                ("readme".into(), "differs only by case from Readme".into()),
                (
                    NFC.to_string(),
                    format!("differs only by Unicode form from {NFD}")
                ),
            ],
            "{run}"
        );
        assert_eq!(
            held(h.local.path()),
            pairs(&[("Readme", "upper"), (NFD, "nfd")]),
            "{run}"
        );
    }
}

/// A dry run reports the same, also in a directory that is not there yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dry_run_reports_the_pair() {
    let h = Harness::new().await;
    put(h.export.path(), &[("d/A", "1"), ("d/a", "2")]);
    let out = pull(&h, &["-n"], MAC).await;
    assert_eq!(
        errors(&out),
        [("d/a".into(), "differs only by case from d/A".into())]
    );
    assert_eq!(held(h.local.path()), []);
}

/// A volume that keeps case apart, as a case-sensitive APFS one: only the
/// other form of a name is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_forms_fold_where_case_is_kept() {
    let h = Harness::new().await;
    put(
        h.export.path(),
        &[("A", "1"), ("a", "2"), (NFC, "nfc"), (NFD, "nfd")],
    );
    let folding = Folding {
        case: false,
        forms: true,
    };
    let out = pull(&h, &[], folding).await;
    assert_eq!(
        errors(&out),
        [(
            NFC.to_string(),
            format!("differs only by Unicode form from {NFD}")
        )]
    );
    assert_eq!(
        held(h.local.path()),
        pairs(&[("A", "1"), ("a", "2"), (NFD, "nfd")])
    );
}

/// Where nothing folds, every name arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_name_arrives_where_nothing_folds() {
    let h = Harness::new().await;
    let all = [("A", "1"), ("a", "2"), (NFD, "nfd"), (NFC, "nfc")];
    put(h.export.path(), &all);
    let out = pull(&h, &[], Folding::default()).await;
    assert_eq!(errors(&out), []);
    assert_eq!(held(h.local.path()), pairs(&all));
}
