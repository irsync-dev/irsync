//! The daemon holds `daemon.lock` in its state dir while it runs.

mod common;

use common::{irsync_bin, spawn_daemon_binary};
use irsync_daemon::daemon_lock::probe;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[test]
fn acquire_writes_info_and_probe_sees_it() {
    let home = tempfile::tempdir().unwrap();
    let d = spawn_daemon_binary(home.path());
    let info = probe(&home.path().join("xdg").join("irsync")).expect("lock held");
    assert_eq!(info.pid, d.pid());
    assert_eq!(
        info.exe,
        std::path::PathBuf::from(env!("CARGO_BIN_EXE_irsync"))
    );
    assert_eq!(info.version, *irsync_engine::build_info::LONG_VERSION);
}

#[test]
fn second_daemon_refuses() {
    let home = tempfile::tempdir().unwrap();
    let _d = spawn_daemon_binary(home.path());
    let out = irsync_bin(home.path(), &["daemon", "--listen", "127.0.0.1:0"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    let head = format!("another irsync daemon (pid {}, ", _d.pid());
    let tail = format!(
        ") is already running for {}",
        home.path().join("xdg").join("irsync").display()
    );
    let exe = err
        .split_once(&head)
        .and_then(|(_, rest)| rest.split_once(&tail))
        .map(|(exe, _)| exe)
        .unwrap_or_else(|| panic!("stderr: {err}\nwanted: {head}EXE{tail}"));
    // As a path: the daemon names its exe as the system does, while
    // Cargo's path to the binary keeps CARGO_TARGET_DIR as it was written,
    // `C:/t` with a forward slash on Windows, say (#721).
    assert_eq!(
        std::path::Path::new(exe),
        std::path::Path::new(env!("CARGO_BIN_EXE_irsync")),
        "stderr: {err}"
    );
}

#[test]
#[cfg(unix)]
fn probe_none_after_sigterm() {
    let home = tempfile::tempdir().unwrap();
    let mut d = spawn_daemon_binary(home.path());
    let st = std::process::Command::new("kill")
        .args(["-TERM", &d.pid().to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(s) = d.guard.0.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "daemon did not exit on SIGTERM");
        std::thread::sleep(Duration::from_millis(20));
    };
    // A clean exit (not killed by the signal) shows the shutdown path ran.
    assert!(status.success(), "daemon exit status: {status:?}");
    assert!(probe(&home.path().join("xdg").join("irsync")).is_none());
}
