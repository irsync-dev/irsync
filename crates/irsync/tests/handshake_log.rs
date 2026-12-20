//! A failed handshake from an unknown peer is logged quietly (#386): at
//! DEBUG, once, with where it came from, and never at WARN. The line also
//! names the path, and the protocols the peer offered when its first packet
//! holds them, to tell who makes them (#407).

mod common;

use std::time::{Duration, Instant};

use common::{loopback_endpoint, spawn_daemon_binary_env};
use iroh::EndpointAddr;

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

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_handshake_is_logged_at_debug_with_its_address() {
    let tmp = tempfile::tempdir().unwrap();
    let daemon = spawn_daemon_binary_env(
        &tmp.path().join("server"),
        &[("RUST_LOG", "info,irsync_daemon=debug")],
    );
    // A stranger that speaks QUIC but not irsync: the daemon refuses its
    // protocol during the handshake.
    let stranger = loopback_endpoint().await;
    let addr = EndpointAddr::new(daemon.id).with_ip_addr(daemon.listen);
    // iroh tries again after a refused handshake: the attempt is left
    // running while the log is read, and stopped after.
    let dial = tokio::spawn(async move { stranger.connect(addr, b"not-irsync/0").await });
    let log = log_with(&daemon.log, "handshake failed");
    let line = log
        .lines()
        .find(|l| l.contains("handshake failed"))
        .unwrap_or_else(|| panic!("no 'handshake failed' line:\n{log}"));
    assert!(line.contains("DEBUG"), "{line}");
    assert!(line.contains("from=127.0.0.1:"), "{line}");
    assert!(line.contains("path=direct"), "{line}");
    // An iroh peer's protocol names are in its second packet, so the line
    // can only say it could not read them (see `offered_alpns`).
    assert!(line.contains("alpn=?"), "{line}");
    assert!(!log.contains("connection failed"), "{log}");
    assert!(
        !log.lines()
            .any(|l| l.contains("WARN") && l.contains("handshake")),
        "{log}"
    );
    dial.abort();
}
