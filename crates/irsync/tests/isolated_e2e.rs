//! A real `irsync daemon` and a real `irsync` client on localhost, with no
//! relay, no address lookup and no port mapper: the shape a stress harness
//! or a fork-a-receiver mode would use.

#[path = "common/bin.rs"]
mod bin;

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Stdio};

use bin::{irsync_command, StateHome};
use std::sync::mpsc;
use std::time::Duration;

/// Kills the daemon when the test ends, pass or fail.
struct DaemonGuard(Child);

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 % 251) as u8).collect()
}

/// Sends each line of `r` down `tx` until either end closes.
fn forward_lines<R: std::io::Read + Send + 'static>(r: R, tx: mpsc::Sender<String>) {
    std::thread::spawn(move || {
        for line in BufReader::new(r).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
}

/// Drops ANSI colour sequences, which tracing emits even on a pipe.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find("\x1b[") {
        out.push_str(&rest[..i]);
        rest = &rest[i + 2..];
        rest = rest.find('m').map_or("", |j| &rest[j + 1..]);
    }
    out.push_str(rest);
    out
}

/// Waits for a line on `rx` matching `pred`, giving up after 15 s.
fn expect_line(rx: &mpsc::Receiver<String>, what: &str, pred: impl Fn(&str) -> bool) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let line = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no line matching {what} within 15 s"));
        let line = plain(&line);
        if pred(&line) {
            return line;
        }
    }
}

/// Runs the client with a clean environment and a wall-clock bound: a hung
/// run is killed and fails the test instead of blocking it.
fn run_client(args: &[&str], tmp: &Path) -> std::process::Output {
    run_client_env(args, tmp, &[])
}

/// [`run_client`] with extra environment variables.
fn run_client_env(args: &[&str], tmp: &Path, env: &[(&str, &Path)]) -> std::process::Output {
    use std::io::Read;
    let mut child = irsync_command(tmp.join("home"))
        .args(args)
        .state_home(tmp.join("xdg"))
        // An unknown host is tried as an ssh destination; never reach out.
        .env("IRSYNC_RSH", "false")
        .env_remove("IRSYNC_PASSPHRASE")
        .env_remove("RUST_LOG")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let drain = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = r.read_to_end(&mut v);
            v
        })
    };
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("irsync {args:?} did not finish within 60 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    std::process::Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    }
}

/// A daemon on localhost exporting `m` (read-write for the client's
/// identity, created under `tmp/home`) at `tmp/dst`.
struct Daemon {
    guard: DaemonGuard,
    /// Its stderr, line by line.
    erx: mpsc::Receiver<String>,
    id: iroh::EndpointId,
    listen: SocketAddr,
    config: std::path::PathBuf,
    client_key: std::path::PathBuf,
}

