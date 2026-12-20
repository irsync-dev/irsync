//! `irsync setup`: the roles it gives a machine, the keys it makes, and
//! the daemon it starts, keeps and stops. Also `irsync daemon --log-file`,
//! the log a daemon outside systemd keeps small itself.
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::bin::{client_key, irsync_command};
use irsync_daemon::daemon_lock::probe;

/// Stand-ins for systemctl and loginctl.
#[cfg(target_os = "linux")]
fn fake_service_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-service-bin")
}

/// A home with an offline daemon config; kills any daemon left in it.
struct Home {
    dir: tempfile::TempDir,
    /// Run with the fake systemd user session (Linux only).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    systemd: bool,
}

impl Home {
    fn new() -> Home {
        let h = Home {
            dir: tempfile::tempdir().unwrap(),
            systemd: false,
        };
        let cfg = h.path().join(".config/irsync");
        std::fs::create_dir_all(&cfg).unwrap();
        irsync_engine::fs::private::write(
            cfg.join("irsync.toml"),
            "[daemon]\nrelay = \"disabled\"\nportmap = false\n\
             listen = [\"127.0.0.1:0\"]\ndht = false\ndns = false\nmdns = false\n",
        )
        .unwrap();
        h
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn state(&self) -> PathBuf {
        self.path().join(".local/state/irsync")
    }

    fn daemon_key(&self) -> PathBuf {
        self.path().join(".config/irsync/daemon_ed25519")
    }

    /// Where the daemon keeps its own log.
    fn log(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.path().join("Library/Logs/irsync/daemon.log")
        } else {
            self.state().join("daemon.log")
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn service_log(&self) -> String {
        std::fs::read_to_string(self.path().join("service.log")).unwrap_or_default()
    }

    /// `irsync args` with no terminal on stdin.
    fn irsync(&self, args: &[&str]) -> Output {
        let mut cmd = irsync_command(self.path());
        cmd.args(args)
            .env_remove("IRSYNC_PASSPHRASE")
            .env_remove("RUST_LOG")
            .env("FAKE_SERVICE_LOG", self.path().join("service.log"))
            .stdin(Stdio::null());
        // Never the real service manager of this machine.
        #[cfg(target_os = "linux")]
        if self.systemd {
            cmd.env("IRSYNC_TEST_SERVICE_BIN_DIR", fake_service_bin());
        } else {
            cmd.env("IRSYNC_TEST_SERVICE_BIN_DIR", self.path().join("no-tools"));
        }
        #[cfg(not(target_os = "linux"))]
        cmd.env("IRSYNC_TEST_SERVICE_BIN_DIR", self.path().join("no-tools"));
        cmd.output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let o = self.irsync(args);
        let (out, err) = (text(&o.stdout), text(&o.stderr));
        assert!(o.status.success(), "irsync {args:?}: {err}");
        (out, err)
    }

    /// The pid of the daemon holding the lock, once it does.
    fn daemon_pid(&self) -> Option<u32> {
        probe(&self.state()).map(|i| i.pid).filter(|&p| p != 0)
    }

    fn wait_for_no_daemon(&self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.daemon_pid().is_some() {
            assert!(Instant::now() < deadline, "the daemon did not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Some(pid) = self.daemon_pid() {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        }
        for f in [".fake-service.pid", ".fake-service-irsync-web-admin.pid"] {
            if let Ok(pid) = std::fs::read_to_string(self.path().join(f)) {
                let _ = Command::new("kill").args(["-9", pid.trim()]).status();
            }
        }
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The EndpointId `id show` prints for `role`.
fn id_of(h: &Home, role: &str) -> String {
    let args: &[&str] = if role == "daemon" {
        &["id", "show", "--daemon"]
    } else {
        &["id", "show"]
    };
    h.ok(args).0.trim().lines().last().unwrap().to_string()
}

#[test]
fn setup_yes_on_a_fresh_home_makes_only_the_client_key() {
    let h = Home::new();
    let (out, err) = h.ok(&["setup", "--yes"]);
    assert!(client_key(h.path()).exists(), "{err}");
    assert!(!h.daemon_key().exists(), "{err}");
    assert!(err.contains("made the client identity"), "{err}");
    assert!(h.daemon_pid().is_none());
    assert_eq!(out, format!("client {}\n", id_of(&h, "client")));
}

#[test]
fn setup_without_a_terminal_takes_the_defaults_and_says_so() {
    let h = Home::new();
    let (_, err) = h.ok(&["setup"]);
    assert!(err.contains("no terminal to ask"), "{err}");
    assert!(err.contains("--daemon=yes"), "{err}");
    assert!(client_key(h.path()).exists(), "{err}");
    assert!(!h.daemon_key().exists(), "{err}");
}

#[test]
fn setup_with_both_roles_off_makes_nothing() {
    let h = Home::new();
    let (out, _) = h.ok(&["setup", "--client=no", "--daemon=no"]);
    assert_eq!(out, "");
    assert!(!client_key(h.path()).exists());
    assert!(!h.daemon_key().exists());
}

#[test]
fn a_second_run_keeps_the_client_key() {
    let h = Home::new();
    h.ok(&["setup", "--yes"]);
    let id = id_of(&h, "client");
    let (out, err) = h.ok(&["setup"]);
    assert!(!err.contains("made the client identity"), "{err}");
    assert!(
        !err.contains("no terminal to ask"),
        "a second run asks nothing: {err}"
    );
    assert_eq!(out, format!("client {id}\n"));
}

#[test]
fn the_daemon_role_without_a_service_runs_in_the_background_and_logs_to_its_own_file() {
    let h = Home::new();
    let (out, err) = h.ok(&["setup", "--client=no", "--daemon=yes", "--no-service"]);
    assert!(h.daemon_key().exists(), "{err}");
    assert!(!client_key(h.path()).exists(), "{err}");
    assert!(err.contains("made the daemon identity"), "{err}");
    assert!(err.contains("started the daemon"), "{err}");
    assert!(err.contains("in the background"), "{err}");
    assert!(err.contains(&h.log().display().to_string()), "{err}");
    assert_eq!(out, format!("daemon {}\n", id_of(&h, "daemon")));
    let pid = h.daemon_pid().expect("a running daemon");
    let log = std::fs::read_to_string(h.log()).unwrap();
    assert!(log.contains("starting irsync"), "{log}");
    assert!(h.log().with_file_name("daemon.err").exists());

    // Again, with no flags: the daemon is kept, nothing is asked or made.
    let (_, err) = h.ok(&["setup", "--no-service"]);
    assert_eq!(h.daemon_pid(), Some(pid), "{err}");
    assert!(!err.contains("no terminal to ask"), "{err}");
    assert!(!err.contains("started the daemon"), "{err}");
    assert!(!client_key(h.path()).exists(), "{err}");

    // Taken away: the daemon stops, its key stays.
    let (_, err) = h.ok(&["setup", "--daemon=no"]);
    assert!(err.contains("stopped the daemon"), "{err}");
    h.wait_for_no_daemon();
    assert!(h.daemon_key().exists(), "{err}");
}

#[cfg(target_os = "linux")]
#[test]
fn the_daemon_role_with_systemd_writes_the_unit_and_removes_it_again() {
    let mut h = Home::new();
    h.systemd = true;
    let unit = h.path().join(".config/systemd/user/irsync.service");
    let (_, err) = h.ok(&["setup", "--client=no", "--daemon=yes"]);
    let text = std::fs::read_to_string(&unit).unwrap();
    // The journal keeps a systemd service's log.
    assert!(!text.contains("--log-file"), "{text}");
    assert!(
        h.service_log()
            .contains("systemctl --user enable --now irsync"),
        "{}",
        h.service_log()
    );
    assert!(err.contains("systemd user service"), "{err}");

    let (_, err) = h.ok(&["setup", "--daemon=no"]);
    assert!(
        h.service_log()
            .contains("systemctl --user disable --now irsync"),
        "{}",
        h.service_log()
    );
    assert!(!unit.exists(), "{err}");
    assert!(h.daemon_key().exists(), "{err}");
}

/// Starts the daemon on `log`, which already holds 100 KiB, with `args`
/// added; returns once it has logged its start, and whether the old
/// lines went to `log.1`.
fn rotated_at_start(h: &Home, log: &Path, args: &[&str]) -> bool {
    std::fs::write(log, "old line\n".repeat(100 * 1024 / 9)).unwrap();
    let old = log.with_file_name("my.log.1");
    let mut child = irsync_command(h.path())
        .args(["daemon", "-vv", "--log-file"])
        .arg(log)
        .args(args)
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !std::fs::read_to_string(log)
        .unwrap_or_default()
        .contains("starting irsync")
    {
        assert!(Instant::now() < deadline, "no log in {}", log.display());
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    let rotated = std::fs::read_to_string(&old).is_ok_and(|s| s.starts_with("old line"));
    let _ = std::fs::remove_file(&old);
    rotated
}

#[test]
fn the_log_size_comes_from_the_flag_else_from_the_config() {
    let h = Home::new();
    h.ok(&["id", "add", "daemon"]);
    let log = h.path().join("my.log");
    // The default, 10 MiB, leaves 100 KiB where it is.
    assert!(!rotated_at_start(&h, &log, &[]));
    h.ok(&["config", "set", "daemon.log_size", "64KiB"]);
    assert!(rotated_at_start(&h, &log, &[]));
    // The flag wins over the config.
    assert!(!rotated_at_start(&h, &log, &["--log-size", "1MiB"]));
    h.ok(&["config", "unset", "daemon.log_size"]);
    assert!(rotated_at_start(&h, &log, &["--log-size", "64KiB"]));
}

#[test]
fn a_bad_log_size_flag_is_refused() {
    let h = Home::new();
    let o = irsync_command(h.path())
        .args(["daemon", "--log-size", "1KiB"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", text(&o.stderr));
    assert!(text(&o.stderr).contains("64KiB"), "{}", text(&o.stderr));
}

#[test]
fn the_daemon_writes_its_log_to_the_log_file_and_not_to_stderr() {
    let h = Home::new();
    h.ok(&["id", "add", "daemon"]);
    let log = h.path().join("my.log");
    let mut child = irsync_command(h.path())
        .args(["daemon", "-vv", "--log-file"])
        .arg(&log)
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !std::fs::read_to_string(&log)
        .unwrap_or_default()
        .contains("starting irsync")
    {
        assert!(Instant::now() < deadline, "no log in {}", log.display());
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let o = child.wait_with_output().unwrap();
    assert!(
        !text(&o.stderr).contains("starting irsync"),
        "{}",
        text(&o.stderr)
    );
}

/// `irsync ssh-info`, the lines `pair` reads, as a map.
fn ssh_info(h: &Home) -> std::collections::BTreeMap<String, String> {
    let (out, _) = h.ok(&["ssh-info"]);
    out.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn ssh_info_says_what_this_irsync_speaks() {
    let h = Home::new();
    let info = ssh_info(&h);
    let (version, _) = h.ok(&["--version"]);
    let version = version.lines().next().unwrap();
    assert_eq!(
        Some(version),
        info.get("version")
            .map(|v| format!("irsync {v}"))
            .as_deref()
    );
    let protocols: Vec<String> = irsync_proto::PROTOCOL_VERSIONS
        .iter()
        .map(u32::to_string)
        .collect();
    assert_eq!(info.get("protocols"), Some(&protocols.join(",")));
    assert_eq!(info.get("setup").map(String::as_str), Some("1"));
    assert_eq!(info.get("client").map(String::as_str), Some("no"));
    assert_eq!(info.get("daemon").map(String::as_str), Some("no"));
    assert_eq!(info.get("running").map(String::as_str), Some("no"));
    assert_eq!(info.get("daemon_id"), None);
    assert!(!client_key(h.path()).exists(), "ssh-info makes no key");
    assert!(!h.daemon_key().exists(), "ssh-info makes no key");
}

#[test]
fn ssh_info_reports_the_daemon_role_once_it_is_set_up() {
    let h = Home::new();
    h.ok(&["setup", "--client=no", "--daemon=yes", "--no-service"]);
    let info = ssh_info(&h);
    assert_eq!(info.get("daemon").map(String::as_str), Some("yes"));
    assert_eq!(info.get("running").map(String::as_str), Some("yes"));
    assert_eq!(info.get("daemon_id"), Some(&id_of(&h, "daemon")));
    let h = Home::new();
    h.ok(&["setup", "--yes"]);
    assert_eq!(ssh_info(&h).get("client").map(String::as_str), Some("yes"));
    // A key alone is not the daemon role.
    let h = Home::new();
    h.ok(&["id", "add", "daemon"]);
    let info = ssh_info(&h);
    assert_eq!(info.get("daemon").map(String::as_str), Some("no"));
    // The key's id all the same: a pair can tell a rebuilt server by it.
    assert_eq!(info.get("daemon_id"), Some(&id_of(&h, "daemon")));
}

/// The daemon refuses to run as root, so `setup` refuses the daemon role
/// as root before it makes a key.
#[test]
fn the_daemon_role_is_refused_as_root_before_any_key() {
    let h = Home::new();
    let o = irsync_command(h.path())
        .args(["setup", "--client=no", "--daemon=yes", "--no-service"])
        .env("IRSYNC_TEST_EUID_ROOT", "1")
        .env("IRSYNC_TEST_SERVICE_BIN_DIR", h.path().join("no-tools"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = text(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(
        err.contains("irsync does not set up a daemon as root"),
        "{err}"
    );
    assert!(!h.daemon_key().exists(), "{err}");
    assert!(h.daemon_pid().is_none(), "{err}");
}

impl Home {
    fn web_key(&self) -> PathBuf {
        self.path().join(".config/irsync/web_admin_ed25519")
    }

    fn config(&self) -> toml::Table {
        let text = std::fs::read_to_string(self.path().join(".config/irsync/irsync.toml")).unwrap();
        text.parse().unwrap()
    }
}

/// The address the running daemon of `h` listens on, from `daemon.addr`.
fn daemon_addr(h: &Home) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let text = std::fs::read_to_string(h.state().join("daemon.addr")).unwrap_or_default();
        if let Some(a) = text.lines().find_map(|l| l.strip_prefix("addr=")) {
            return a.to_string();
        }
        assert!(Instant::now() < deadline, "no daemon.addr: {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_web_admin_role_gets_a_key_and_admin_on_the_daemon_and_goes_again() {
    let h = Home::new();
    let (out, err) = h.ok(&[
        "setup",
        "--client=no",
        "--daemon=yes",
        "--web-admin=yes",
        "--no-service",
    ]);
    assert!(err.contains("made the web admin identity"), "{err}");
    assert!(
        err.contains("[clients.web-admin] with admin = \"rw\""),
        "{err}"
    );
    let web_id = out
        .lines()
        .find_map(|l| l.strip_prefix("web-admin "))
        .expect("a web-admin line")
        .to_string();
    assert!(out.contains("daemon "), "{out}");
    assert!(h.web_key().exists() && h.web_key().with_file_name("web_admin_ed25519.pub").exists());
    let config = h.config();
    let entry = &config["clients"]["web-admin"];
    assert_eq!(entry["client_id"].as_str(), Some(web_id.as_str()));
    assert_eq!(entry["admin"].as_str(), Some("rw"));
    assert!(entry.get("all_paths").is_none() && entry.get("all_exports").is_none());
    let (list, _) = h.ok(&["id", "list"]);
    assert!(list.contains(&format!("web-admin {web_id}")), "{list}");

    // Its key manages the daemon, like any admin client.
    let daemon_id = id_of(&h, "daemon");
    h.ok(&[
        "server",
        "add",
        "here",
        &daemon_id,
        "--address",
        &daemon_addr(&h),
    ]);
    let key = h.web_key().display().to_string();
    let (show, _) = h.ok(&["--identity", &key, "remote", "here", "show"]);
    assert!(show.contains(&daemon_id), "{show}");

    // Again with no flags: kept, nothing made or changed.
    let (out, err) = h.ok(&["setup", "--no-service"]);
    assert!(out.contains(&format!("web-admin {web_id}")), "{out}");
    assert!(!err.contains("made the web admin identity"), "{err}");
    assert!(!err.contains("may manage this daemon"), "{err}");

    // The daemon cannot go while the web admin stays.
    let o = h.irsync(&["setup", "--daemon=no"]);
    assert!(!o.status.success());
    assert!(
        text(&o.stderr).contains("--web-admin=no removes it too"),
        "{}",
        text(&o.stderr)
    );
    assert!(h.daemon_pid().is_some());

    // Taken away: the entry and the key go, the daemon stays.
    let (out, err) = h.ok(&["setup", "--web-admin=no", "--no-service"]);
    assert!(err.contains("removed client web-admin"), "{err}");
    assert!(err.contains("removed the web admin identity"), "{err}");
    assert!(!out.contains("web-admin"), "{out}");
    assert!(!h.web_key().exists());
    assert!(!h.web_key().with_file_name("web_admin_ed25519.pub").exists());
    let config = h.config();
    assert!(config
        .get("clients")
        .and_then(|c| c.get("web-admin"))
        .is_none());
    assert!(h.daemon_pid().is_some());
    let (_, err) = h.ok(&["setup", "--web-admin=no", "--no-service"]);
    assert!(err.contains("no web admin was set up here"), "{err}");
}

#[test]
fn the_web_admin_needs_the_daemon_and_makes_nothing_without_it() {
    let h = Home::new();
    let o = h.irsync(&["setup", "--client=no", "--daemon=no", "--web-admin=yes"]);
    assert!(!o.status.success());
    assert!(
        text(&o.stderr).contains("add --daemon=yes"),
        "{}",
        text(&o.stderr)
    );
    assert!(!h.web_key().exists());
    assert!(!h.daemon_key().exists());
}

#[test]
fn a_client_of_the_name_web_admin_with_another_key_is_left_alone() {
    let h = Home::new();
    let other = iroh::SecretKey::from_bytes(&[3; 32]).public().to_string();
    h.ok(&["client", "add", "web-admin", &other]);
    let o = h.irsync(&[
        "setup",
        "--client=no",
        "--daemon=yes",
        "--web-admin=yes",
        "--no-service",
    ]);
    assert!(!o.status.success());
    let err = text(&o.stderr);
    assert!(
        err.contains("a client named web-admin with another id"),
        "{err}"
    );
    assert_eq!(
        h.config()["clients"]["web-admin"]["client_id"].as_str(),
        Some(other.as_str())
    );
}

#[cfg(target_os = "linux")]
#[test]
fn the_web_admin_runs_as_a_service_beside_the_daemon_and_says_where_to_finish() {
    let mut h = Home::new();
    h.systemd = true;
    let config = h.path().join(".config/irsync/irsync.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("[web_admin]\nlisten = \"127.0.0.1:0\"\n");
    std::fs::write(&config, text).unwrap();
    let (_, err) = h.ok(&["setup", "--client=no", "--daemon=yes", "--web-admin=yes"]);
    let unit = h
        .path()
        .join(".config/systemd/user/irsync-web-admin.service");
    let text = std::fs::read_to_string(&unit).unwrap_or_else(|e| panic!("{e}: {err}"));
    assert!(text.contains("\"web-admin\" \"--config\""), "{text}");
    assert!(
        h.service_log()
            .contains("systemctl --user enable --now irsync-web-admin"),
        "{}",
        h.service_log()
    );
    assert!(
        err.contains("made the web admin's self-signed certificate"),
        "{err}"
    );
    assert!(
        err.contains("started the web admin as a user service"),
        "{err}"
    );
    assert!(err.contains("Finish setup at https://127.0.0.1:"), "{err}");
    assert!(err.contains("one-time code: "), "{err}");
    assert!(err.contains("certificate:   SHA-256 "), "{err}");

    // Again: restarted on this build, with a new code.
    let (_, err) = h.ok(&["setup"]);
    assert!(err.contains("restarted the web admin"), "{err}");
    assert!(err.contains("one-time code: "), "{err}");

    let (_, err) = h.ok(&["setup", "--web-admin=no"]);
    assert!(
        h.service_log()
            .contains("systemctl --user disable --now irsync-web-admin"),
        "{}",
        h.service_log()
    );
    assert!(err.contains("stopped the web admin"), "{err}");
    assert!(!unit.exists(), "{err}");
    // The daemon's service stays.
    assert!(h
        .path()
        .join(".config/systemd/user/irsync.service")
        .exists());
}
