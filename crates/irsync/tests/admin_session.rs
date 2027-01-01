//! The daemon's admin sessions, over a real connection: a client with
//! `admin` changes or reads the server's config file.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{client_endpoint, spawn_daemon_full, within, DaemonHandle};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::Endpoint;
#[cfg(feature = "netsim")]
use irsync_client::admin::REPLY_WAIT;
use irsync_client::admin::{converse, RemoteRequest};
use irsync_daemon::authz::{FileAuthorizer, LOCK_WAIT};
use irsync_daemon::daemon::{ADMIN_MAX_CHANGES, ADMIN_MAX_PENDING, ADMIN_MAX_REQUEST};
use irsync_engine::config::paths::Paths;
use irsync_engine::net::frame::{read_msg, write_msg};
use irsync_proto::v1::{
    admin_reply, admin_request, change::Op, error::Code, hello, hello_reply, read, AdminReply,
    AdminRequest, Change, Commit, ExportAdd, ExportRemove, GrantAdd, Hello, HelloReply, IndexRun,
    IndexStarted, Nack, OpenAdmin, Read, ReadConfig, ReadIndexing, ReadView, StartIndex,
};
use irsync_proto::{ALPN, PROTOCOL_VERSION};

/// A daemon whose config is `dir/irsync.toml`, written as `config` after a
/// `state_dir` in `dir` (so a save looks for a daemon there).
async fn spawn_from_file(dir: &Path, config: &str) -> (DaemonHandle, PathBuf) {
    let path = dir.join("irsync.toml");
    let state = dir.join("state").display().to_string();
    irsync_engine::fs::private::write(&path, format!("state_dir = {state:?}\n{config}")).unwrap();
    let authz = Arc::new(FileAuthorizer::new(Paths::resolve(Some(&path))));
    let d = spawn_daemon_full(authz, tempfile::tempdir().unwrap(), Some(dir.to_path_buf())).await;
    (d, path)
}

/// The table of a client `laptop` with `id` and the lines `rights`.
fn laptop(id: iroh::EndpointId, rights: &str) -> String {
    format!("[clients.laptop]\nclient_id = \"{id}\"\n{rights}")
}

/// An admin session: the control stream of one connection.
struct Session {
    _conn: Connection,
    send: SendStream,
    recv: RecvStream,
    /// The daemon's reply to the Hello has been read.
    opened: bool,
}

impl Session {
    async fn open(d: &DaemonHandle, client: &Endpoint) -> Session {
        let conn = within(client.connect(d.addr.clone(), ALPN)).await.unwrap();
        let (mut send, recv) = within(conn.open_bi()).await.unwrap();
        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            platform: irsync_proto::v1::PlatformFamily::Unix as i32,
            request: Some(hello::Request::Admin(OpenAdmin {})),
            ..Default::default()
        };
        within(write_msg(&mut send, &hello)).await.unwrap();
        Session {
            _conn: conn,
            send,
            recv,
            opened: false,
        }
    }

    async fn send(&mut self, msg: admin_request::Msg) {
        let req = AdminRequest { msg: Some(msg) };
        within(write_msg(&mut self.send, &req)).await.unwrap();
    }

    async fn change(&mut self, op: Op) {
        self.send(admin_request::Msg::Change(Change { op: Some(op) }))
            .await;
    }

    /// The next reply; `None` when the daemon ended the stream. The first
    /// call reads the reply to the Hello before it: a refusal there comes
    /// back as a refused request.
    async fn reply(&mut self) -> Option<admin_reply::Msg> {
        if !self.opened {
            self.opened = true;
            let r: HelloReply = within(read_msg(&mut self.recv)).await.unwrap()?;
            match r.reply {
                Some(hello_reply::Reply::AdminReady(_)) => {}
                Some(hello_reply::Reply::Error(e)) => return Some(admin_reply::Msg::Refused(e)),
                other => panic!("not a reply to an admin Hello: {other:?}"),
            }
        }
        let r: Option<AdminReply> = within(read_msg(&mut self.recv)).await.unwrap();
        r.map(|r| r.msg.expect("a reply with a message"))
    }

    async fn commit(&mut self) -> admin_reply::Msg {
        self.send(admin_request::Msg::Commit(Commit {})).await;
        self.reply().await.expect("a reply to COMMIT")
    }

    async fn read_view(&mut self) -> admin_reply::Msg {
        self.send(admin_request::Msg::Read(Read {
            what: Some(read::What::View(ReadView {})),
        }))
        .await;
        self.reply().await.expect("a reply to READ")
    }

    /// The daemon ends the stream: no more replies.
    async fn assert_closed(&mut self) {
        if !self.opened {
            self.opened = true;
            let r: HelloReply = within(read_msg(&mut self.recv)).await.unwrap().unwrap();
            assert!(
                matches!(r.reply, Some(hello_reply::Reply::AdminReady(_))),
                "{r:?}"
            );
        }
        let r = within(read_msg::<AdminReply, _>(&mut self.recv)).await;
        assert!(
            matches!(r, Ok(None) | Err(_)),
            "the stream is still open: {r:?}"
        );
    }
}

