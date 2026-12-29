//! `irsync remote SERVER COMMAND` against a running daemon, with the real
//! binaries on both sides.

mod common;

use std::path::{Path, PathBuf};

use common::irsync_bin_env;
use common::{irsync_bin as irsync, spawn_daemon_binary_env, BinaryDaemon};
use irsync_daemon::authz::Access;
use irsync_proto::capture::v1::{record::Msg, stream_event, Direction, Record, Side};
use irsync_proto::v1::{admin_reply, admin_request, hello};
use prost::Message as _;

fn stderr(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn stdout(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn ok(home: &Path, args: &[&str]) -> String {
    let o = irsync(home, args);
    assert!(o.status.success(), "{args:?}: {}", stderr(&o));
    stdout(&o)
}

struct Setup {
    daemon: BinaryDaemon,
    server: PathBuf,
    client: PathBuf,
    client_id: String,
    /// Last, so it is dropped last: Windows keeps what is still open.
    _dir: tempfile::TempDir,
}

/// A running daemon, and a client that has saved it as `myserver`. The
/// client holds `admin` as `admin` says.
fn setup(admin: Option<Access>) -> Setup {
    setup_env(admin, &[])
}

/// [`setup`], the daemon started with the environment `env`.
fn setup_env(admin: Option<Access>, env: &[(&str, &str)]) -> Setup {
    setup_in(tempfile::tempdir().unwrap(), admin, env)
}

/// [`setup_env`] in `dir`: the server's home is `dir/server/home`.
fn setup_in(dir: tempfile::TempDir, admin: Option<Access>, env: &[(&str, &str)]) -> Setup {
    let server = dir.path().join("server/home");
    let client = dir.path().join("client/home");
    std::fs::create_dir_all(server.join("Photos")).unwrap();
    std::fs::create_dir_all(&client).unwrap();
    let daemon = spawn_daemon_binary_env(&server, env);
    common::bin::add_client_key(&client);
    let client_id = ok(&client, &["id", "show"])
        .lines()
        .last()
        .unwrap()
        .to_string();
    ok(
        &client,
        &[
            "server",
            "add",
            "myserver",
            &daemon.id.to_string(),
            "--address",
            &format!("127.0.0.1:{}", daemon.listen.port()),
        ],
    );
    // The server's own command line writes the file, as its owner would.
    ok(&server, &["client", "add", "granted", &client_id]);
    match admin {
        Some(a) => ok(
            &server,
            &["client", "set", "granted", &format!("admin={}", a.as_str())],
        ),
        // Known to the server, with a right that is not admin.
        None => ok(&server, &["client", "set", "granted", "all_paths=rw"]),
    };
    Setup {
        _dir: dir,
        daemon,
        server,
        client,
        client_id,
    }
}

#[test]
fn remote_export_add_then_list() {
    let s = setup(Some(Access::ReadWrite));
    let o = irsync(
        &s.client,
        &["remote", "myserver", "export", "add", "photos:~/Photos"],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stderr(&o).contains("added export photos"), "{}", stderr(&o));
    let remote = ok(&s.client, &["remote", "myserver", "export", "list"]);
    let local = ok(&s.server, &["export", "list"]);
    assert!(remote.contains("photos: "), "{remote}");
    assert_eq!(remote, local);
}

/// An absolute path of the server's system (`/…` on Unix, `C:\…` on
/// Windows) is sent as typed and added as the server reads it.
#[test]
fn remote_export_add_of_an_absolute_path_then_list() {
    let s = setup(Some(Access::ReadWrite));
    // Built from its components: one separator throughout on Windows too.
    let photos: PathBuf = s.server.join("Photos").components().collect();
    let target = format!("pics:{}", photos.display());
    let o = irsync(&s.client, &["remote", "myserver", "export", "add", &target]);
    assert!(o.status.success(), "{}", stderr(&o));
    let remote = ok(&s.client, &["remote", "myserver", "export", "list"]);
    let local = ok(&s.server, &["export", "list"]);
    assert_eq!(remote, local);
    assert!(
        remote.contains(&format!("pics: {}", photos.display())),
        "{remote}"
    );
}

#[test]
fn remote_grant_list_matches_local() {
    let s = setup(Some(Access::ReadWrite));
    let other = iroh::SecretKey::from_bytes(&[7; 32]).public().to_string();
    ok(
        &s.client,
        &[
            "remote",
            "myserver",
            "export",
            "add",
            "photos:~/Photos",
            "--read-only",
        ],
    );
    ok(
        &s.client,
        &["remote", "myserver", "client", "add", "bob", &other],
    );
    ok(
        &s.client,
        &[
            "remote", "myserver", "grant", "add", "photos", "bob", "--ro",
        ],
    );
    let remote = ok(&s.client, &["remote", "myserver", "grant", "list"]);
    assert!(remote.contains("bob"), "{remote}");
    assert_eq!(remote, ok(&s.server, &["grant", "list"]));
    let remote = ok(&s.client, &["remote", "myserver", "grant", "list", "bob"]);
    assert_eq!(remote, ok(&s.server, &["grant", "list", "bob"]));
    assert_eq!(
        ok(&s.client, &["remote", "myserver", "client", "list"]),
        ok(&s.server, &["client", "list"])
    );
}

#[test]
fn remote_client_set_admin_on_self_is_refused() {
    let s = setup(Some(Access::ReadWrite));
    let o = irsync(
        &s.client,
        &["remote", "myserver", "client", "set", "granted", "admin=ro"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("own admin right"), "{}", stderr(&o));
    // The file is as it was.
    assert!(ok(&s.server, &["client", "list"]).contains("admin=rw"));
}

#[test]
fn remote_without_admin_is_refused() {
    let s = setup(None);
    let o = irsync(&s.client, &["remote", "myserver", "export", "list"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains(
            "irsync remote: myserver does not let this client manage it \
             (it needs admin = \"rw\" or \"ro\" in its [clients] entry)"
        ),
        "{}",
        stderr(&o)
    );
    let o = irsync(
        &s.client,
        &["remote", "myserver", "export", "remove", "photos"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("does not let this client manage it"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn read_only_admin_reads_but_does_not_change() {
    let s = setup(Some(Access::ReadOnly));
    ok(&s.client, &["remote", "myserver", "export", "list"]);
    let o = irsync(
        &s.client,
        &["remote", "myserver", "export", "add", "p:~/Photos"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("not allowed"), "{}", stderr(&o));
}

#[test]
fn an_expanded_home_path_is_refused_before_dialling() {
    let s = setup(Some(Access::ReadWrite));
    let target = format!("photos:{}/Photos", s.client.display());
    let o = irsync(&s.client, &["remote", "myserver", "export", "add", &target]);
    assert_eq!(o.status.code(), Some(1));
    let err = stderr(&o);
    assert!(err.contains("the shell expanded ~"), "{err}");
    assert!(
        err.contains("irsync remote myserver export add 'photos:~/Photos'"),
        "{err}"
    );
    // Nothing reached the server: its config has no export.
    assert_eq!(ok(&s.server, &["export", "list"]), "");
    let log = std::fs::read_to_string(&s.daemon.log).unwrap();
    assert!(!log.contains("admin"), "{log}");
}

#[test]
fn config_set_is_not_a_remote_command() {
    let s = setup(Some(Access::ReadWrite));
    let o = irsync(
        &s.client,
        &["remote", "myserver", "config", "set", "x", "y"],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(
        stderr(&o).contains("unrecognized subcommand 'set'"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn remote_config_get_show_and_the_help() {
    let s = setup(Some(Access::ReadOnly));
    let o = irsync(
        &s.client,
        &["remote", "myserver", "config", "get", "daemon.idle_timeout"],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        ok(&s.server, &["config", "get", "daemon.idle_timeout"])
    );
    // A key that is unset and has no default: no output, exit 1.
    let local = irsync(&s.server, &["config", "get", "daemon.allow_all_paths"]);
    let o = irsync(
        &s.client,
        &[
            "remote",
            "myserver",
            "config",
            "get",
            "daemon.allow_all_paths",
        ],
    );
    assert_eq!(o.status.code(), local.status.code());
    assert_eq!(stdout(&o), stdout(&local));
    assert_eq!(
        ok(&s.client, &["remote", "myserver", "config", "list"]),
        ok(&s.server, &["config", "list"])
    );
    let shown = ok(&s.client, &["remote", "myserver", "show"]);
    assert!(
        shown.contains(&format!("daemon identity: {}", s.daemon.id)),
        "{shown}"
    );
    assert!(shown.contains("granted"), "{shown}");
    let help = ok(&s.client, &["remote", "--help"]);
    for word in ["export", "grant", "client", "show", "config"] {
        assert!(help.contains(word), "{help}");
    }
    let _ = &s.client_id;
}

/// A stub daemon that speaks the protocol version before this one refuses
/// the admin Hello as an older irsync does, with a version error:
/// `irsync remote` tells the user to update the server.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_daemon_is_told_to_update() {
    use irsync_engine::net::frame::{read_msg, write_msg};
    use irsync_proto::v1::{error::Code, hello_reply, Error, Hello, HelloReply};
    use irsync_proto::PROTOCOL_VERSION;

    let stub = common::loopback_endpoint().await;
    let stub_id = stub.id().to_string();
    let port = common::addr_of(&stub).ip_addrs().next().unwrap().port();
    let serve = tokio::spawn(async move {
        let conn = stub.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = conn.accept_bi().await.unwrap();
        let hello: Hello = read_msg(&mut recv).await.unwrap().unwrap();
        let older = PROTOCOL_VERSION - 1;
        let e = Error {
            code: Code::VersionMismatch as i32,
            message: format!(
                "protocol version {} unsupported (daemon speaks {older})",
                hello.protocol_version
            ),
        };
        let refusal = HelloReply {
            reply: Some(hello_reply::Reply::Error(e)),
        };
        write_msg(&mut send, &refusal).await.unwrap();
        send.finish().unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), send.stopped()).await;
        conn.closed().await;
    });
    let dir = tempfile::tempdir().unwrap();
    let client = dir.path().join("client/home");
    std::fs::create_dir_all(&client).unwrap();
    common::bin::add_client_key(&client);
    let o = tokio::task::spawn_blocking(move || {
        ok(
            &client,
            &[
                "server",
                "add",
                "myserver",
                &stub_id,
                "--address",
                &format!("127.0.0.1:{port}"),
            ],
        );
        irsync(&client, &["remote", "myserver", "show"])
    })
    .await
    .unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("myserver runs an older irsync: update it there"),
        "{}",
        stderr(&o)
    );
    serve.abort();
}

/// Every record of a capture file.
fn read_capture(path: &Path) -> Vec<Record> {
    let file = std::fs::read(path).unwrap();
    pbcap::Reader::new(&file[..])
        .expect("a capture file")
        .map(|p| Record::decode(&p.expect("a whole block").body[..]).expect("a record"))
        .collect()
}

/// The admin messages of a capture, as (side, direction, message).
fn admin_msgs(recs: &[Record]) -> Vec<(Side, Direction, &Msg)> {
    recs.iter()
        .filter_map(|r| match r.msg.as_ref()? {
            m @ (Msg::AdminRequest(_) | Msg::AdminReply(_)) => Some((r.side(), r.direction(), m)),
            _ => None,
        })
        .collect()
}

/// The capture at `path` once it holds `n` admin messages, read again
/// until it does (for at most 10 s). The daemon writes its capture out
/// after every batch of records, so what a stopped daemon handled is there
/// even when it was killed (Windows), not asked to stop (Unix).
fn capture_with_admin_msgs(path: &Path, n: usize) -> Vec<Record> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let whole = std::fs::read(path).ok().and_then(|file| {
            pbcap::Reader::new(&file[..])
                .ok()?
                .map(|p| Record::decode(&p.ok()?.body[..]).ok())
                .collect::<Option<Vec<Record>>>()
        });
        match whole {
            Some(recs) if admin_msgs(&recs).len() >= n => return recs,
            _ if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            _ => return read_capture(path),
        }
    }
}

#[test]
fn admin_traffic_is_captured_on_both_sides() {
    let dir = tempfile::tempdir().unwrap();
    let dcap = dir.path().join("daemon.pcapng");
    let (c1, c2) = (dir.path().join("c1.pcapng"), dir.path().join("c2.pcapng"));
    let s = setup_env(
        Some(Access::ReadWrite),
        &[("IRSYNC_CAPTURE", dcap.to_str().unwrap())],
    );
    // One change with its commit, then one read: two client processes.
    for (cap, args) in [
        (
            &c1,
            vec!["remote", "myserver", "export", "add", "photos:~/Photos"],
        ),
        (&c2, vec!["remote", "myserver", "export", "list"]),
    ] {
        let o = irsync_bin_env(&s.client, None, &[("IRSYNC_CAPTURE", cap)], &args);
        assert!(o.status.success(), "{args:?}: {}", stderr(&o));
    }
    s.daemon.stop();

    let change = read_capture(&c1);
    let read = read_capture(&c2);
    let daemon = capture_with_admin_msgs(&dcap, 5);

    let is_change = |m: &Msg| matches!(m, Msg::AdminRequest(r) if matches!(r.msg, Some(admin_request::Msg::Change(_))));
    let is_commit = |m: &Msg| matches!(m, Msg::AdminRequest(r) if matches!(r.msg, Some(admin_request::Msg::Commit(_))));
    let is_read = |m: &Msg| matches!(m, Msg::AdminRequest(r) if matches!(r.msg, Some(admin_request::Msg::Read(_))));
    let is_ack = |m: &Msg| matches!(m, Msg::AdminReply(r) if matches!(r.msg, Some(admin_reply::Msg::Ack(_))));
    let is_view = |m: &Msg| matches!(m, Msg::AdminReply(r) if matches!(r.msg, Some(admin_reply::Msg::View(_))));
    fn shape(recs: &[Record], me: Side, mine: Direction, theirs: Direction) -> Vec<&Msg> {
        // The client sends requests and receives replies; the daemon the reverse.
        let (req, rep) = if me == Side::Client {
            (mine, theirs)
        } else {
            (theirs, mine)
        };
        let msgs = admin_msgs(recs);
        assert!(msgs.iter().all(|(side, _, _)| *side == me), "{msgs:?}");
        for (_, dir, m) in &msgs {
            let want = if matches!(m, Msg::AdminRequest(_)) {
                req
            } else {
                rep
            };
            assert_eq!(*dir, want, "{m:?}");
        }
        msgs.into_iter().map(|(_, _, m)| m).collect()
    }

    // The client's change: Change, Commit sent; Ack received.
    let m = shape(&change, Side::Client, Direction::Sent, Direction::Received);
    assert_eq!(m.len(), 3, "{m:?}");
    assert!(is_change(m[0]) && is_commit(m[1]) && is_ack(m[2]), "{m:?}");
    // The client's read: Read sent; View received.
    let m = shape(&read, Side::Client, Direction::Sent, Direction::Received);
    assert_eq!(m.len(), 2, "{m:?}");
    assert!(is_read(m[0]) && is_view(m[1]), "{m:?}");
    // Both clients' Hello says ADMIN.
    for recs in [&change, &read] {
        assert!(recs.iter().any(|r| matches!(
            &r.msg,
            Some(Msg::Hello(h)) if matches!(h.request, Some(hello::Request::Admin(_)))
                && r.direction() == Direction::Sent
        )));
    }
    // Each client's stream ends in both directions, the server's end too:
    // the client reads to it after the last answer (#583).
    for recs in [&change, &read] {
        for dir in [Direction::Sent, Direction::Received] {
            assert!(
                recs.iter().any(|r| r.direction() == dir
                    && matches!(&r.msg, Some(Msg::StreamEvent(e))
                        if e.kind() == stream_event::Kind::Finished)),
                "no FINISHED event in direction {dir:?}"
            );
        }
    }
    // The daemon saw all five, in the other directions.
    let m = shape(&daemon, Side::Daemon, Direction::Sent, Direction::Received);
    assert_eq!(m.len(), 5, "{m:?}");
    assert!(is_change(m[0]) && is_commit(m[1]) && is_ack(m[2]), "{m:?}");
    assert!(is_read(m[3]) && is_view(m[4]), "{m:?}");
    // What the change carries is in the capture.
    assert!(change.iter().any(|r| matches!(
        &r.msg,
        Some(Msg::AdminRequest(q)) if format!("{q:?}").contains("photos:~/Photos")
    )));
}

/// The folder picker's read: the folders inside a path on the server,
/// under its home by default; `admin = "rw"` only.
#[test]
fn remote_folders_lists_the_servers_folders() {
    let s = setup(Some(Access::ReadWrite));
    std::fs::create_dir_all(s.server.join("Photos/2024")).unwrap();
    std::fs::write(s.server.join("Photos/a.jpg"), b"a").unwrap();
    let roots = ok(&s.client, &["remote", "myserver", "folders"]);
    // One root, the daemon's home: the same folder as the server's home,
    // however the system spells it.
    assert_eq!(roots.lines().count(), 1, "{roots}");
    assert_eq!(
        std::path::Path::new(roots.trim()).canonicalize().unwrap(),
        s.server.canonicalize().unwrap()
    );
    let by_root = ok(&s.client, &["remote", "myserver", "folders", roots.trim()]);
    assert!(by_root.lines().any(|l| l == "Photos"), "{by_root}");
    let top = ok(&s.client, &["remote", "myserver", "folders", "~"]);
    assert!(top.lines().any(|l| l == "Photos"), "{top}");
    // The config and the state are in the home: what holds them is not offered.
    assert!(!top.lines().any(|l| l == ".config"), "{top}");
    assert_eq!(
        ok(&s.client, &["remote", "myserver", "folders", "~/Photos"]),
        "2024\n"
    );
    let o = irsync(&s.client, &["remote", "myserver", "folders", "/"]);
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("no folder / to look into"),
        "{}",
        stderr(&o)
    );
    ok(
        &s.server,
        &["config", "set", "daemon.browse_roots", "~/Photos"],
    );
    let o = irsync(&s.client, &["remote", "myserver", "folders", "~"]);
    assert!(
        stderr(&o).contains("no folder ~ to look into"),
        "{}",
        stderr(&o)
    );
    assert_eq!(
        ok(&s.client, &["remote", "myserver", "folders", "~/Photos"]),
        "2024\n"
    );
}

/// In a container the picker starts at the folders mounted from outside,
/// leaving out irsync's own (#1199); `browse_roots` in the file still wins.
#[test]
fn remote_folders_in_a_container_start_at_its_mounts() {
    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("server/home");
    let photos = server.join("data/photos");
    std::fs::create_dir_all(photos.join("2024")).unwrap();
    std::fs::create_dir_all(server.join("data/scratch")).unwrap();
    let config = server.join(".config");
    let mounts = std::env::join_paths([&photos, &config]).unwrap();
    let mounts = mounts.to_str().unwrap();
    let s = setup_in(
        dir,
        Some(Access::ReadWrite),
        &[("IRSYNC_CONTAINER", "1"), ("IRSYNC_TEST_MOUNTS", mounts)],
    );
    // One root: the photos; the config folder is irsync's own.
    let roots = ok(&s.client, &["remote", "myserver", "folders"]);
    assert_eq!(
        roots.lines().map(PathBuf::from).collect::<Vec<_>>(),
        [photos.canonicalize().unwrap()],
        "{roots}"
    );
    assert_eq!(
        ok(&s.client, &["remote", "myserver", "folders", roots.trim()]),
        "2024\n"
    );
    // The home is no root here.
    let o = irsync(&s.client, &["remote", "myserver", "folders", "~"]);
    assert!(
        stderr(&o).contains("no folder ~ to look into"),
        "{}",
        stderr(&o)
    );
    // Named in the file, the roots are the file's; a folder there that is
    // not on a mount is not offered.
    ok(
        &s.server,
        &["config", "set", "daemon.browse_roots", "~/data"],
    );
    assert_eq!(
        ok(&s.client, &["remote", "myserver", "folders", "~/data"]),
        "photos\n"
    );
}

#[test]
fn read_only_admin_cannot_list_folders() {
    let s = setup(Some(Access::ReadOnly));
    let o = irsync(&s.client, &["remote", "myserver", "folders", "~"]);
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("not allowed") || stderr(&o).contains("does not let"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn remote_export_set_and_rename() {
    let s = setup(Some(Access::ReadWrite));
    ok(
        &s.client,
        &["remote", "myserver", "export", "add", "photos:~/Photos"],
    );
    let o = irsync(
        &s.client,
        &[
            "remote",
            "myserver",
            "export",
            "set",
            "photos",
            "read_only=true",
        ],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("photos: read_only=true index_at_start=false fsync=false"),
        "{}",
        stderr(&o)
    );
    let o = irsync(
        &s.client,
        &[
            "remote", "myserver", "export", "rename", "photos", "pictures",
        ],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("renamed export photos to pictures"),
        "{}",
        stderr(&o)
    );
    let local = ok(&s.server, &["export", "list"]);
    assert!(local.contains("pictures: "), "{local}");
    assert!(local.contains("read_only"), "{local}");
    assert!(!local.contains("photos: "), "{local}");
}

/// `n` small files in the server's `~/Photos`, exported as `photos`.
fn photos(s: &Setup, n: usize) {
    for i in 0..n {
        std::fs::write(s.server.join(format!("Photos/{i}.jpg")), format!("{i:04}")).unwrap();
    }
    ok(
        &s.client,
        &["remote", "myserver", "export", "add", "photos:~/Photos"],
    );
}

#[test]
fn remote_index_waits_and_prints_the_summary() {
    let s = setup(Some(Access::ReadWrite));
    photos(&s, 2);
    let out = ok(&s.client, &["remote", "myserver", "index", "photos"]);
    assert!(
        out.trim_end().ends_with(": 2 file(s), 2 hashed (8 bytes)"),
        "{out}"
    );
    let list = ok(&s.client, &["remote", "myserver", "index"]);
    assert!(list.starts_with("photos: "), "{list}");
    assert!(list.contains(": done, "), "{list}");
    assert!(list.contains("(by granted)"), "{list}");
    let log = std::fs::read_to_string(&s.daemon.log).unwrap();
    assert!(
        log.contains("granted started indexing export photos"),
        "{log}"
    );
}

#[cfg(unix)]
#[test]
fn remote_index_exits_23_on_a_failed_file() {
    use irsync_engine::platform::testutil::set_mode;
    if irsync_engine::platform::is_root() {
        eprintln!("skipping: running as root, mode 0o000 does not stop reads");
        return;
    }
    let s = setup(Some(Access::ReadWrite));
    photos(&s, 1);
    let locked = s.server.join("Photos/secret-name.jpg");
    std::fs::write(&locked, b"x").unwrap();
    set_mode(&locked, 0o000).unwrap();
    let o = irsync(&s.client, &["remote", "myserver", "index", "photos"]);
    set_mode(&locked, 0o600).unwrap();
    assert_eq!(o.status.code(), Some(23), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("1 file(s) could not be read; the log on myserver names them"),
        "{}",
        stderr(&o)
    );
    assert!(!stderr(&o).contains("secret-name"), "{}", stderr(&o));
    assert!(!stdout(&o).contains("secret-name"), "{}", stdout(&o));
    let log = std::fs::read_to_string(&s.daemon.log).unwrap();
    assert!(log.contains("secret-name"), "{log}");
}

/// A folder the daemon cannot read is named once, in an `irsync: ` line;
/// no log line in the log format, and no error with an empty path
/// (`irsync: : ...`) for the incomplete listing as a whole.
#[cfg(unix)]
#[test]
fn an_unreadable_source_folder_prints_only_irsync_lines() {
    use irsync_engine::platform::testutil::set_mode;
    if irsync_engine::platform::is_root() {
        eprintln!("skipping: running as root, mode 0o000 does not stop reads");
        return;
    }
    let s = setup(Some(Access::ReadWrite));
    photos(&s, 1);
    ok(&s.server, &["grant", "add", "photos", &s.client_id]);
    let locked = s.server.join("Photos/locked/foo");
    std::fs::create_dir_all(&locked).unwrap();
    set_mode(&locked, 0o000).unwrap();
    let dst = s.client.join("pulled");
    let pull = irsync(
        &s.client,
        &["-a", "myserver:photos/", dst.to_str().unwrap()],
    );
    let list = irsync(&s.client, &["-r", "myserver:photos/"]);
    set_mode(&locked, 0o755).unwrap();
    // The copy has the mode too, and with it the temporary folder could not
    // be removed.
    set_mode(&dst.join("locked/foo"), 0o755).unwrap();
    for (what, o) in [("pull", &pull), ("list", &list)] {
        let err = stderr(o);
        assert_eq!(o.status.code(), Some(23), "{what}: {err}");
        assert!(
            err.lines().all(|l| l.starts_with("irsync: ")),
            "{what}: a line not from irsync:\n{err}"
        );
        assert!(!err.contains("irsync: : "), "{what}: an empty path:\n{err}");
        assert!(
            err.contains("irsync: locked/foo: ") && err.contains("Permission denied"),
            "{what}: the folder is not named:\n{err}"
        );
    }
}

#[test]
fn remote_index_of_an_unknown_export_is_an_error() {
    let s = setup(Some(Access::ReadWrite));
    let o = irsync(&s.client, &["remote", "myserver", "index", "nope"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("no export \"nope\""), "{}", stderr(&o));
}

#[test]
fn read_only_admin_cannot_start_indexing() {
    let s = setup(Some(Access::ReadWrite));
    photos(&s, 1);
    ok(&s.server, &["client", "set", "granted", "admin=ro"]);
    let o = irsync(&s.client, &["remote", "myserver", "index", "photos"]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert_eq!(ok(&s.client, &["remote", "myserver", "index"]), "");
}

#[cfg(unix)]
#[test]
fn ctrl_c_leaves_the_run_going() {
    use irsync_engine::platform::testutil::{send_signal, Signal};
    use std::time::{Duration, Instant};
    let s = setup(Some(Access::ReadWrite));
    photos(&s, 2000);
    let child = common::irsync_command(&s.client)
        .args(["remote", "myserver", "index", "photos"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&s.daemon.log)
        .unwrap()
        .contains("started indexing export photos")
    {
        assert!(Instant::now() < deadline, "the run never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    send_signal(child.id(), Signal::Interrupt).unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(130), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("indexing goes on on myserver; see irsync remote myserver index"),
        "{}",
        stderr(&o)
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let list = ok(&s.client, &["remote", "myserver", "index"]);
        if list.contains(": done, 2000 file(s)") {
            break;
        }
        assert!(Instant::now() < deadline, "{list}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `irsync remote SERVER` with `input` piped in as its lines.
fn irsync_stdin(home: &Path, args: &[&str], input: &str) -> std::process::Output {
    use std::io::Write as _;
    use std::process::Stdio;
    let mut child = common::bin::irsync_command(home)
        .args(args)
        // An unknown host is tried as an ssh destination; never reach out.
        .env("IRSYNC_RSH", "false")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    // End of input.
    drop(stdin);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("irsync {args:?} did not finish within 30 s");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

/// [`setup`] with admin rights and the folders `A` and `B` on the server.
fn setup_prompt() -> Setup {
    let s = setup(Some(Access::ReadWrite));
    for d in ["A", "B"] {
        std::fs::create_dir_all(s.server.join(d)).unwrap();
    }
    s
}

/// The export names `irsync export list` prints on the server.
fn exports(s: &Setup) -> Vec<String> {
    ok(&s.server, &["export", "list"])
        .lines()
        .filter_map(|l| l.split(':').next())
        .map(str::to_string)
        .collect()
}

#[test]
fn the_prompt_applies_a_change_at_once() {
    let s = setup_prompt();
    let o = irsync_stdin(
        &s.client,
        &["remote", "myserver"],
        "export add photos:~/Photos\nexport list\n",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("photos: "), "{}", stdout(&o));
    assert_eq!(exports(&s), ["photos"]);
}

#[test]
fn a_group_is_one_transaction() {
    let s = setup_prompt();
    let o = irsync_stdin(
        &s.client,
        &["remote", "myserver"],
        "begin\nexport add a:~/A\nexport add b:~/B\npending\ncommit\n",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stdout(&o).contains("1  export add a:~/A\n2  export add b:~/B\n"),
        "{}",
        stdout(&o)
    );
    let err = stderr(&o);
    for line in [
        "queued (1)",
        "queued (2)",
        "added export a",
        "added export b",
    ] {
        assert!(err.contains(line), "{line:?} in {err}");
    }
    assert_eq!(exports(&s), ["a", "b"]);
}

/// A refused change stops the whole group. (A second `export add` of a
/// name updates it, so the refusal here is removing an export not there.)
#[test]
fn a_nack_applies_nothing() {
    let s = setup_prompt();
    let o = irsync_stdin(
        &s.client,
        &["remote", "myserver"],
        "begin\nexport add a:~/A\nexport remove nope\ncommit\n",
    );
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("irsync remote: change 2 (export remove nope): "),
        "{}",
        stderr(&o)
    );
    assert!(exports(&s).is_empty(), "{:?}", exports(&s));
}

#[test]
fn a_typo_in_a_script_blocks_commit() {
    let s = setup_prompt();
    let o = irsync_stdin(
        &s.client,
        &["remote", "myserver"],
        "begin\nexport add a:~/A\nexprot list\ncommit\n",
    );
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("a line in this group failed; discard it and start again"),
        "{}",
        stderr(&o)
    );
    assert!(exports(&s).is_empty(), "{:?}", exports(&s));
}

#[test]
fn input_ending_in_a_group_is_an_error() {
    let s = setup_prompt();
    let o = irsync_stdin(
        &s.client,
        &["remote", "myserver"],
        "begin\nexport add a:~/A\n",
    );
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("irsync remote: input ended with 1 change not committed"),
        "{}",
        stderr(&o)
    );
    assert!(exports(&s).is_empty(), "{:?}", exports(&s));
}

/// A stray `begin` at the end of a script fails it too.
#[test]
fn input_ending_in_an_empty_group_is_an_error() {
    let s = setup_prompt();
    let o = irsync_stdin(&s.client, &["remote", "myserver"], "begin\n");
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(
        stderr(&o).contains("irsync remote: input ended with 0 changes not committed"),
        "{}",
        stderr(&o)
    );
}

/// `remote` alone, `remote --help` and a remote noun alone print help
/// and open no prompt. The bare forms exit 2, as any bare command does.
#[test]
fn bare_remote_still_prints_help() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for (args, usage, bare) in [
        (&["remote"][..], "Usage: irsync remote", true),
        (&["remote", "--help"], "Usage: irsync remote", false),
        (
            &["remote", "myserver", "export"],
            "Usage: irsync remote <SERVER> export",
            true,
        ),
    ] {
        // Input that would change something if a prompt read it.
        let o = irsync_stdin(home, args, "export add a:~/A\n");
        let text = format!("{}{}", stdout(&o), stderr(&o));
        assert!(text.contains(usage), "{args:?}: {text}");
        assert!(!text.contains("myserver> "), "{args:?}: {text}");
        if bare {
            assert_eq!(o.status.code(), Some(2), "{args:?}: {text}");
        }
    }
}
