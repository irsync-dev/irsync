//! `irsync show`, `show --debug` and `show --debug=json`, each hidden and
//! unhidden, run against a made-up install (ADR-0042).
mod common;

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use common::{irsync_command, StateHome};

const CLOSING: &str =
    "Private details are hidden (names, paths, ids, host and user); --redacted=no shows them.";

/// The headings of the human report, and the keys of the JSON one.
const GROUPS: [&str; 12] = [
    "irsync",
    "binary",
    "path",
    "config",
    "client identity",
    "daemon identity",
    "state",
    "daemon",
    "service",
    "index",
    "environment",
    "system",
];

/// A passphrase that must never show up in any output.
const SETUP_PASSPHRASE: &str = "setup-word-4711";

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    state_home: PathBuf,
    config: PathBuf,
    state_dir: PathBuf,
    root: PathBuf,
    fake_bin: PathBuf,
    client_id: String,
    daemon_id: String,
    index_hash: String,
    /// The binary under test, as the product reports it.
    exe: PathBuf,
    user: Option<String>,
    host: Option<String>,
    /// Holds the daemon lock for the length of the test.
    _lock: File,
}

impl Fixture {
    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut c = irsync_command(&self.home);
        c.args(args)
            .state_home(&self.state_home)
            .env("IRSYNC_TEST_SERVICE_BIN_DIR", &self.fake_bin)
            .env_remove("IRSYNC_PASSPHRASE")
            .env_remove("RUST_LOG")
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Runs `args`, expects success, and returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap()
    }
}

/// A name worth looking for in the output: long enough, and not a word
/// that legitimately appears in it.
fn worth_checking(v: &str) -> bool {
    // "user", "root", "localhost" and the like are words irsync itself prints.
    const COMMON: [&str; 5] = ["user", "root", "localhost", "home", "irsync"];
    v.chars().count() >= 4 && !COMMON.contains(&v.to_lowercase().as_str())
}

/// Fails when a stand-in in `text` is glued to the rest of a word or
/// folder name (`<root-1>base`, `/<set>/`): a value hidden inside a longer
/// one.
fn assert_whole_standins(text: &str, args: &[&str]) {
    for standin in ["<root-", "<set>", "<user>", "<host>", "<uid>"] {
        for (at, _) in text.match_indices(standin) {
            let end = at + text[at..].find('>').unwrap() + 1;
            let after = text[end..].chars().next();
            assert!(
                !after.is_some_and(|c| c.is_ascii_alphanumeric()),
                "{args:?}: a stand-in cuts into a word at {:?}:\n{text}",
                &text[at.saturating_sub(20)..(end + 10).min(text.len())]
            );
        }
    }
}

fn fake_systemctl(dir: &Path, is_active: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let script = format!(
        "#!/bin/sh\n\
         echo called >> \"$0.marker\"\n\
         case \"$2\" in\n\
         show-environment) echo HOME=$HOME ;;\n\
         is-active) echo {is_active}; [ {is_active} = active ] ;;\n\
         esac\n"
    );
    let path = dir.join("systemctl");
    std::fs::write(&path, script).unwrap();
    common::set_mode_where_modes_exist(&path, 0o755).unwrap();
}

fn fixture() -> Fixture {
    fixture_with(false)
}