fn start_daemon(tmp: &Path) -> Daemon {
    // The client's identity in its home: `irsync id add` makes it, and
    // `irsync id show` prints its EndpointId (the last line).
    let key = bin::client_key(tmp.join("home"));
    let config_path = tmp.join("irsync.toml");
    let o = run_client(
        &["id", "add", "--config", config_path.to_str().unwrap()],
        tmp,
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = run_client(
        &["id", "show", "--config", config_path.to_str().unwrap()],
        tmp,
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let client_id = String::from_utf8(o.stdout)
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .to_string();

    irsync_engine::fs::private::write(
        tmp.join("irsync.toml"),
        format!(
            "state_dir = {:?}\n[daemon]\nidentity = {:?}\n\
             relay = \"disabled\"\nportmap = false\n\
             dht = false\ndns = false\nmdns = false\n",
            tmp.join("state"),
            tmp.join("daemon_key"),
        ),
    )
    .unwrap();
    // The daemon never makes its own key.
    if tmp.join("daemon_key").symlink_metadata().is_err() {
        irsync_engine::identity::generate_openssh(&tmp.join("daemon_key"), "irsync-daemon")
            .unwrap();
    }
    append_config(
        &tmp.join("irsync.toml"),
        format!(
            "[exports.m]\npath = {:?}\nrw = [\"{}\"]\n",
            tmp.join("dst"),
            client_id
        ),
    )
    .unwrap();

    let child = irsync_command(tmp.join("daemon-home"))
        .args(["daemon", "-vv", "--config"])
        .arg(tmp.join("irsync.toml"))
        .args(["--listen", "127.0.0.1:0"])
        .env_remove("IRSYNC_PASSPHRASE")
        .env_remove("RUST_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut daemon = DaemonGuard(child);
    let (tx, rx) = mpsc::channel::<String>();
    forward_lines(daemon.0.stdout.take().unwrap(), tx);
    let (etx, erx) = mpsc::channel::<String>();
    forward_lines(daemon.0.stderr.take().unwrap(), etx);

    let (mut id, mut listen) = (None, None);
    while listen.is_none() {
        let line = rx
            .recv_timeout(Duration::from_secs(15))
            .expect("daemon printed no 'listening on:' line within 15 s");
        if let Some(rest) = line.strip_prefix("endpoint id: ") {
            id = Some(irsync_engine::identity::parse_endpoint_id(rest.trim()).unwrap());
        } else if let Some(rest) = line.strip_prefix("listening on: ") {
            assert!(id.is_some(), "'listening on:' came before 'endpoint id:'");
            listen = Some(rest.trim().parse::<SocketAddr>().unwrap());
        } else {
            panic!("unexpected stdout line {line:?}");
        }
    }
    let (id, listen) = (id.unwrap(), listen.unwrap());
    assert_eq!(listen.ip().to_string(), "127.0.0.1");
    assert_ne!(listen.port(), 0);
    Daemon {
        guard: daemon,
        erx,
        id,
        listen,
        config: config_path,
        client_key: key,
    }
}

#[test]
fn client_and_daemon_sync_over_localhost_with_no_relay_or_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    for d in ["src/sub", "dst", "home", "xdg"] {
        std::fs::create_dir_all(tmp.join(d)).unwrap();
    }
    std::fs::write(tmp.join("src/a.txt"), b"hello").unwrap();
    std::fs::write(tmp.join("src/sub/b.bin"), bytes(64 * 1024)).unwrap();

    let Daemon {
        guard: _daemon,
        erx,
        id,
        listen,
        config: _,
        client_key: key,
    } = start_daemon(tmp);

    let address = format!("localhost:{}", listen.port());
    let src = format!("{}/", tmp.join("src").display());
    let dest = format!("{id}:m/");
    let config = tmp.join("irsync.toml");
    let args = [
        "-avv",
        "--reconnect",
        "0",
        "--address",
        &address,
        "--config",
        config.to_str().unwrap(),
        &src,
        &dest,
    ];
    let o = run_client(&args, tmp);
    assert!(
        o.status.success(),
        "client failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    // Both ends announce their own build at startup, at info (-vv on the client).
    let build = irsync_engine::build_info::BuildInfo::current();
    let own = format!(
        "version={} commit={} dirty={} date={}",
        build.version,
        build.commit,
        build.dirty.map_or("unknown".to_string(), |d| d.to_string()),
        build.date_label()
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.lines()
            .map(plain)
            .any(|l| l.contains("INFO") && l.contains("starting") && l.contains(&own)),
        "client stderr lacks its startup line:\n{err}"
    );
    expect_line(&erx, "daemon startup line", |l| {
        l.contains("INFO") && l.contains("starting") && l.contains(&own)
    });
    // Each end also reports the other's build once the session is up;
    // both ends run this same binary here.
    let peer = format!(
        "peer_version={} peer_commit={} peer_dirty={} peer_date={}",
        build.version,
        build.commit,
        build.dirty_label(),
        build.date_label()
    );
    assert!(
        err.lines()
            .map(plain)
            .any(|l| l.contains("session started") && l.contains(&peer)),
        "client stderr lacks the daemon's build:\n{err}"
    );
    expect_line(&erx, "daemon session line with the client's build", |l| {
        l.contains("session started") && l.contains(&peer)
    });
    assert!(key.exists(), "client identity under HOME");
    assert_eq!(std::fs::read(tmp.join("dst/a.txt")).unwrap(), b"hello");
    assert_eq!(
        std::fs::read(tmp.join("dst/sub/b.bin")).unwrap(),
        bytes(64 * 1024)
    );

    // A second run through the same addresses is a no-op and still succeeds.
    let o = run_client(&args, tmp);
    assert!(
        o.status.success(),
        "second client run failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// The roots of the index files under `state`.
/// With `--address` the client binds to the one local address it reaches
/// the daemon from, so it offers the daemon no other address to open a
/// second path to. Bound to every interface, it would offer this machine's
/// LAN, VPN and Docker addresses too. On a machine with loopback only, this
/// passes either way.
#[test]
fn address_mode_offers_only_the_address_it_dials_from() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    for d in ["src", "dst", "home", "xdg"] {
        std::fs::create_dir_all(tmp.join(d)).unwrap();
    }
    std::fs::write(tmp.join("src/a.bin"), bytes(256 * 1024)).unwrap();
    let d = start_daemon(tmp);
    let address = d.listen.to_string();
    let src = format!("{}/", tmp.join("src").display());
    let dest = format!("{}:m/", d.id);
    let config = tmp.join("irsync.toml");
    let args = [
        "-a",
        "--reconnect",
        "0",
        "--address",
        &address,
        "--config",
        config.to_str().unwrap(),
        &src,
        &dest,
    ];
    // iroh logs the candidates of each holepunching round at debug.
    let log = Path::new("warn,iroh::_events::qnt=debug");
    let o = run_client_env(&args, tmp, &[("RUST_LOG", log)]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "client failed: {err}");
    let rounds: Vec<String> = err
        .lines()
        .map(plain)
        .filter(|l| l.contains("local_candidates="))
        .collect();
    assert!(!rounds.is_empty(), "no holepunching round logged:\n{err}");
    for round in &rounds {
        let local = round
            .split("local_candidates={")
            .nth(1)
            .and_then(|r| r.split('}').next())
            .unwrap_or_else(|| panic!("no candidate list in {round:?}"));
        for addr in local.split(", ") {
            assert!(
                addr.starts_with("127.0.0.1:"),
                "client offered {addr}, not only 127.0.0.1: {round}"
            );
        }
    }
    assert_eq!(
        std::fs::read(tmp.join("dst/a.bin")).unwrap(),
        bytes(256 * 1024)
    );
}

fn index_roots(state: &Path) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir(state.join("index")) else {
        return Vec::new();
    };
    rd.filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "sqlite"))
        .filter_map(|p| irsync_engine::index::Index::root_of_file(&p).unwrap())
        .collect()
}

#[test]
fn client_index_lives_under_the_configured_state_dir() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    for d in ["src", "dst", "home", "xdg"] {
        std::fs::create_dir_all(tmp.join(d)).unwrap();
    }
    std::fs::write(tmp.join("src/a.txt"), b"hello").unwrap();
    let Daemon {
        guard: _daemon,
        id,
        listen,
        config,
        ..
    } = start_daemon(tmp);
    let address = format!("127.0.0.1:{}", listen.port());
    let src = format!("{}/", tmp.join("src").display());
    let dest = format!("{id}:m/");
    let o = run_client(
        &[
            "-a",
            "--reconnect",
            "0",
            "--address",
            &address,
            "--config",
            config.to_str().unwrap(),
            &src,
            &dest,
        ],
        tmp,
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let src_root = tmp.join("src").canonicalize().unwrap();
    let roots = index_roots(&tmp.join("state"));
    assert!(
        roots
            .iter()
            .any(|r| r.canonicalize().ok().as_ref() == Some(&src_root)),
        "no index for {} under state_dir: {roots:?}",
        src_root.display()
    );
    assert_eq!(
        index_roots(&tmp.join("xdg/irsync")),
        Vec::<std::path::PathBuf>::new()
    );
}

#[test]
fn unresolvable_address_fails_before_the_identity_is_needed() {
    use ssh_key::{getrandom::SysRng, rand_core::UnwrapErr, Algorithm, LineEnding, PrivateKey};
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    for d in ["src", "home", "xdg"] {
        std::fs::create_dir_all(tmp.join(d)).unwrap();
    }
    irsync_engine::fs::private::write(tmp.join("empty_config"), b"").unwrap();
    // An encrypted key: loading it without a passphrase would fail, so the
    // address error can only come first if resolution runs before loading.
    let key = tmp.join("enc_key");
    let mut rng = UnwrapErr(SysRng);
    PrivateKey::random(&mut rng, Algorithm::Ed25519)
        .unwrap()
        .encrypt(&mut rng, "hunter2")
        .unwrap()
        .write_openssh_file(&key, LineEnding::LF)
        .unwrap();
    let id = iroh::SecretKey::generate().public().to_string();
    let src = format!("{}/", tmp.join("src").display());
    let dest = format!("{id}:m/");
    let config = tmp.join("empty_config");
    let o = run_client(
        &[
            "--address",
            "no-such-host.invalid:9",
            "--identity",
            key.to_str().unwrap(),
            "--config",
            config.to_str().unwrap(),
            &src,
            &dest,
        ],
        tmp,
    );
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("resolving address no-such-host.invalid:9"),
        "{err}"
    );
    assert!(!err.contains("IRSYNC_PASSPHRASE"), "{err}");
}

