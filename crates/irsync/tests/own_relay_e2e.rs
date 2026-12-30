//! The real binaries through a relay of their own, every lookup off
//! (#1272, #1285, #1286). iroh's test relay stands in for it; its
//! certificate is self-signed, so both sides run with
//! `IRSYNC_TEST_RELAY_INSECURE=1`, which only a test-hooks build reads.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::relay::StallableRelay;
use common::{irsync_bin, irsync_bin_env, spawn_daemon_binary_config, BinaryDaemon};

/// Takes the test relay's self-signed certificate.
const INSECURE: (&str, &str) = ("IRSYNC_TEST_RELAY_INSECURE", "1");

/// A daemon binary on `relay`, with no lookups and no port mapper,
/// serving `src` as export `data` to the client under `client`.
fn daemon_on(relay: &StallableRelay, server: &Path, client: &Path, src: &Path) -> BinaryDaemon {
    let config = format!(
        "[daemon]\nrelay = \"{}\"\nportmap = false\ndht = false\ndns = false\nmdns = false\n",
        relay.url
    );
    let daemon = spawn_daemon_binary_config(server, &config, |cmd| {
        cmd.env(INSECURE.0, INSECURE.1);
    });
    let ok = |home: &Path, args: &[&str]| {
        let o = irsync_bin(home, args);
        assert!(
            o.status.success(),
            "irsync {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o
    };
    ok(client, &["id", "add"]);
    let o = ok(client, &["id", "show"]);
    let client_id = String::from_utf8_lossy(&o.stdout)
        .lines()
        .last()
        .unwrap()
        .to_string();
    ok(
        server,
        &["export", "add", &format!("data:{}", src.display())],
    );
    ok(server, &["grant", "add", "data", &client_id]);
    daemon
}

/// A sync from `daemon`'s export `data` into `dst` through `relay`, every
/// lookup off and no address given, giving up after the first dial: the
/// client's output and how long it took.
fn pull(
    client: &Path,
    relay: &StallableRelay,
    daemon: &BinaryDaemon,
    dst: &Path,
    retries: &str,
) -> (std::process::Output, Duration) {
    let url = relay.url.to_string();
    let remote = format!("{}:data/", daemon.id);
    let dest = format!("{}/", dst.display());
    let start = Instant::now();
    let o = irsync_bin_env(
        client,
        None,
        &[(INSECURE.0, Path::new(INSECURE.1))],
        &[
            "-a",
            "--relay",
            &url,
            "--no-dht",
            "--no-dns",
            "--no-mdns",
            "--dial-retries",
            retries,
            &remote,
            &dest,
        ],
    );
    (o, start.elapsed())
}

struct Dirs {
    _tmp: tempfile::TempDir,
    server: std::path::PathBuf,
    client: std::path::PathBuf,
    src: std::path::PathBuf,
    dst: std::path::PathBuf,
}

fn dirs() -> Dirs {
    let tmp = tempfile::tempdir().unwrap();
    let p = |n: &str| {
        let d = tmp.path().join(n);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let (server, client, src, dst) = (p("server"), p("client"), p("src"), p("dst"));
    std::fs::write(src.join("f"), b"through our own relay").unwrap();
    Dirs {
        _tmp: tmp,
        server,
        client,
        src,
        dst,
    }
}

/// Both sides on the same relay of their own, DNS, DHT and mDNS off: the
/// client finds the daemon there and the sync goes through.
#[test]
fn the_binaries_sync_through_their_own_relay_without_a_lookup() {
    let d = dirs();
    let relay = StallableRelay::start();
    let daemon = daemon_on(&relay, &d.server, &d.client, &d.src);
    // Retries: the daemon may not have reached the relay yet.
    let (o, _) = pull(&d.client, &relay, &daemon, &d.dst, "4");
    assert!(
        o.status.success(),
        "{}\n--- daemon:\n{}",
        String::from_utf8_lossy(&o.stderr),
        std::fs::read_to_string(&daemon.log).unwrap_or_default()
    );
    assert_eq!(
        std::fs::read(d.dst.join("f")).unwrap(),
        b"through our own relay"
    );
}

/// The daemon on another relay, the lookups off: the client gives up
/// after one bounded dial (10 s, not iroh's 30 s) and says where it
/// looked and what to change.
#[test]
fn a_daemon_on_another_relay_is_given_up_on_with_the_hint() {
    let d = dirs();
    let (ours, theirs) = (StallableRelay::start(), StallableRelay::start());
    let daemon = daemon_on(&theirs, &d.server, &d.client, &d.src);
    let (o, took) = pull(&d.client, &ours, &daemon, &d.dst, "0");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(
        err.contains(&format!("looks for the daemon on its relay {}", ours.url)),
        "{err}"
    );
    assert!(err.contains("turn a lookup on"), "{err}");
    assert!(
        took < Duration::from_secs(25),
        "gave up after {took:?}: {err}"
    );
}