fn export_add(name: &str, path: &Path) -> Op {
    Op::ExportAdd(ExportAdd {
        target: format!("{name}:{}", path.display()),
        read_only: false,
        index_at_start: false,
    })
}

fn export_remove(name: &str) -> Op {
    Op::ExportRemove(ExportRemove {
        name: name.to_string(),
    })
}

fn grant_add(export: &str, who: &str) -> Op {
    Op::GrantAdd(GrantAdd {
        export: export.to_string(),
        who: who.to_string(),
        ro: false,
    })
}

fn nack(m: admin_reply::Msg) -> Nack {
    match m {
        admin_reply::Msg::Nack(n) => n,
        other => panic!("expected a NACK, got {other:?}"),
    }
}

fn ack(m: admin_reply::Msg) -> Vec<String> {
    match m {
        admin_reply::Msg::Ack(a) => a.results,
        other => panic!("expected an ACK, got {other:?}"),
    }
}

fn assert_not_allowed(m: Option<admin_reply::Msg>) {
    match m {
        Some(admin_reply::Msg::Refused(e)) => {
            assert_eq!(e.code, Code::Unauthorized as i32, "{}", e.message);
            assert_eq!(e.message, "not allowed");
        }
        other => panic!("expected the plain refusal, got {other:?}"),
    }
}

/// A temp dir by its real path (macOS: /var is a link to /private/var),
/// with a directory `photos` in it to export.
fn temp_dir() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir(dir.join("photos")).unwrap();
    (tmp, dir)
}

async fn stop(d: DaemonHandle) {
    d.shutdown.cancel();
    let _ = within(d.task).await;
}

#[tokio::test]
async fn an_admin_adds_an_export_and_a_grant_in_one_commit() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let mut s = Session::open(&d, &client).await;
    s.change(export_add("photos", &dir.join("photos"))).await;
    s.change(grant_add("photos", "laptop")).await;
    let lines = ack(s.commit().await);
    assert_eq!(lines.len(), 2, "{lines:?}");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[exports.photos]"), "{text}");
    assert!(text.contains("rw = [\"laptop\"]"), "{text}");
    stop(d).await;
}

#[tokio::test]
async fn a_nack_leaves_the_file_unchanged() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let before = std::fs::read(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    s.change(export_add("photos", &dir.join("photos"))).await;
    s.change(export_remove("nobody")).await;
    let n = nack(s.commit().await);
    assert_eq!(n.change, 2, "{}", n.reason);
    assert!(n.reason.contains("nobody"), "{}", n.reason);
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    stop(d).await;
}

#[tokio::test]
async fn the_session_goes_on_after_ack_and_nack() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let mut s = Session::open(&d, &client).await;
    s.change(export_remove("nobody")).await;
    assert_eq!(nack(s.commit().await).change, 1);
    s.change(export_add("photos", &dir.join("photos"))).await;
    assert_eq!(ack(s.commit().await).len(), 1);
    s.change(export_remove("photos")).await;
    assert_eq!(ack(s.commit().await).len(), 1);
    s.change(export_add("photos", &dir.join("photos"))).await;
    assert_eq!(ack(s.commit().await).len(), 1);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[exports.photos]"), "{text}");
    stop(d).await;
}

#[tokio::test]
async fn closing_without_commit_changes_nothing() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let before = std::fs::read(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    s.change(export_add("photos", &dir.join("photos"))).await;
    s.send.finish().unwrap();
    s.assert_closed().await;
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    drop(s);
    stop(d).await;
}

