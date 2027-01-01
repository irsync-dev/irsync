//! `irsync serve` (ADR-0059): sets up the daemon and the panel with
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

/// A home with an offline daemon config, the panel on loopback.
fn home() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join(".config/irsync");
    std::fs::create_dir_all(&cfg).unwrap();
    irsync_engine::fs::private::write(
        cfg.join("irsync.toml"),
        "[daemon]\nrelay = \"disabled\"\nportmap = false\nlisten = [\"127.0.0.1:0\"]\n\
         dht = false\ndns = false\nmdns = false\n[panel]\nlisten = \"127.0.0.1:0\"\n",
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

    /// Reads lines until each prefix has started one, in any order; returns
    /// the rest of each. The other lines it passed are put back.
    fn until_each<const N: usize>(&mut self, prefixes: [&str; N]) -> [String; N] {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut found = [const { None::<String> }; N];
        let mut passed = Vec::new();
        while found.iter().any(Option::is_none) {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.next(left).unwrap_or_else(|| {
                panic!(
                    "not a line for each of {prefixes:?}, found {found:?}; it said:\n{}",
                    self.seen.join("\n")
                )
            });
            let hit = (0..N).find_map(|i| {
                let rest = line.strip_prefix(prefixes[i])?;
                found[i].is_none().then(|| (i, rest.to_string()))
            });
            match hit {
                Some((i, rest)) => found[i] = Some(rest),
                None => passed.push(line),
            }
        }
        // Ahead of what is still unread in `back`, so the order stays.
        for line in passed.into_iter().rev() {
            self.back.push_front(line);
        }
        found.map(Option::unwrap)
    }

    /// The pids of the daemon and the panel, started in either order.
    fn started_both(&mut self) -> (u32, u32) {
        let [daemon, web] = self.until_each([
            "irsync serve: started the daemon (pid ",
            "irsync serve: started the panel (pid ",
        ]);
        (pid(&daemon), pid(&web))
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

/// The pid in `N)`, the end of a line that says `(pid N)`.
fn pid(rest: &str) -> u32 {
    rest.trim_end_matches(')').parse().unwrap()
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
        err.contains("the daemon and the panel are not set up here")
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
    s.until("irsync: made the panel identity ");
    let (daemon, web) = s.started_both();
    // Two processes print these, so either can come first.
    let [code, _] = s.until_each(["panel:   one-time code: ", "daemon: endpoint id: "]);
    assert_eq!(code.len(), 9, "{code}");

    // The daemon dies: it is started again, the panel left alone.
    signal("-9", daemon);
    s.until("irsync serve: the daemon stopped (");
    // On stderr and stdout, so these too can come in either order.
    let [again, _] = s.until_each([
        "irsync serve: started the daemon (pid ",
        "daemon: endpoint id: ",
    ]);
    let again = pid(&again);
    assert_ne!(again, daemon);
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
    s.until("panel:   one-time code: ");
    assert!(
        !s.seen.iter().any(|l| l.starts_with("irsync: made")),
        "{}",
        s.seen.join("\n")
    );
    signal("-TERM", s.child.id());
    assert!(wait(&mut s.child, Duration::from_secs(20)).success());
}

/// `--panel-listen` wins over `[panel] listen`, and only the panel gets it.
#[test]
fn panel_listen_reaches_the_panel() {
    let home = home();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let mut s = Serve::start(home.path(), &["--setup", "--panel-listen", &addr]);
    s.until(&format!("panel: irsync panel: serving https://{addr}/"));
    // The config file keeps its own address.
    let cfg = std::fs::read_to_string(config_dir(home.path()).join("irsync.toml")).unwrap();
    assert!(!cfg.contains(&addr), "{cfg}");
    signal("-TERM", s.child.id());
    assert!(wait(&mut s.child, Duration::from_secs(20)).success());
}

fn health(home: &Path) -> std::process::Output {
    cmd(home, &["health"]).output().unwrap()
}

/// Waits for `irsync health` to exit with `code`; returns its output.
fn until_health(home: &Path, code: i32) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let o = health(home);
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        if o.status.code() == Some(code) {
            return said;
        }
        assert!(Instant::now() < deadline, "{:?}: {said}", o.status);
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn health_follows_the_daemon_and_the_panel() {
    let home = home();
    // Nothing is set up, nothing runs.
    let o = health(home.path());
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("irsync health: the daemon: "), "{err}");

    let mut s = Serve::start(home.path(), &["--setup"]);
    let (_, panel) = s.started_both();
    let said = until_health(home.path(), 0);
    assert_eq!(said, "the daemon: ok\nthe panel: ok\n");

    // A panel that no longer answers, though it still runs.
    signal("-STOP", panel);
    let said = until_health(home.path(), 1);
    assert!(
        said.contains("the daemon: ok") && said.contains("irsync health: the panel: no answer"),
        "{said}"
    );
    signal("-CONT", panel);
    until_health(home.path(), 0);

    signal("-TERM", s.child.id());
    assert!(wait(&mut s.child, Duration::from_secs(20)).success());
    assert_eq!(health(home.path()).status.code(), Some(1));
    assert!(!home.path().join(".local/state/irsync/panel.addr").exists());
}