fn fixture_with(bad_config: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let user = irsync_engine::platform::user_name(irsync_engine::platform::euid());
    let host = irsync_engine::platform::host_name().ok();
    let home = dir.path().join("home");
    // Outside the home, the state lives under a folder named after the
    // user, so a leaked user name shows up in the paths too. The root's
    // path, `…/data`, starts the state's, `…/database/…`: hiding the root
    // must not cut into it.
    let state_home = dir
        .path()
        .join("database")
        .join(user.as_deref().unwrap_or("someone"));
    let root = dir.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("one.txt"), "one\n").unwrap();
    let fake_bin = dir.path().join("fake-bin");
    fake_systemctl(&fake_bin, "inactive");
    let pf = dir.path().join("pass");
    irsync_engine::fs::private::write(&pf, format!("{SETUP_PASSPHRASE}\n")).unwrap();
    let mut fx = Fixture {
        config: home.join(".config").join("irsync").join("irsync.toml"),
        state_dir: state_home.join("irsync"),
        _lock: tempfile::tempfile().unwrap(),
        _dir: dir,
        home,
        state_home,
        root,
        fake_bin,
        client_id: String::new(),
        daemon_id: String::new(),
        index_hash: String::new(),
        exe: PathBuf::new(),
        user,
        host,
    };
    let other = |n: u8| iroh::SecretKey::from_bytes(&[n; 32]).public().to_string();
    let root = fx.root.display().to_string();
    fx.ok(&["server", "add", "a", &other(1)]);
    fx.ok(&["server", "add", "homebox", &other(2)]);
    fx.ok(&["config", "set", "servers.homebox.ssh", "bob@example.org"]);
    fx.ok(&["client", "add", "laptop", &other(3)]);
    fx.ok(&["id", "add", "daemon"]);
    fx.ok(&["export", "add", &format!("photos:{root}")]);
    fx.ok(&["grant", "add", "photos", "laptop"]);
    fx.ok(&["index", &format!("{root}/")]);
    let pfs = pf.to_str().unwrap();
    // The client key is encrypted; only setup ever gets the passphrase.
    fx.ok(&["id", "generate", "--passphrase-file", pfs]);
    // `id show` prints the id last.
    let last = |s: String| s.trim().lines().last().unwrap().to_string();
    fx.client_id = last(fx.ok(&["id", "show", "--passphrase-file", pfs]));
    fx.daemon_id = last(fx.ok(&["id", "show", "--daemon"]));
    // The index file is named after a hash of the root.
    let names: Vec<String> = std::fs::read_dir(fx.state_dir.join("index"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".sqlite") || n.ends_with(".db"))
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    fx.index_hash = names[0].split('.').next().unwrap().to_string();
    assert!(fx.index_hash.len() >= 8, "{names:?}");
    let json: serde_json::Value =
        serde_json::from_str(&fx.ok(&["show", "--debug=json", "--redacted=no"])).unwrap();
    fx.exe = PathBuf::from(json["binary"]["path"].as_str().unwrap());
    if bad_config {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&fx.config)
            .unwrap();
        writeln!(f, "no_such_setting = 1").unwrap();
    }
    // A daemon that holds the lock: this process, writing the record a
    // daemon would.
    let lock_path = fx.state_dir.join("daemon.lock");
    let mut lock = File::options()
        .create(true)
        .truncate(true)
        .write(true)
        .read(true)
        .open(&lock_path)
        .unwrap();
    write!(
        lock,
        "pid={}\nexe={}\nversion={}\n",
        std::process::id(),
        fx.exe.display(),
        *irsync_engine::build_info::LONG_VERSION
    )
    .unwrap();
    lock.flush().unwrap();
    irsync_engine::platform::try_lock_file(&lock).unwrap();
    fx._lock = lock;
    fx
}

/// The six outputs: (flags, is it JSON).
const FORMS: [(&str, bool); 3] = [("", false), ("--debug", false), ("--debug=json", true)];

fn flags(form: &str, redacted: Option<&str>) -> Vec<String> {
    let mut v = vec!["show".to_string()];
    if !form.is_empty() {
        v.push(form.to_string());
    }
    if let Some(r) = redacted {
        v.push(r.to_string());
    }
    v
}