#[tokio::test]
async fn a_client_without_admin_is_refused() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let config = format!(
        "{}\n[exports.photos]\npath = {:?}\nrw = [\"laptop\"]\n",
        laptop(client.id(), ""),
        dir.join("photos")
    );
    let (d, _path) = spawn_from_file(&dir, &config).await;
    let mut s = Session::open(&d, &client).await;
    assert_not_allowed(s.reply().await);
    s.assert_closed().await;
    drop(s);
    stop(d).await;
}

#[tokio::test]
async fn a_wrong_protocol_version_is_a_version_mismatch() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, _path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let conn = within(client.connect(d.addr.clone(), ALPN)).await.unwrap();
    let (mut send, mut recv) = within(conn.open_bi()).await.unwrap();
    let hello = Hello {
        protocol_version: PROTOCOL_VERSION - 1,
        request: Some(hello::Request::Admin(OpenAdmin {})),
        ..Default::default()
    };
    within(write_msg(&mut send, &hello)).await.unwrap();
    let r: HelloReply = within(read_msg(&mut recv)).await.unwrap().unwrap();
    let Some(hello_reply::Reply::Error(e)) = r.reply else {
        panic!("not a refusal: {r:?}");
    };
    assert_eq!(e.code, Code::VersionMismatch as i32, "{}", e.message);
    stop(d).await;
}

#[tokio::test]
async fn admin_ro_reads_but_cannot_commit() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"ro\"\n")).await;
    let before = std::fs::read(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    match s.read_view().await {
        admin_reply::Msg::View(v) => {
            assert_eq!(v.daemon_id, d.id.as_bytes().to_vec());
            assert_eq!(v.clients.len(), 1, "{v:?}");
            assert_eq!(v.clients[0].name, "laptop");
        }
        other => panic!("expected a View, got {other:?}"),
    }
    s.send(admin_request::Msg::Read(Read {
        what: Some(read::What::Config(ReadConfig {
            key: "state_dir".to_string(),
        })),
    }))
    .await;
    match s.reply().await {
        Some(admin_reply::Msg::Config(c)) => {
            assert_eq!(c.lines.len(), 1, "{c:?}");
            assert!(c.lines[0].contains("state"), "{c:?}");
        }
        other => panic!("expected config lines, got {other:?}"),
    }
    s.change(export_add("photos", &dir.join("photos"))).await;
    let n = nack(s.commit().await);
    assert_eq!((n.change, n.reason.as_str()), (0, "not allowed"));
    // A COMMIT with nothing pending checks the right too.
    let n = nack(s.commit().await);
    assert_eq!((n.change, n.reason.as_str()), (0, "not allowed"));
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    stop(d).await;
}

/// Review Focus 2: the right is checked again at commit and at each read.
#[tokio::test]
async fn losing_admin_mid_session() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let mut s = Session::open(&d, &client).await;
    assert!(matches!(s.read_view().await, admin_reply::Msg::View(_)));
    s.change(export_add("photos", &dir.join("photos"))).await;
    let text = std::fs::read_to_string(&path).unwrap();
    let without = text.replace("admin = \"rw\"\n", "");
    assert_ne!(without, text);
    irsync_engine::fs::private::write(&path, &without).unwrap();
    let n = nack(s.commit().await);
    assert_eq!(n.change, 0, "{}", n.reason);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), without);
    s.send(admin_request::Msg::Read(Read {
        what: Some(read::What::View(ReadView {})),
    }))
    .await;
    assert_not_allowed(s.reply().await);
    s.assert_closed().await;
    drop(s);
    stop(d).await;
}

/// One change too many drops the whole transaction: the changes after it
/// are discarded too, none gets a reply, and its COMMIT is the NACK. The
/// next transaction starts clean.
#[tokio::test]
async fn too_many_changes_drop_the_transaction() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let before = std::fs::read(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    for i in 0..150 {
        s.change(export_add(&format!("e{i}"), &dir.join("photos")))
            .await;
    }
    let n = nack(s.commit().await);
    assert_eq!(n.change, 0, "{}", n.reason);
    assert!(n.reason.contains("at most 100"), "{}", n.reason);
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    s.change(export_add("photos", &dir.join("photos"))).await;
    assert_eq!(ack(s.commit().await).len(), 1);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[exports.photos]"), "{text}");
    assert!(!text.contains("[exports.e1"), "{text}");
    stop(d).await;
}

