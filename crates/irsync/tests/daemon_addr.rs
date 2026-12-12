//! The daemon keeps `daemon.addr` in its state dir while it runs, and
//! removes it on a clean stop. On Windows, Ctrl-Break is tested in
//! `windows.rs`.
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::spawn_daemon_binary;
use irsync_daemon::daemon_addr;

/// Sends `signal` to a daemon that has written its address, and checks
/// that it exits cleanly and leaves no `daemon.addr`.
fn stops_cleanly_on(signal: &str) {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("xdg").join("irsync");
    let mut d = spawn_daemon_binary(home.path());
    let info = daemon_addr::wait_for(&state, d.pid(), false, Duration::from_secs(10));
    assert!(
        info.is_some_and(|i| !i.addrs.is_empty()),
        "daemon wrote no address"
    );
    let st = std::process::Command::new("kill")
        .args([signal, &d.pid().to_string()])
        .status()
        .unwrap();
    assert!(st.success());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(s) = d.guard.0.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "daemon did not exit on {signal}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "daemon exit status: {status:?}");
    assert_eq!(daemon_addr::read(&state), None);
}

#[test]
fn sigint_removes_daemon_addr() {
    stops_cleanly_on("-INT");
}

#[test]
fn sigterm_removes_daemon_addr() {
    stops_cleanly_on("-TERM");
}