#[test]
fn unknown_name_error_names_hosts_file() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    std::fs::create_dir_all(tmp.join("home")).unwrap();
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    let o = run_client(
        &[
            "-a",
            "--config",
            tmp.join("irsync.toml").to_str().unwrap(),
            tmp.join("src/").to_str().unwrap(),
            "home:photos/",
        ],
        tmp,
    );
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("home is not a saved server or an EndpointId")
            && err.contains("saved servers are in")
            && err.contains("irsync.toml")
            && err.contains("irsync pair home"),
        "{err}"
    );
}

#[test]
fn no_listening_line_when_startup_fails_after_bind() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    std::fs::create_dir_all(tmp.join("dst")).unwrap();
    // state_dir is a regular file, so opening the export index fails.
    std::fs::write(tmp.join("state"), b"not a directory").unwrap();
    irsync_engine::fs::private::write(
        tmp.join("irsync.toml"),
        format!(
            "state_dir = {:?}\n[daemon]\nidentity = {:?}\n\
             relay = \"disabled\"\nportmap = false\n\
             dht = false\ndns = false\nmdns = false\n",
            tmp.join("state"),
            tmp.join("daemon_key"),
        ),
    )
    .unwrap();
    append_config(
        &tmp.join("irsync.toml"),
        format!("[exports.m]\npath = {:?}\n", tmp.join("dst")),
    )
    .unwrap();
    let o = irsync_command(tmp.join("daemon-home"))
        .args(["daemon", "--config"])
        .arg(tmp.join("irsync.toml"))
        .args(["--listen", "127.0.0.1:0"])
        .env_remove("IRSYNC_PASSPHRASE")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!o.status.success(), "daemon should fail to start");
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        !out.contains("listening on:"),
        "ready lines printed although startup failed:\n{out}"
    );
}