/// The changes of one transaction may hold at most `ADMIN_MAX_PENDING`
/// bytes; past that it is dropped like one with too many changes.
#[tokio::test]
async fn a_transaction_too_large_is_dropped() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let before = std::fs::read(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    let long = dir.join("x".repeat(60 * 1024));
    let n = ADMIN_MAX_PENDING / (60 * 1024) + 1;
    assert!(n < ADMIN_MAX_CHANGES);
    for i in 0..n {
        s.change(export_add(&format!("e{i}"), &long)).await;
    }
    let n = nack(s.commit().await);
    assert_eq!(n.change, 0, "{}", n.reason);
    assert!(n.reason.contains("too large"), "{}", n.reason);
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    s.change(export_add("photos", &dir.join("photos"))).await;
    assert_eq!(ack(s.commit().await).len(), 1);
    stop(d).await;
}

/// A single request over `ADMIN_MAX_REQUEST` ends the session.
#[tokio::test]
async fn an_oversized_request_ends_the_session() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let before = std::fs::read(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    let long = dir.join("x".repeat(ADMIN_MAX_REQUEST));
    s.change(export_add("big", &long)).await;
    match s.reply().await {
        Some(admin_reply::Msg::Refused(e)) => {
            assert!(e.message.contains("too large"), "{}", e.message);
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    s.assert_closed().await;
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    drop(s);
    stop(d).await;
}

/// An endpoint that stands in for a daemon whose reload drops the
/// connection: at once, or with `after_request` once the client has
/// opened its stream and sent something.
async fn dropper(after_request: bool) -> (Endpoint, iroh::EndpointAddr) {
    let e = client_endpoint().await;
    let addr = iroh::EndpointAddr::from_parts(
        e.id(),
        e.bound_sockets().into_iter().map(iroh::TransportAddr::Ip),
    );
    let accepting = e.clone();
    tokio::spawn(async move {
        while let Some(inc) = accepting.accept().await {
            let Ok(conn) = inc.await else { continue };
            if after_request {
                let _ = conn.accept_bi().await;
            }
            conn.close(0u32.into(), b"reloading");
        }
    });
    (e, addr)
}

/// `req` as `irsync remote` runs it, when the first connection goes to
/// `first` and every later one to the daemon `d`; the answer and the
/// number of dials.
async fn run_after_a_drop(
    client: &Endpoint,
    first: &iroh::EndpointAddr,
    before_the_stream: bool,
    d: &DaemonHandle,
    req: RemoteRequest,
) -> (anyhow::Result<irsync_client::admin::RemoteOutcome>, usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dials = AtomicUsize::new(0);
    let dial = || async {
        if dials.fetch_add(1, Ordering::SeqCst) > 0 {
            return Ok(client.connect(d.addr.clone(), ALPN).await?);
        }
        let conn = client.connect(first.clone(), ALPN).await?;
        if before_the_stream {
            // The close is in before the stream is asked for.
            conn.closed().await;
        }
        Ok(conn)
    };
    let answer = within(irsync_client::admin::run_redialling(
        dial,
        "myserver",
        &client.id(),
        req,
    ))
    .await;
    (answer, dials.load(Ordering::SeqCst))
}

/// A connection the daemon drops, as a reload that replaces its endpoint
/// does, is dialled again only when that cannot apply a change twice
/// (#1422): when the stream never opened, whatever the request, and for a
/// read also after it was sent. A change that was sent fails instead.
#[tokio::test]
async fn a_dropped_connection_is_dialled_again_only_when_that_is_safe() {
    use irsync_client::admin::RemoteOutcome;
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let data = tempfile::tempdir().unwrap();
    let change = |name: &str| {
        RemoteRequest::Change(vec![Change {
            op: Some(export_add(name, data.path())),
        }])
    };
    let (at_once, at_once_addr) = dropper(false).await;
    let (later, later_addr) = dropper(true).await;

    // Nothing was sent: the change goes out again, and is applied once.
    let (answer, dials) = run_after_a_drop(&client, &at_once_addr, true, &d, change("one")).await;
    assert!(
        matches!(answer, Ok(RemoteOutcome::Applied(_))),
        "{:#}",
        answer.err().unwrap()
    );
    assert_eq!(dials, 2);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("[exports.one]").count(), 1, "{text}");

    // A read that was sent is asked again.
    let (answer, dials) =
        run_after_a_drop(&client, &later_addr, false, &d, RemoteRequest::View).await;
    assert!(
        matches!(answer, Ok(RemoteOutcome::View(_))),
        "{:#}",
        answer.err().unwrap()
    );
    assert_eq!(dials, 2);

    // A change that was sent may have been applied: it is not sent again.
    let (answer, dials) = run_after_a_drop(&client, &later_addr, false, &d, change("two")).await;
    let e = answer
        .err()
        .expect("a change whose answer was lost must fail");
    assert_eq!(dials, 1, "{e:#}");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("[exports.two]"), "{text}");

    at_once.close().await;
    later.close().await;
    stop(d).await;
}