#[test]
fn all_six_forms() {
    let fx = fixture();
    // Each private value, in every spelling the product might print: as
    // given, and canonical (macOS reaches /var through /private/var).
    let spellings = |p: &Path| {
        let mut v = vec![p.display().to_string()];
        if let Ok(c) = std::fs::canonicalize(p) {
            v.push(c.display().to_string());
        }
        v
    };
    let mut secrets: Vec<(&str, Vec<String>)> = vec![
        ("server name", vec!["homebox".into()]),
        ("client name", vec!["laptop".into()]),
        ("export name", vec!["photos".into()]),
        ("root path", spellings(&fx.root)),
        ("state dir", spellings(&fx.state_dir)),
        ("ssh target", vec!["bob@example.org".into()]),
        ("client id", vec![fx.client_id.clone()]),
        ("daemon id", vec![fx.daemon_id.clone()]),
        ("home path", spellings(&fx.home)),
        ("index hash", vec![fx.index_hash.clone()]),
    ];
    // The user and host names are checked only when they are long enough
    // and not a word irsync prints itself.
    for (what, v) in [("user name", &fx.user), ("host name", &fx.host)] {
        if let Some(v) = v.as_ref().filter(|v| worth_checking(v)) {
            secrets.push((what, vec![v.clone()]));
        }
    }
    // JSON writes a backslash (Windows paths) as two.
    let escaped = |v: &str| {
        let q = serde_json::to_string(v).unwrap();
        q[1..q.len() - 1].to_string()
    };
    for (form, json) in FORMS {
        for redacted in [None, Some("--redacted=yes"), Some("--redacted=no")] {
            let args = flags(form, redacted);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let o = fx.run(&args);
            let out = String::from_utf8(o.stdout.clone()).unwrap();
            let err = String::from_utf8(o.stderr.clone()).unwrap();
            assert!(o.status.success(), "{args:?}: {err}");
            let hidden = redacted != Some("--redacted=no");
            if hidden {
                // Both streams, less the closing line, which is allowed.
                let all = format!("{out}\n{}", err.replace(CLOSING, "")).to_lowercase();
                for (what, vs) in &secrets {
                    for v in vs {
                        for needle in [v.clone(), escaped(v)] {
                            assert!(
                                !all.contains(&needle.to_lowercase()),
                                "{args:?} shows the {what} {v:?}:\n{out}\n{err}"
                            );
                        }
                    }
                }
                assert_whole_standins(&format!("{out}\n{err}"), &args);
                if json {
                    assert!(err.contains(CLOSING), "{args:?}: {err}");
                    assert!(!out.contains(CLOSING), "{args:?}");
                } else {
                    assert!(out.ends_with(&format!("{CLOSING}\n")), "{args:?}:\n{out}");
                }
            } else {
                for (what, vs) in &secrets {
                    // Plain `show` lists neither the index, the state folder
                    // (where the user's name is) nor the host.
                    let debug_only = ["index hash", "user name", "state dir"].contains(what);
                    if (debug_only && form.is_empty()) || *what == "host name" {
                        // The report holds no host name unless a path or
                        // variable does; it is only checked for absence.
                        continue;
                    }
                    // Any spelling will do; JSON holds the escaped one.
                    let found = vs
                        .iter()
                        .any(|v| out.contains(v) || (json && out.contains(&escaped(v))));
                    assert!(found, "{args:?} lacks the {what} {vs:?}:\n{out}");
                }
                assert!(!out.contains(CLOSING) && !err.contains(CLOSING), "{args:?}");
            }
            if json {
                let v: serde_json::Value = serde_json::from_str(&out)
                    .unwrap_or_else(|e| panic!("{args:?}: not JSON ({e}):\n{out}"));
                assert_eq!(v["format"], 1, "{args:?}");
                assert_eq!(v["redacted"], hidden, "{args:?}");
                assert!(
                    out.trim_start()
                        .starts_with("{\n  \"format\": 1,\n  \"redacted\": "),
                    "{out}"
                );
            }
        }
    }
}

#[test]
fn debug_has_every_group() {
    let fx = fixture();
    let human = fx.ok(&["show", "--debug", "--redacted=no"]);
    for g in GROUPS {
        assert!(
            human.lines().any(|l| l == format!("{g}:")),
            "no heading {g:?}:\n{human}"
        );
    }
    let json = fx.ok(&["show", "--debug=json", "--redacted=no"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    for g in GROUPS {
        assert!(v.get(g).is_some(), "no key {g:?}:\n{json}");
    }
}

/// Every file under `dir`: path, length and modification time.
fn snapshot(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd {
            let e = e.unwrap();
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            // SQLite may make or touch these when it opens an index.
            if name.ends_with("-shm") || name.ends_with("-wal") {
                continue;
            }
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                // A folder's own time changes when SQLite adds a file.
                todo.push(p.clone());
                continue;
            }
            out.push((p, m.len(), m.modified().unwrap()));
        }
    }
    out.sort();
    out
}