#[test]
fn no_exports_warning_names_the_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    std::fs::create_dir_all(tmp.join("state")).unwrap();
    irsync_engine::fs::private::write(
        tmp.join("irsync.toml"),
        format!(
            "state_dir = {:?}\n[daemon]\nidentity = {:?}\n\
             relay = \"disabled\"\nportmap = false\n\
             dht = false\ndns = false\nmdns = false\n",
            tmp.join("state"),
            tmp.join("daemon_key"),
        ),
    )
    .unwrap();
    irsync_engine::identity::generate_openssh(&tmp.join("daemon_key"), "irsync-daemon").unwrap();
    let child = irsync_command(tmp.join("daemon-home"))
        .args(["daemon", "--config"])
        .arg(tmp.join("irsync.toml"))
        .args(["--listen", "127.0.0.1:0"])
        .env_remove("IRSYNC_PASSPHRASE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut daemon = DaemonGuard(child);
    let (tx, rx) = mpsc::channel::<String>();
    forward_lines(daemon.0.stdout.take().unwrap(), tx);
    let (etx, erx) = mpsc::channel::<String>();
    forward_lines(daemon.0.stderr.take().unwrap(), etx);
    expect_line(&rx, "listening on:", |l| l.starts_with("listening on: "));
    let warn = expect_line(&erx, "no exports warning", |l| {
        l.contains("no exports defined in")
    });
    assert!(
        warn.contains(&tmp.join("irsync.toml").display().to_string()),
        "{warn}"
    );
}