/// A change over `ADMIN_MAX_REQUEST` and larger than the stream's window,
/// sent as `irsync remote` sends it, all before it reads: the client is
/// told the request is too large. The daemon stops the stream, so the
/// client's write fails at once and it reads the refusal (#299).
#[tokio::test]
async fn a_change_larger_than_the_window_is_told_too_large() {
    common::with_stream_window(16 * 1024, async {
        let (_tmp, dir) = temp_dir();
        let client = client_endpoint().await;
        let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
        let before = std::fs::read(&path).unwrap();
        let conn = within(client.connect(d.addr.clone(), ALPN)).await.unwrap();
        let long = dir.join("x".repeat(4 * ADMIN_MAX_REQUEST));
        let req = RemoteRequest::Change(vec![Change {
            op: Some(export_add("big", &long)),
        }]);
        let Err(e) = within(converse(&conn, "myserver", req)).await else {
            panic!("an oversized change was applied");
        };
        assert_eq!(e.to_string(), "request too large (at most 64 KiB)", "{e:#}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
        conn.close(0u32.into(), b"done");
        stop(d).await;
    })
    .await;
}

/// On tokio's paused clock: a server that takes the connection but reads
/// nothing, sent a request larger than the stream's window. `irsync
/// remote` gives up once `REPLY_WAIT` has passed, counted from the start,
/// instead of waiting for ever to finish sending (#299).
#[cfg(feature = "netsim")]
#[tokio::test(start_paused = true)]
async fn a_server_that_reads_nothing_times_out() {
    use irsync_engine::net::netsim::ProfileName;
    common::with_netsim(ProfileName::TestWan, 1, async {
        let (server, addr) = common::server_endpoint().await;
        let client = client_endpoint().await;
        // Takes the connection and holds it, but never the stream.
        let hold = tokio::spawn(async move {
            let conn = server.accept().await.unwrap().await.unwrap();
            conn.closed().await;
        });
        let conn = within(client.connect(addr, ALPN)).await.unwrap();
        // Over the 8 MiB the stream may carry unread.
        let long = format!("big:/{}", "x".repeat(9 * 1024 * 1024));
        let req = RemoteRequest::Change(vec![Change {
            op: Some(Op::ExportAdd(ExportAdd {
                target: long,
                read_only: false,
                index_at_start: false,
            })),
        }]);
        let start = tokio::time::Instant::now();
        let r = tokio::time::timeout(REPLY_WAIT * 3, converse(&conn, "myserver", req))
            .await
            .expect("irsync remote kept waiting on a server that reads nothing");
        let Err(e) = r else {
            panic!("a server that reads nothing answered");
        };
        assert_eq!(
            e.to_string(),
            format!(
                "myserver did not answer within {} seconds",
                REPLY_WAIT.as_secs()
            ),
            "{e:#}"
        );
        let waited = start.elapsed();
        assert!(waited >= REPLY_WAIT, "gave up after {waited:?}");
        assert!(
            waited < REPLY_WAIT + Duration::from_secs(5),
            "gave up after {waited:?}"
        );
        conn.close(0u32.into(), b"done");
        hold.abort();
    })
    .await;
}

/// Two admins commit at the same time, each its own export: both are
/// applied, the second on top of the first.
#[tokio::test]
async fn two_admins_commit_at_once() {
    let (_tmp, dir) = temp_dir();
    std::fs::create_dir(dir.join("music")).unwrap();
    let (one, two) = (client_endpoint().await, client_endpoint().await);
    let config = format!(
        "{}\n[clients.desk]\nclient_id = \"{}\"\nadmin = \"rw\"\n",
        laptop(one.id(), "admin = \"rw\"\n"),
        two.id()
    );
    let (d, path) = spawn_from_file(&dir, &config).await;
    let mut a = Session::open(&d, &one).await;
    let mut b = Session::open(&d, &two).await;
    a.change(export_add("photos", &dir.join("photos"))).await;
    b.change(export_add("music", &dir.join("music"))).await;
    let (ra, rb) = tokio::join!(a.commit(), b.commit());
    assert_eq!(ack(ra).len(), 1);
    assert_eq!(ack(rb).len(), 1);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("[exports.photos]"), "{text}");
    assert!(text.contains("[exports.music]"), "{text}");
    stop(d).await;
}

