//! `irsync serve` (ADR-0059): sets up the daemon and the web admin with
//! `--setup`, runs both, marks their lines, starts one that stopped
//! again, passes SIGHUP on to the daemon, and stops both on SIGTERM.
#![cfg(unix)]

mod common;

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::bin::irsync_command;

/// A home with an offline daemon config, the web admin on loopback.
fn home() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join(".config/irsync");
    std::fs::create_dir_all(&cfg).unwrap();
    irsync_engine::fs::private::write(
        cfg.join("irsync.toml"),
        "[daemon]\nrelay = \"disabled\"\nportmap = false\nlisten = [\"127.0.0.1:0\"]\n\
         dht = false\ndns = false\nmdns = false\n[web_admin]\nlisten = \"127.0.0.1:0\"\n",
    )
    .unwrap();
    dir
}

fn cmd(home: &Path, args: &[&str]) -> Command {
    let mut cmd = irsync_command(home);
    cmd.args(args)
        .env_remove("RUST_LOG")
        .env("IRSYNC_TEST_SERVICE_BIN_DIR", home.join("no-tools"))
        .stdin(Stdio::null());
    cmd
}

/// A running `irsync serve`, its stdout and stderr lines on one channel.
/// Dropping it kills it and every child it named.
struct Serve {
    child: Child,
    lines: mpsc::Receiver<String>,
    /// Lines read ahead and put back, read before new ones.
    back: VecDeque<String>,
    seen: Vec<String>,
}

impl Serve {
    fn start(home: &Path, args: &[&str]) -> Serve {
        let mut child = cmd(home, &[&["serve"], args].concat())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, lines) = mpsc::channel();
        fn read(from: impl Read + Send + 'static, tx: mpsc::Sender<String>) {
            std::thread::spawn(move || {
                for line in BufReader::new(from).lines().map_while(Result::ok) {
                    let _ = tx.send(line);
                }
            });
        }
        read(child.stdout.take().unwrap(), tx.clone());
        read(child.stderr.take().unwrap(), tx);
        Serve {
            child,
            lines,
            back: VecDeque::new(),
            seen: Vec::new(),
        }
    }

    /// The next line, put-back ones first; each new one goes into `seen`.
    fn next(&mut self, within: Duration) -> Option<String> {
        if let Some(line) = self.back.pop_front() {
            return Some(line);
        }
        let line = self.lines.recv_timeout(within).ok()?;
        self.seen.push(line.clone());
        Some(line)
    }

    /// Reads lines until one starts with `prefix`; returns the rest of it.
    fn until(&mut self, prefix: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.next(left).unwrap_or_else(|| {
                panic!(
                    "no line starting {prefix:?}; it said:\n{}",
                    self.seen.join("\n")
                )
            });
            if let Some(rest) = line.strip_prefix(prefix) {
                return rest.to_string();
            }
        }
    }

    /// Reads lines until one holds `needle`.
    fn until_has(&mut self, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.next(left).unwrap_or_else(|| {
                panic!(
                    "no line with {needle:?}; it said:\n{}",
                    self.seen.join("\n")
                )
            });
            if line.contains(needle) {
                return;
            }
        }
    }

    /// The pid in a line ending `(pid N)`.
    fn started(&mut self, part: &str) -> u32 {
        let rest = self.until(&format!("irsync serve: started {part} (pid "));
        rest.trim_end_matches(')').parse().unwrap()
    }

    /// The pids of the daemon and the web admin, started in either order.
    fn started_both(&mut self) -> (u32, u32) {
        let (mut daemon, mut web) = (None, None);
        let mut passed = Vec::new();
        while daemon.is_none() || web.is_none() {
            let left = Duration::from_secs(60);
            let line = self.next(left).unwrap_or_else(|| {
                panic!(
                    "not both started; it said:
{}",
                    self.seen.join(
                        "
"
                    )
                )
            });
            let Some(rest) = line.strip_prefix("irsync serve: started the ") else {
                passed.push(line);
                continue;
            };
            let (part, pid) = rest.split_once(" (pid ").unwrap();
            let pid = Some(pid.trim_end_matches(')').parse().unwrap());
            match part {
                "daemon" => daemon = pid,
                "web admin" => web = pid,
                _ => panic!("started what? {rest}"),
            }
        }
        self.back.extend(passed);
        (daemon.unwrap(), web.unwrap())
    }

    fn pids(&self) -> Vec<u32> {
        self.seen
            .iter()
            .filter_map(|l| l.strip_prefix("irsync serve: started "))
            .filter_map(|l| l.rsplit_once("(pid ")?.1.strip_suffix(')')?.parse().ok())
            .collect()
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for pid in self.pids() {
            let _ = Command::new("kill")
                .args(["-9", &pid.to_string()])
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn signal(sig: &str, pid: u32) {
    let s = Command::new("kill")
        .args([sig, &pid.to_string()])
        .status()
        .unwrap();
    assert!(s.success(), "kill {sig} {pid}");
}

fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Waits for `child` to end, at most `within`.
fn wait(child: &mut Child, within: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + within;
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        assert!(Instant::now() < deadline, "still running after {within:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn config_dir(home: &Path) -> PathBuf {
    home.join(".config/irsync")
}

#[test]
fn serve_without_its_roles_is_refused_and_names_setup() {
    let home = home();
    let o = cmd(home.path(), &["serve"]).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(
        err.contains("the daemon and the web admin are not set up here")
            && err.contains("irsync serve --setup"),
        "{err}"
    );
    // It made nothing.
    assert!(!config_dir(home.path()).join("daemon_ed25519").exists());
}

#[test]
fn serve_runs_both_restarts_reloads_and_stops_on_sigterm() {
    let home = home();
    let mut s = Serve::start(home.path(), &["--setup", "-vv"]);
    s.until("irsync: made the daemon identity ");
    s.until("irsync: made the web admin identity ");
    let (daemon, web) = s.started_both();
    let code = s.until("web-admin:   one-time code: ");
    assert_eq!(code.len(), 9, "{code}");
    s.until("daemon: endpoint id: ");

    // The daemon dies: it is started again, the web admin left alone.
    signal("-9", daemon);
    s.until("irsync serve: the daemon stopped (");
    let again = s.started("the daemon");
    assert_ne!(again, daemon);
    s.until("daemon: endpoint id: ");
    assert!(alive(web));

    // SIGHUP, as `docker kill -s HUP` sends it: the daemon re-reads its
    // settings, and nothing stops.
    signal("-HUP", s.child.id());
    s.until_has("settings reloaded");
    assert!(alive(again) && alive(web));
    assert!(s.child.try_wait().unwrap().is_none());

    signal("-TERM", s.child.id());
    let status = wait(&mut s.child, Duration::from_secs(20));
    assert!(
        status.success(),
        "{status}; it said:\n{}",
        s.seen.join("\n")
    );
    for pid in [again, web] {
        assert!(!alive(pid), "pid {pid} still runs");
    }

    // A second start makes no key and runs both again.
    let mut s = Serve::start(home.path(), &["--setup", "-vv"]);
    s.started_both();
    s.until("web-admin:   one-time code: ");
    assert!(
        !s.seen.iter().any(|l| l.starts_with("irsync: made")),
        "{}",
        s.seen.join("\n")
    );
    signal("-TERM", s.child.id());
    assert!(wait(&mut s.child, Duration::from_secs(20)).success());
}