#[test]
fn very_verbose_prints_one_summary_per_session() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    for d in ["dst", "home", "xdg"] {
        std::fs::create_dir_all(tmp.join(d)).unwrap();
    }
    let srcs: Vec<String> = (1..=3)
        .map(|i| {
            let d = tmp.join(format!("s{i}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("f.bin"), bytes(4096 * i)).unwrap();
            d.display().to_string()
        })
        .collect();
    let d = start_daemon(tmp);
    let (address, dest) = (
        format!("localhost:{}", d.listen.port()),
        format!("{}:m/", d.id),
    );
    let mut args = vec![
        "-vv",
        "--reconnect",
        "0",
        "--address",
        &address,
        "--config",
        d.config.to_str().unwrap(),
    ];
    args.extend(srcs.iter().map(String::as_str));
    args.push(&dest);
    let o = run_client(&args, tmp);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    let at = |needle: &str| {
        out.find(needle)
            .unwrap_or_else(|| panic!("no {needle:?} in:\n{out}"))
    };
    let (a, b, c) = (at("session 1/3"), at("session 2/3"), at("session 3/3"));
    assert!(a < b && b < c, "{out}");
    assert!(c < at("\nsent "), "{out}");
    assert_eq!(out.matches("session ").count(), 3, "{out}");
    assert_header(&out, "session 1/3", &srcs[0], &dest);
}

/// Checks that the summary block `session` in `out` names the push from
/// `src` to `dest`. The header wraps at 80 columns, and a long temp dir
/// (macOS) pushes the source onto a line of its own, where one longer still
/// is cut and ends in `…`.
fn assert_header(out: &str, session: &str, src: &str, dest: &str) {
    let flat = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown = flat
        .split_once(&format!("{session} push "))
        .and_then(|(_, rest)| rest.split_once(&format!(" -> {dest}")))
        .map(|(shown, _)| shown)
        .unwrap_or_else(|| panic!("no header of {session} in:\n{out}"));
    let named = match shown.strip_suffix('…') {
        Some(start) => start.len() > 40 && src.starts_with(start),
        None => shown == src,
    };
    assert!(named, "{shown:?} is not {src:?} in:\n{out}");
}

#[test]
fn very_verbose_prints_a_summary_for_a_failed_session() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path();
    for d in ["dst", "home", "xdg", "src"] {
        std::fs::create_dir_all(tmp.join(d)).unwrap();
    }
    std::fs::write(tmp.join("src/f.bin"), bytes(4096)).unwrap();
    let d = start_daemon(tmp);
    let address = format!("localhost:{}", d.listen.port());
    // An export the daemon does not have: the session is refused.
    let dest = format!("{}:nope/", d.id);
    let src = tmp.join("src").display().to_string();
    let o = run_client(
        &[
            "-vv",
            "--reconnect",
            "0",
            "--address",
            &address,
            "--config",
            d.config.to_str().unwrap(),
            &src,
            &dest,
        ],
        tmp,
    );
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert!(!o.status.success(), "{out}\n{err}");
    assert!(err.contains("nope"), "{err}");
    // The failed session still gets its summary block, with its wall time.
    assert_header(&out, "session 1/1", &src, &dest);
    assert!(out.contains(" wall "), "{out}");
}

/// Pushes `src/` (a readable file and one with mode 000, which the sender
/// must give up on) through a real daemon, with the file report on or off.
/// Returns the client's output.
#[cfg(unix)]
fn push_unreadable(tmp: &Path, report: Option<&Path>) -> std::process::Output {
    push_unreadable_with(tmp, report, &[])
}

