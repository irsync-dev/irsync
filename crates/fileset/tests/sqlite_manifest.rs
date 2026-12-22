//! A SQLite manifest has one writer at a time, as a redb one does: a second fileset that
//! would write it is refused before it writes anything, and readers go on beside the writer.

mod common;

use common::*;
use fileset::store::{self, Backend, OpenMode, SQLITE_NAME};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const HOLD_AT: &str = "FILESET_TEST_HOLD_AT";
const HOLDING: &str = "fileset-test-holding";

/// Not a test of its own: run in a child process by the test below, it opens the manifest
/// at `HOLD_AT` for writing, prints `HOLDING` and keeps it open until its stdin closes.
/// Without `HOLD_AT` it does nothing.
#[test]
fn child_holds_a_manifest_open_for_writing() {
    let Some(p) = std::env::var_os(HOLD_AT) else {
        return;
    };
    let s = store::open(Path::new(&p), Backend::Sqlite, OpenMode::ReadWrite).unwrap();
    println!("{HOLDING}");
    std::io::stdout().flush().unwrap();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    s.close().unwrap();
}

#[test]
#[cfg_attr(
    target_os = "freebsd",
    ignore = "no byte-range locks there, so writers are not kept apart"
)]
fn an_update_is_refused_while_another_fileset_writes_the_manifest() {
    let dir = tree(&[("f", "x")]);
    run_update(dir.path(), Backend::Sqlite, false, false);
    let generation = || {
        open_ro(dir.path(), Backend::Sqlite)
            .meta()
            .unwrap()
            .generation
    };
    let (keys_before, generation_before) =
        (keys(&*open_ro(dir.path(), Backend::Sqlite)), generation());
    std::fs::write(dir.path().join("g"), "y").unwrap();

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "child_holds_a_manifest_open_for_writing",
            "--exact",
            "--nocapture",
        ])
        .env(HOLD_AT, dir.path().join(SQLITE_NAME))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    loop {
        let mut line = String::new();
        assert!(
            out.read_line(&mut line).unwrap() > 0,
            "the child ended first"
        );
        if line.contains(HOLDING) {
            break;
        }
    }

    let err = run_update_opts(&update_opts(dir.path(), Backend::Sqlite, false, false))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("is open in another fileset that is writing it"),
        "{err}"
    );
    // A reader goes on beside the writer.
    run_check_opts(&check_opts(
        dir.path(),
        fileset::compare::Tier::Default,
        &[],
        &[],
        false,
    ))
    .unwrap();

    drop(child.stdin.take());
    let status = child.wait().unwrap();
    assert!(status.success(), "{status}");
    assert_eq!(keys(&*open_ro(dir.path(), Backend::Sqlite)), keys_before);
    assert_eq!(generation(), generation_before);
}
