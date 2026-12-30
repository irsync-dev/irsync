//! The warning for a kernel that caps irsync's UDP buffers (#375), which a
//! client prints when that machine has dropped packets (#1355). The
//! binaries read `IRSYNC_TEST_UDP_BUFFERS` instead of probing, and report
//! the drops in `IRSYNC_TEST_UDP_DROPS` (test-hooks).
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::{irsync_bin, irsync_bin_env, spawn_daemon_binary_env};
use std::path::Path;

const CAPPED: &str = "212992,212992";

/// A capped kernel that has dropped `drops` packets (`none`: it counts
/// none), as a binary's environment.
fn capped(drops: &'static str) -> [(&'static str, &'static str); 2] {
    [
        ("IRSYNC_TEST_UDP_BUFFERS", CAPPED),
        ("IRSYNC_TEST_UDP_DROPS", drops),
    ]
}

/// A kernel that grants all irsync asks for, and has dropped 7 packets.
const GRANTED: [(&str, &str); 2] = [
    ("IRSYNC_TEST_UDP_BUFFERS", "uncapped"),
    ("IRSYNC_TEST_UDP_DROPS", "7"),
];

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
    // Returns once the daemon printed `listening on:`, which comes after
    // everything its startup logs, the probe's warning included.
    let daemon = spawn_daemon_binary_env(&server, &[]);
    let log = std::fs::read_to_string(&daemon.log).unwrap();
    assert!(log.contains("starting irsync"), "{log}");
    assert!(!log.contains("UDP buffers"), "{log}");
}

/// A daemon with `server_env` exporting one file to a client; the
/// client's push of it, with `client_env` and `extra` args.
fn push(
    server_env: &[(&str, &str)],
    client_env: &[(&str, &str)],
    extra: &[&str],
) -> (String, String, std::process::Output) {
    let tmp = tempfile::tempdir().unwrap();
    let (server, client, data, src) = (
        tmp.path().join("server"),
        tmp.path().join("client"),
        tmp.path().join("data"),
        tmp.path().join("src"),
    );
    for d in [&server, &client, &data, &src] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let daemon = spawn_daemon_binary_env(&server, server_env);
    let ok = |home: &Path, args: &[&str]| {
        let o = irsync_bin(home, args);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    };
    common::bin::add_client_key(&client);
    let client_id = ok(&client, &["id", "show"])
        .lines()
        .last()
        .unwrap()
        .to_string();
    ok(
        &server,
        &["export", "add", &format!("data:{}", data.display())],
    );
    ok(&server, &["grant", "add", "data", &client_id]);
    let host = daemon.id.to_string();
    let to = format!("{host}:data/");
    let from = format!("{}/", src.display());
    let address = format!("127.0.0.1:{}", daemon.listen.port());
    let mut args = vec!["-a", "--reconnect", "0", "--address", &address];
    args.extend_from_slice(extra);
    args.extend_from_slice(&[from.as_str(), to.as_str()]);
    let client_env: Vec<(&str, &Path)> =
        client_env.iter().map(|(k, v)| (*k, Path::new(v))).collect();
    let o = irsync_bin_env(&client, None, &client_env, &args);
    let stderr = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        data.join("a.txt").exists() || !o.status.success(),
        "{stderr}"
    );
    (host, stderr, o)
}

#[test]
fn client_warns_for_both_machines_once_they_drop() {
    let (host, stderr, o) = push(&capped("12"), &capped("1"), &[]);
    assert!(o.status.success(), "{stderr}");
    let mine = "irsync: warning: the kernel on this machine limits UDP buffers to 208 KiB and has dropped 1 packet; irsync asks for 7 MiB.\n";
    let theirs = format!("irsync: warning: the kernel on {host} limits UDP buffers to 208 KiB and has dropped 12 packets; irsync asks for 7 MiB.\n");
    assert_eq!(stderr.matches(mine).count(), 1, "{stderr}");
    assert_eq!(stderr.matches(theirs.as_str()).count(), 1, "{stderr}");
}

#[test]
fn client_warns_for_the_server_alone() {
    let (host, stderr, o) = push(&capped("12"), &capped("0"), &[]);
    assert!(o.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("the kernel on {host} limits UDP buffers")),
        "{stderr}"
    );
    assert!(!stderr.contains("the kernel on this machine"), "{stderr}");
}

/// A cap that lost no packet is not worth a word (#1355).
#[test]
fn no_warning_when_capped_without_drops() {
    let (_, stderr, o) = push(&capped("0"), &capped("0"), &[]);
    assert!(o.status.success(), "{stderr}");
    assert!(!stderr.contains("UDP buffers"), "{stderr}");
}

/// A machine that cannot count its drops is warned about as before: its
/// cap may well cost time.
#[test]
fn client_warns_of_a_cap_whose_drops_nobody_counts() {
    let (host, stderr, o) = push(&capped("none"), &capped("none"), &[]);
    assert!(o.status.success(), "{stderr}");
    for on in ["this machine", host.as_str()] {
        let first = format!("irsync: warning: the kernel on {on} limits UDP buffers to 208 KiB; irsync asks for 7 MiB.\n");
        assert_eq!(stderr.matches(first.as_str()).count(), 1, "{stderr}");
    }
}

#[test]
fn client_quiet_hides_warning() {
    let (_, stderr, o) = push(&capped("12"), &capped("12"), &["-q"]);
    assert!(o.status.success(), "{stderr}");
    assert!(!stderr.contains("irsync: warning:"), "{stderr}");
}

#[test]
fn no_warning_when_uncapped() {
    let (_, stderr, o) = push(&GRANTED, &GRANTED, &[]);
    assert!(o.status.success(), "{stderr}");
    assert!(!stderr.contains("UDP buffers"), "{stderr}");
}

/// `-vv` ends with both machines' UDP buffer peaks, where the system
/// reports them (#382).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_session_summary_tells_the_peaks() {
    let (_, stderr, o) = push(&[], &[], &["-vv"]);
    assert!(o.status.success(), "{stderr}");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("udp here peak "), "{out}\n{stderr}");
    assert!(out.contains("udp server peak "), "{out}\n{stderr}");
}
