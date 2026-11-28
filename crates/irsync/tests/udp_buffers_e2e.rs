//! The warning for a kernel that caps irsync's UDP buffers (#375). The
//! binaries read `IRSYNC_TEST_UDP_BUFFERS` instead of probing (test-hooks).
#![cfg(all(unix, feature = "test-hooks"))]

mod common;

use std::time::{Duration, Instant};

use common::spawn_daemon_binary_env;

const CAPPED: &str = "212992,212992";

/// The daemon's log once it holds `needle`, or after 10 s.
fn log_with(log: &std::path::Path, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        if text.contains(needle) || Instant::now() > deadline {
            return text;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn daemon_logs_its_capped_probe() {
    let tmp = tempfile::tempdir().unwrap();
    let server = tmp.path().join("server");
    let daemon = spawn_daemon_binary_env(&server, &[("IRSYNC_TEST_UDP_BUFFERS", CAPPED)]);
    let first = "the kernel on this machine limits UDP buffers to 208 KiB; irsync asks for 7 MiB.";
    let log = log_with(&daemon.log, first);
    assert!(log.contains(first), "{log}");
    assert!(log.contains("then restart this daemon"), "{log}");
}

#[test]
fn daemon_is_silent_when_uncapped() {
    let tmp = tempfile::tempdir().unwrap();
    let server = tmp.path().join("server");
    let daemon = spawn_daemon_binary_env(&server, &[]);
    std::thread::sleep(Duration::from_millis(500));
    let log = std::fs::read_to_string(&daemon.log).unwrap();
    assert!(!log.contains("UDP buffers"), "{log}");
}