/// A client without `admin = "rw"` is told `not allowed` at once, even
/// while the config is locked: the right is checked before the lock.
#[tokio::test]
async fn a_read_only_admin_is_not_allowed_even_while_locked() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"ro\"\n")).await;
    let lock = irsync_daemon::manage::lock_config(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    s.change(export_add("photos", &dir.join("photos"))).await;
    let start = std::time::Instant::now();
    let n = nack(s.commit().await);
    assert_eq!((n.change, n.reason.as_str()), (0, "not allowed"));
    assert!(
        start.elapsed() < LOCK_WAIT,
        "answered after {:?}",
        start.elapsed()
    );
    drop(lock);
    stop(d).await;
}

#[tokio::test]
async fn a_held_lock_makes_commit_busy() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let before = std::fs::read(&path).unwrap();
    let lock = irsync_daemon::manage::lock_config(&path).unwrap();
    let mut s = Session::open(&d, &client).await;
    s.change(export_add("photos", &dir.join("photos"))).await;
    let start = std::time::Instant::now();
    let n = nack(s.commit().await);
    let waited = start.elapsed();
    assert_eq!(n.change, 0, "{}", n.reason);
    assert!(n.reason.starts_with("busy"), "{}", n.reason);
    assert!(
        waited >= LOCK_WAIT - Duration::from_millis(100),
        "answered after {waited:?}"
    );
    drop(lock);
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file changed");
    // The lock is free again: the same session commits.
    s.change(export_add("photos", &dir.join("photos"))).await;
    assert_eq!(ack(s.commit().await).len(), 1);
    stop(d).await;
}

/// On tokio's paused clock, through the in-process fault layer with a
/// clean link: the daemon ends a session idle for `ADMIN_IDLE`.
#[cfg(feature = "netsim")]
#[tokio::test(start_paused = true)]
async fn an_idle_session_is_closed() {
    use irsync_daemon::daemon::ADMIN_IDLE;
    use irsync_engine::net::netsim::ProfileName;
    common::with_netsim(ProfileName::TestWan, 1, async {
        let (_tmp, dir) = temp_dir();
        let client = client_endpoint().await;
        let (d, _path) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"ro\"\n")).await;
        let mut s = Session::open(&d, &client).await;
        assert!(matches!(s.read_view().await, admin_reply::Msg::View(_)));
        let start = tokio::time::Instant::now();
        let r = tokio::time::timeout(ADMIN_IDLE * 2, read_msg::<AdminReply, _>(&mut s.recv))
            .await
            .expect("the daemon kept an idle session open");
        assert!(matches!(r, Ok(None) | Err(_)), "{r:?}");
        let idle = start.elapsed();
        assert!(idle >= ADMIN_IDLE, "closed after {idle:?}");
        assert!(
            idle < ADMIN_IDLE + Duration::from_secs(30),
            "closed after {idle:?}"
        );
        stop(d).await;
    })
    .await;
}

impl Session {
    async fn start_index(&mut self, export: &str) -> admin_reply::Msg {
        self.send(admin_request::Msg::StartIndex(StartIndex {
            export: export.to_string(),
        }))
        .await;
        self.reply().await.expect("a reply to START_INDEX")
    }

    async fn read_indexing(&mut self) -> Vec<IndexRun> {
        self.send(admin_request::Msg::Read(Read {
            what: Some(read::What::Indexing(ReadIndexing {})),
        }))
        .await;
        match self.reply().await.expect("a reply to READ") {
            admin_reply::Msg::Indexing(i) => i.runs,
            other => panic!("expected the indexing runs, got {other:?}"),
        }
    }