/// [`push_unreadable`] with extra flags before the operands.
#[cfg(unix)]
fn push_unreadable_with(tmp: &Path, report: Option<&Path>, flags: &[&str]) -> std::process::Output {
    for d in ["src", "dst", "home", "xdg"] {
        std::fs::create_dir_all(tmp.join(d)).unwrap();
    }
    std::fs::write(tmp.join("src/ok.txt"), b"fine").unwrap();
    let bad = tmp.join("src/bad.bin");
    std::fs::write(&bad, bytes(4096)).unwrap();
    irsync_engine::platform::testutil::set_mode(&bad, 0o000).unwrap();
    let d = start_daemon(tmp);
    let address = format!("localhost:{}", d.listen.port());
    let src = format!("{}/", tmp.join("src").display());
    let dest = format!("{}:m/", d.id);
    let config = tmp.join("irsync.toml");
    let mut args = vec![
        "-a",
        "--reconnect",
        "0",
        "--address",
        &address,
        "--config",
        config.to_str().unwrap(),
    ];
    args.extend_from_slice(flags);
    args.extend([src.as_str(), dest.as_str()]);
    let env: Vec<(&str, &Path)> = report
        .map(|p| vec![(irsync_engine::file_report::ENV, p)])
        .unwrap_or_default();
    run_client_env(&args, tmp, &env)
}

#[cfg(unix)]
fn running_as_root() -> bool {
    // Mode 000 does not stop root from reading.
    irsync_engine::platform::is_root()
}

#[test]
#[cfg(unix)]
fn file_report_lists_a_given_up_file_when_the_variable_is_set() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("report.jsonl");
    assert_eq!(
        push_unreadable(dir.path(), Some(&report)).status.code(),
        Some(23)
    );
    let text = std::fs::read_to_string(&report).expect("the report file exists");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(lines[0].contains("\"event\":\"gave_up\""), "{text}");
    // "bad.bin" in hex.
    assert!(
        lines[0].contains("\"path_hex\":\"6261642e62696e\""),
        "{text}"
    );
    assert!(lines[0].contains("\"path\":\"bad.bin\""), "{text}");
}

#[test]
#[cfg(unix)]
fn file_report_is_not_written_when_the_variable_is_unset() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(push_unreadable(dir.path(), None).status.code(), Some(23));
    // No file named like a report appeared anywhere under the test's tree.
    let mut stack = vec![dir.path().to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_lowercase();
            assert!(!name.contains("report"), "unexpected file {p:?}");
            if e.file_type().unwrap().is_dir() {
                stack.push(p);
            }
        }
    }
}

#[test]
#[cfg(unix)]
fn file_report_that_cannot_be_opened_is_said_on_stderr_and_the_sync_goes_on() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("no/such/dir/report.jsonl");
    let o = push_unreadable(dir.path(), Some(&report));
    assert_eq!(o.status.code(), Some(23));
    assert!(!report.exists());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("cannot open the file report"), "{err}");
}

/// The lines of `err` that name `bad.bin`.
#[cfg(unix)]
fn bad_bin_lines(err: &str) -> usize {
    err.lines().filter(|l| l.contains("bad.bin")).count()
}

#[test]
#[cfg(unix)]
fn by_default_a_sync_prints_nothing_but_its_errors_each_once() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let o = push_unreadable(dir.path(), None);
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert_eq!(o.status.code(), Some(23), "{out}\n{err}");
    assert_eq!(out, "", "{err}");
    assert_eq!(bad_bin_lines(&err), 1, "{err}");
}

#[test]
#[cfg(unix)]
fn quiet_still_prints_errors() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let o = push_unreadable_with(dir.path(), None, &["-q"]);
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert_eq!(o.status.code(), Some(23), "{out}\n{err}");
    assert_eq!(out, "", "{err}");
    assert_eq!(bad_bin_lines(&err), 1, "{err}");
}

#[test]
#[cfg(unix)]
fn verbose_lists_files_and_the_trailer_but_no_session_summary() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let o = push_unreadable_with(dir.path(), None, &["-v"]);
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert_eq!(o.status.code(), Some(23), "{out}\n{err}");
    assert!(out.lines().any(|l| l == "ok.txt"), "{out}");
    assert!(
        out.contains("\nsent ") && out.contains("total size is "),
        "{out}"
    );
    assert!(!out.contains("session 1/"), "{out}");
    assert_eq!(bad_bin_lines(&err), 1, "{err}");
}

/// Appends `text` to the config file at `path`.
fn append_config(path: &std::path::Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(text.as_ref())
}