#[test]
fn debug_writes_nothing() {
    let fx = fixture();
    let config_dir = fx.config.parent().unwrap().to_path_buf();
    let before = (snapshot(&config_dir), snapshot(&fx.state_dir));
    for form in ["--debug", "--debug=json"] {
        for r in ["--redacted=yes", "--redacted=no"] {
            fx.ok(&["show", form, r]);
        }
    }
    let after = (snapshot(&config_dir), snapshot(&fx.state_dir));
    assert_eq!(before, after);
}

#[cfg(unix)]
#[test]
fn plain_show_never_queries_service_or_index() {
    let fx = fixture();
    let marker = fx.fake_bin.join("systemctl.marker");
    let _ = std::fs::remove_file(&marker);
    // An index file that is not a database: opening it would fail.
    for e in std::fs::read_dir(fx.state_dir.join("index")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "sqlite" || x == "db") {
            std::fs::write(&p, "garbage, not a database").unwrap();
        }
    }
    for r in ["--redacted=yes", "--redacted=no"] {
        let o = fx.run(&["show", r]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    assert!(!marker.exists(), "plain show ran systemctl");
}

#[test]
fn debug_with_bad_config_still_reports() {
    let fx = fixture_with(true);
    let o = fx.run(&["show", "--redacted=no"]);
    assert_eq!(o.status.code(), Some(1), "plain show must fail");
    let o = fx.run(&["show", "--debug", "--redacted=no"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8(o.stdout).unwrap();
    for g in GROUPS {
        assert!(
            out.lines().any(|l| l == format!("{g}:")),
            "no heading {g:?}:\n{out}"
        );
    }
    let json = fx.ok(&["show", "--debug=json", "--redacted=no"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["config"]["parses"], false, "{json}");
    assert!(
        out.lines().any(|l| l.trim() == "parses: false"),
        "no `parses: false`:\n{out}"
    );
}

#[test]
fn encrypted_key_no_prompt() {
    let fx = fixture();
    let start = Instant::now();
    for form in ["--debug", "--debug=json"] {
        let o = fx.run(&["show", form, "--redacted=no"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    // A prompt would wait for ever on the null stdin. The bound is wide
    // because a debug build takes seconds to hash its own binary.
    assert!(start.elapsed() < Duration::from_secs(60));
    let json = fx.ok(&["show", "--debug=json", "--redacted=no"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["client identity"]["encrypted"], true, "{json}");
    // And plain show reads the same key without asking.
    fx.ok(&["show", "--redacted=no"]);
}

#[test]
fn passphrase_value_never_printed() {
    let fx = fixture();
    let word = "hunter2-xyz";
    for (form, _) in FORMS {
        for r in ["--redacted=yes", "--redacted=no"] {
            let args = flags(form, Some(r));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let o = fx
                .command(&args)
                .env("IRSYNC_PASSPHRASE", word)
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}");
            let all = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            assert!(
                !all.contains(word),
                "{args:?} printed the passphrase:\n{all}"
            );
            assert!(
                !all.contains(SETUP_PASSPHRASE),
                "{args:?} printed the setup passphrase"
            );
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn service_group_with_fake_systemctl() {
    use irsync_cli::service::{unit_path, unit_text, Manager, Which};
    let fx = fixture();
    fake_systemctl(&fx.fake_bin, "active");
    let exe = fx.exe.as_path();
    let unit = unit_path(Which::Daemon, &fx.home, Manager::Systemd);
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    let text = unit_text(
        Which::Daemon,
        Manager::Systemd,
        exe,
        &fx.config,
        &fx.state_dir.join("daemon.log"),
    );
    std::fs::write(&unit, text).unwrap();
    let json = fx.ok(&["show", "--debug=json", "--redacted=no"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let s = &v["service"];
    assert_eq!(s["manager"], "systemd", "{json}");
    assert_eq!(s["written_by_irsync"], true, "{json}");
    assert_eq!(s["starts_this_binary"], true, "{json}");
    assert_eq!(s["active"], true, "{json}");
}

/// Hidden, a bad config's error keeps its kind and place and nothing of
/// the file.
#[test]
fn hidden_unknown_key_keeps_its_kind() {
    let fx = fixture_with(true);
    let o = fx.run(&["show", "--debug=json"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let json = String::from_utf8(o.stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let c = &v["config"];
    assert_eq!(c["parses"], false, "{json}");
    assert_eq!(c["error_kind"], "unknown key", "{json}");
    let error = c["error"].as_str().unwrap();
    assert!(error.starts_with("unknown key at line "), "{json}");
    assert!(!error.contains("no_such_setting"), "{json}");
}

/// An index file that is not a database is that file's error, and the
/// report goes on.
#[test]
fn debug_with_garbage_index_still_reports() {
    let fx = fixture();
    for e in std::fs::read_dir(fx.state_dir.join("index")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "sqlite") {
            std::fs::write(&p, "garbage, not a database, long enough to be read").unwrap();
        }
    }
    for r in ["--redacted=yes", "--redacted=no"] {
        let o = fx.run(&["show", "--debug=json", r]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let json = String::from_utf8(o.stdout).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let files = v["index"]["files"].as_array().unwrap();
        assert_eq!(files.len(), 1, "{json}");
        assert!(files[0]["error"].is_string(), "{r}: {json}");
        let o = fx.run(&["show", "--debug", r]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
}

/// A short plain word in an irsync variable (`IRSYNC_RSH=ssh`) shows as
/// `<set>` in the environment group, and leaves the rest of the report
/// alone: the config key `servers.….ssh` and the `irsync` folder stay.
#[test]
fn plain_word_variables_do_not_garble_the_report() {
    let fx = fixture();
    let run = |args: &[&str]| {
        let o = fx
            .command(args)
            .env("IRSYNC_RSH", "ssh")
            .env("OTEL_SERVICE_NAME", "irsync")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    };
    let human = run(&["show", "--debug"]);
    for line in [
        "servers.server-2.ssh: <set>",
        "IRSYNC_RSH: <set>",
        "OTEL_SERVICE_NAME: <set>",
    ] {
        assert!(
            human.lines().any(|l| l.trim() == line),
            "no {line:?}:\n{human}"
        );
    }
    let sep = std::path::MAIN_SEPARATOR;
    assert!(
        human.contains(&format!("~{sep}.config{sep}irsync")),
        "the config folder lost its name:\n{human}"
    );
    assert!(!human.contains("\"<set>\""), "{human}");
    let json = run(&["show", "--debug=json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let keys: Vec<&str> = v["config"]["keys"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|k| k["key"].as_str())
        .collect();
    assert!(keys.contains(&"servers.server-2.ssh"), "{keys:?}");
}

/// Plain `show` on a fresh home makes no key, says there is none, and
/// shows no private path while it does.
#[test]
fn show_on_a_fresh_home_makes_no_key_and_hides_the_home() {
    let dir = tempfile::tempdir().unwrap();
    let user = irsync_engine::platform::user_name(irsync_engine::platform::euid());
    // A home named after the user, so a leaked home path shows the name.
    let home = dir
        .path()
        .join(user.as_deref().unwrap_or("someone"))
        .join("home");
    std::fs::create_dir_all(&home).unwrap();
    let o = irsync_command(&home)
        .args(["show"])
        .env_remove("IRSYNC_PASSPHRASE")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8(o.stderr).unwrap();
    let out = String::from_utf8(o.stdout).unwrap();
    assert!(o.status.success(), "{err}");
    assert!(!err.contains("generated"), "{err}");
    assert!(out.contains("client identity: none"), "{out}");
    assert!(!common::bin::client_key(&home).exists());
    let all = format!("{out}\n{err}").to_lowercase();
    let mut needles = vec![home.display().to_string()];
    if let Ok(c) = std::fs::canonicalize(&home) {
        needles.push(c.display().to_string());
    }
    if let Some(u) = user.filter(|u| worth_checking(u)) {
        needles.push(u);
    }
    for n in needles {
        assert!(
            !all.contains(&n.to_lowercase()),
            "shows {n:?}:\n{out}\n{err}"
        );
    }
}