    /// Polls until the run of `path` has ended; that run.
    async fn wait_indexed(&mut self, path: &Path) -> IndexRun {
        let path = path.display().to_string();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let runs = self.read_indexing().await;
            if let Some(r) = runs.iter().find(|r| r.path == path && r.ended_at > 0) {
                return r.clone();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "never indexed: {runs:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

fn started(m: admin_reply::Msg) -> IndexStarted {
    match m {
        admin_reply::Msg::IndexStarted(s) => s,
        other => panic!("expected IndexStarted, got {other:?}"),
    }
}

fn refused(m: admin_reply::Msg) -> irsync_proto::v1::Error {
    match m {
        admin_reply::Msg::Refused(e) => e,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// An export `photos` of `dir/photos`, in the config text.
fn photos_export(dir: &Path, index_at_start: bool) -> String {
    format!(
        "[exports.photos]\npath = {:?}\nindex_at_start = {index_at_start}\n",
        dir.join("photos").display().to_string()
    )
}

#[tokio::test]
async fn an_admin_starts_indexing_and_polls_it() {
    let (_tmp, dir) = temp_dir();
    std::fs::write(dir.join("photos/a.jpg"), b"aaaa").unwrap();
    std::fs::write(dir.join("photos/b.jpg"), b"bbbbbb").unwrap();
    let client = client_endpoint().await;
    let config = format!(
        "{}{}",
        photos_export(&dir, false),
        laptop(client.id(), "admin = \"rw\"\n")
    );
    let (d, _) = spawn_from_file(&dir, &config).await;
    let mut s = Session::open(&d, &client).await;
    let st = started(s.start_index("photos").await);
    assert!(!st.already_running);
    let run = st.run.unwrap();
    assert_eq!(run.started_by, "laptop");
    assert_eq!(run.export, "photos");
    assert!(!run.at_start);
    let r = s.wait_indexed(&dir.join("photos")).await;
    assert_eq!(
        (r.examined, r.hashed, r.bytes, r.failed),
        (2, 2, 10, 0),
        "{r:?}"
    );
    assert_eq!(r.error, "");
    stop(d).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_start_while_running_says_already_running() {
    let (_tmp, dir) = temp_dir();
    for i in 0..1000 {
        std::fs::write(dir.join(format!("photos/{i}.jpg")), format!("{i}")).unwrap();
    }
    let client = client_endpoint().await;
    let config = format!(
        "{}{}",
        photos_export(&dir, false),
        laptop(client.id(), "admin = \"rw\"\n")
    );
    let (d, _) = spawn_from_file(&dir, &config).await;
    let mut s = Session::open(&d, &client).await;
    let first = started(s.start_index("photos").await).run.unwrap();
    let second = started(s.start_index("photos").await);
    if second.already_running {
        assert_eq!(second.run.unwrap().run, first.run);
    } else {
        // Only when the first run had ended by then.
        let runs = s.read_indexing().await;
        assert_eq!(runs.len(), 1, "{runs:?}");
    }
    let r = s.wait_indexed(&dir.join("photos")).await;
    assert_eq!(r.examined, 1000, "{r:?}");
    assert_eq!(s.read_indexing().await.len(), 1);
    stop(d).await;
}

#[cfg(unix)]
#[tokio::test]
async fn two_exports_of_one_folder_share_one_run() {
    let (_tmp, dir) = temp_dir();
    std::fs::write(dir.join("photos/a.jpg"), b"aaaa").unwrap();
    irsync_engine::platform::symlink_path(dir.join("photos"), dir.join("link")).unwrap();
    let client = client_endpoint().await;
    let config = format!(
        "{}[exports.pics]\npath = {:?}\n{}",
        photos_export(&dir, false),
        dir.join("link").display().to_string(),
        laptop(client.id(), "admin = \"rw\"\n")
    );
    let (d, _) = spawn_from_file(&dir, &config).await;
    let mut s = Session::open(&d, &client).await;
    let first = started(s.start_index("photos").await).run.unwrap();
    let second = started(s.start_index("pics").await);
    if second.already_running {
        assert_eq!(second.run.unwrap().run, first.run);
    }
    s.wait_indexed(&dir.join(if second.already_running {
        "photos"
    } else {
        "link"
    }))
    .await;
    // One folder, one run in the list, whichever export started it.
    let runs = s.read_indexing().await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    stop(d).await;
}

#[tokio::test]
async fn a_read_only_admin_cannot_start_but_can_read() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let config = format!(
        "{}{}",
        photos_export(&dir, false),
        laptop(client.id(), "admin = \"ro\"\n")
    );
    let (d, _) = spawn_from_file(&dir, &config).await;
    let mut s = Session::open(&d, &client).await;
    let e = refused(s.start_index("photos").await);
    assert_eq!(e.code, Code::Unauthorized as i32, "{}", e.message);
    assert_eq!(e.message, "not allowed");
    assert!(s.read_indexing().await.is_empty());
    stop(d).await;
}

#[tokio::test]
async fn an_uncommitted_or_unknown_export_is_no_export() {
    let (_tmp, dir) = temp_dir();
    let client = client_endpoint().await;
    let (d, _) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let mut s = Session::open(&d, &client).await;
    let e = refused(s.start_index("nope").await);
    assert_eq!(e.code, Code::BadRequest as i32);
    assert!(e.message.contains("no export \"nope\""), "{}", e.message);
    s.change(export_add("photos", &dir.join("photos"))).await;
    let e = refused(s.start_index("photos").await);
    assert!(e.message.contains("no export \"photos\""), "{}", e.message);
    assert_eq!(ack(s.commit().await).len(), 1);
    assert!(!started(s.start_index("photos").await).already_running);
    s.wait_indexed(&dir.join("photos")).await;
    stop(d).await;
}

#[tokio::test]
async fn an_index_at_start_run_shows_in_the_status() {
    let (_tmp, dir) = temp_dir();
    std::fs::write(dir.join("photos/a.jpg"), b"aaaa").unwrap();
    let client = client_endpoint().await;
    let config = format!(
        "{}{}",
        photos_export(&dir, true),
        laptop(client.id(), "admin = \"ro\"\n")
    );
    let (d, _) = spawn_from_file(&dir, &config).await;
    let mut s = Session::open(&d, &client).await;
    let r = s.wait_indexed(&dir.join("photos")).await;
    assert!(r.at_start);
    assert_eq!(r.started_by, "");
    assert_eq!(r.hashed, 1);
    stop(d).await;
}

#[tokio::test]
async fn a_requested_run_on_a_fresh_index_at_start_export_is_the_clients() {
    let (_tmp, dir) = temp_dir();
    std::fs::write(dir.join("photos/a.jpg"), b"aaaa").unwrap();
    let client = client_endpoint().await;
    let (d, _) = spawn_from_file(&dir, &laptop(client.id(), "admin = \"rw\"\n")).await;
    let mut s = Session::open(&d, &client).await;
    s.change(Op::ExportAdd(ExportAdd {
        target: format!("photos:{}", dir.join("photos").display()),
        read_only: false,
        index_at_start: true,
    }))
    .await;
    ack(s.commit().await);
    let st = started(s.start_index("photos").await);
    assert!(!st.already_running);
    assert_eq!(st.run.unwrap().started_by, "laptop");
    let r = s.wait_indexed(&dir.join("photos")).await;
    assert_eq!(r.started_by, "laptop");
    assert_eq!(s.read_indexing().await.len(), 1);
    stop(d).await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_status_carries_no_file_paths() {
    use irsync_engine::platform::testutil::set_mode;
    use prost::Message as _;
    if irsync_engine::platform::is_root() {
        eprintln!("skipping: running as root, mode 0o000 does not stop reads");
        return;
    }
    let (_tmp, dir) = temp_dir();
    let locked = dir.join("photos/secret-name.jpg");
    std::fs::write(&locked, b"x").unwrap();
    set_mode(&locked, 0o000).unwrap();
    let client = client_endpoint().await;
    let config = format!(
        "{}{}",
        photos_export(&dir, false),
        laptop(client.id(), "admin = \"rw\"\n")
    );
    let (d, _) = spawn_from_file(&dir, &config).await;
    let mut s = Session::open(&d, &client).await;
    started(s.start_index("photos").await);
    let r = s.wait_indexed(&dir.join("photos")).await;
    set_mode(&locked, 0o600).unwrap();
    assert_eq!(r.failed, 1, "{r:?}");
    let bytes = irsync_proto::v1::Indexing {
        runs: s.read_indexing().await,
    }
    .encode_to_vec();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("secret-name"), "{text}");
    stop(d).await;
}
