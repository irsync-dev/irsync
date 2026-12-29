//! Invites and `irsync pair --code` (ADR-0059), with the real binaries: an
//! admin makes an invite with `irsync remote SERVER invite add`, and a new
//! device pairs by pasting its code, with nothing copied by hand and no ssh.

mod common;

use std::path::{Path, PathBuf};

use common::{irsync_bin as irsync, irsync_bin_env, spawn_daemon_binary, BinaryDaemon};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::Paths;
use irsync_engine::invite_code::Code;

fn stderr(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ok(home: &Path, args: &[&str]) -> String {
    let o = irsync(home, args);
    assert!(o.status.success(), "{args:?}: {}", stderr(&o));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// What a refused code says, whatever the reason.
const REFUSED: &str = "the server refused this invite code";

struct Setup {
    daemon: BinaryDaemon,
    dir: PathBuf,
    server: PathBuf,
    /// A client with `admin = "rw"` as `granted`, which saved the server as `myserver`.
    admin: PathBuf,
    /// Last, so it is dropped last: Windows keeps what is still open.
    _dir: tempfile::TempDir,
}

impl Setup {
    /// A device with a client key of its own that the server does not know.
    fn device(&self, name: &str) -> PathBuf {
        let home = self.dir.join(name);
        std::fs::create_dir_all(&home).unwrap();
        common::bin::add_client_key(&home);
        home
    }

    /// `irsync pair --code CODE [ARGS]` on `home`, whose host name is `host`.
    fn pair(&self, home: &Path, host: &str, code: &str, args: &[&str]) -> std::process::Output {
        let mut all = vec!["pair", "--code", code];
        all.extend_from_slice(args);
        irsync_bin_env(
            home,
            None,
            &[("IRSYNC_TEST_HOSTNAME", Path::new(host))],
            &all,
        )
    }

    /// A new invite's code.
    fn invite(&self, grants: &[&str]) -> String {
        let mut args = vec!["remote", "myserver", "invite", "add"];
        args.extend_from_slice(grants);
        ok(&self.admin, &args).trim().to_string()
    }

    fn server_config(&self) -> Config {
        let path = common::bin::locations(&self.server).config.unwrap();
        Config::load(&Paths::resolve(Some(&path))).unwrap()
    }
}

fn setup() -> Setup {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let server = dir.join("server/home");
    let admin = dir.join("admin/home");
    std::fs::create_dir_all(server.join("Photos")).unwrap();
    std::fs::create_dir_all(server.join("Music")).unwrap();
    std::fs::create_dir_all(&admin).unwrap();
    let daemon = spawn_daemon_binary(&server);
    common::bin::add_client_key(&admin);
    let admin_id = ok(&admin, &["id", "show"])
        .lines()
        .last()
        .unwrap()
        .to_string();
    ok(
        &admin,
        &[
            "server",
            "add",
            "myserver",
            &daemon.id.to_string(),
            "--address",
            &format!("127.0.0.1:{}", daemon.listen.port()),
        ],
    );
    ok(&server, &["client", "add", "granted", &admin_id]);
    ok(&server, &["client", "set", "granted", "admin=rw"]);
    ok(&server, &["export", "add", "photos:~/Photos"]);
    ok(&server, &["export", "add", "music:~/Music"]);
    Setup {
        _dir: tmp,
        daemon,
        dir,
        server,
        admin,
    }
}

#[test]
fn a_device_pairs_with_a_code_and_syncs_with_exactly_its_grants() {
    let s = setup();
    let code = s.invite(&["photos=rw", "music=ro"]);
    let parsed = Code::decode(&code).unwrap();
    assert_eq!(parsed.daemon, s.daemon.id);
    // The test daemon runs without relays and lookups: the code says where.
    assert!(!parsed.addresses.is_empty());
    let laptop = s.device("laptop");
    let o = s.pair(&laptop, "laptop", &code, &["mybox"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stderr(&o).contains("paired with mybox"), "{}", stderr(&o));
    assert!(stderr(&o).contains("mybox:photos (rw)"), "{}", stderr(&o));
    assert!(stderr(&o).contains("mybox:music (ro)"), "{}", stderr(&o));
    // The server knows the laptop by its host name, with the invite's
    // grants and no right.
    let config = s.server_config();
    let entry = config.clients.get("laptop").expect("the laptop's entry");
    assert_eq!(entry.admin, None);
    assert_eq!(entry.all_paths, None);
    assert_eq!(entry.all_exports, None);
    let listed = ok(&s.server, &["grant", "list", "laptop"]);
    assert!(listed.contains("photos: rw"), "{listed}");
    assert!(listed.contains("music: ro"), "{listed}");
    // The laptop syncs with the name it saved.
    let work = laptop.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("a.jpg"), b"a").unwrap();
    let o = irsync(
        &laptop,
        &[
            "-a",
            &work.join("a.jpg").display().to_string(),
            "mybox:photos/",
        ],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(std::fs::read(s.server.join("Photos/a.jpg")).unwrap(), b"a");
    // The invite is gone, and the audit log names who made it.
    assert_eq!(ok(&s.admin, &["remote", "myserver", "invite", "list"]), "");
    let log = std::fs::read_to_string(&s.daemon.log).unwrap();
    assert!(log.contains("admin: granted paired client laptop"), "{log}");
}

#[test]
fn used_wrong_and_cancelled_codes_are_refused_alike() {
    let s = setup();
    let code = s.invite(&["photos=rw"]);
    let first = s.device("first");
    let o = s.pair(&first, "first", &code, &["mybox"]);
    assert!(o.status.success(), "{}", stderr(&o));
    // Used.
    let second = s.device("second");
    let o = s.pair(&second, "second", &code, &["mybox"]);
    assert!(!o.status.success());
    assert!(stderr(&o).contains(REFUSED), "used: {}", stderr(&o));
    // No invite open at all: the key is refused before it can say anything.
    let o = s.pair(&second, "second", &code, &["mybox"]);
    assert!(stderr(&o).contains(REFUSED), "none open: {}", stderr(&o));
    // Wrong: the right server, another secret, while an invite is open.
    let open = s.invite(&["photos=rw"]);
    let mut wrong = Code::decode(&open).unwrap();
    wrong.secret[0] ^= 1;
    let o = s.pair(&second, "second", &wrong.encode(), &["mybox"]);
    assert!(stderr(&o).contains(REFUSED), "wrong: {}", stderr(&o));
    // Cancelled.
    let list = ok(&s.admin, &["remote", "myserver", "invite", "list"]);
    let number = list.split(':').next().unwrap().trim().to_string();
    assert!(list.contains("photos rw, by granted, until"), "{list}");
    ok(
        &s.admin,
        &["remote", "myserver", "invite", "cancel", &number],
    );
    // The failure before waits a second before the next try counts.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let o = s.pair(&second, "second", &open, &["mybox"]);
    assert!(stderr(&o).contains(REFUSED), "cancelled: {}", stderr(&o));
    assert!(s.server_config().clients.get("second").is_none());
}

#[test]
fn a_taken_name_gets_a_number_and_a_known_key_keeps_its_name() {
    let s = setup();
    let other = iroh::SecretKey::from_bytes(&[9; 32]).public().to_string();
    ok(&s.server, &["client", "add", "laptop", &other]);
    let laptop = s.device("laptop");
    let o = s.pair(&laptop, "laptop", &s.invite(&["photos=ro"]), &["mybox"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("knows this machine as laptop-2"),
        "{}",
        stderr(&o)
    );
    // The admin's own key pairs once more: it stays `granted`, keeps its
    // admin right, and gets the grant.
    let o = s.pair(
        &s.admin,
        "whatever",
        &s.invite(&["music=ro"]),
        &["myserver"],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("knows this machine as granted"),
        "{}",
        stderr(&o)
    );
    let config = s.server_config();
    assert!(config.clients.get("whatever").is_none());
    assert!(config.clients.get("granted").unwrap().admin.is_some());
}

#[test]
fn a_name_saved_for_another_server_is_refused_before_the_code_is_used() {
    let s = setup();
    let code = s.invite(&["photos=rw"]);
    let laptop = s.device("laptop");
    let other = iroh::SecretKey::from_bytes(&[8; 32]).public().to_string();
    ok(&laptop, &["server", "add", "mybox", &other]);
    let o = s.pair(&laptop, "laptop", &code, &["mybox"]);
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("saved already, with another id"),
        "{}",
        stderr(&o)
    );
    // The invite is still open.
    assert!(ok(&s.admin, &["remote", "myserver", "invite", "list"]).starts_with("1:"));
}

#[test]
fn invites_need_admin_rw_and_existing_exports() {
    let s = setup();
    let o = irsync(
        &s.admin,
        &["remote", "myserver", "invite", "add", "nope=rw"],
    );
    assert!(!o.status.success());
    assert!(stderr(&o).contains("no export \"nope\""), "{}", stderr(&o));
    let o = irsync(
        &s.admin,
        &["remote", "myserver", "invite", "add", "photos=admin"],
    );
    assert!(!o.status.success());
    ok(&s.server, &["client", "set", "granted", "admin=ro"]);
    let o = irsync(
        &s.admin,
        &["remote", "myserver", "invite", "add", "photos=rw"],
    );
    assert!(!o.status.success(), "an ro admin made an invite");
    // An ro admin may still list them.
    ok(&s.admin, &["remote", "myserver", "invite", "list"]);
}

#[test]
fn pair_with_a_code_needs_a_client_key() {
    let s = setup();
    let code = s.invite(&["photos=rw"]);
    let bare = s.dir.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    let o = s.pair(&bare, "bare", &code, &[]);
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("irsync setup --client=yes"),
        "{}",
        stderr(&o)
    );
    let o = s.pair(&bare, "bare", "irsync-12345", &[]);
    assert!(stderr(&o).contains("copy it again"), "{}", stderr(&o));
}
