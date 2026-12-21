//! The client side of the admin service: what `irsync remote SERVER
//! COMMAND` asks a daemon, and its answer. Each call opens one control
//! stream, sends an admin Hello and then one change and a commit, or one
//! read, and reads the reply. Planning the request from the command line
//! and printing the answer stay in the binary.

use std::time::Duration;

use anyhow::{bail, Context};
use irsync_proto::v1::{
    admin_reply, admin_request, error::Code, hello, hello_reply, read, AdminReply, AdminRequest,
    CancelInvite, Change, Commit, CreateInvite, Folders, IndexRun, Invite, InviteCreated,
    OpenAdmin, Read, ReadConfig, ReadFolders, ReadIndexing, ReadInvites, ReadView, StartIndex,
    View,
};
use irsync_proto::PROTOCOL_VERSION;
use prost::Message;

use super::Connected;
use irsync_engine::net::frame::{read_body, read_msg_tapped, write_msg_tapped};
use irsync_engine::net::tap::{ConnTap, StreamKind, StreamTap};
use irsync_engine::session::engine::{read_hello_reply, SessionRefused};

/// How long [`converse`] waits for the server to take the request and
/// answer it, and `remote index NAME` for the answer to each poll.
pub const REPLY_WAIT: Duration = Duration::from_secs(60);

/// How often `remote index NAME` asks the server how its run stands.
const POLL: Duration = Duration::from_secs(1);

/// How long [`converse`] waits, after its last answer, for the server to
/// end its side of the stream. The server ends it as soon as it has the
/// client's end, one round trip, so this is enough even across an ocean.
/// Only the trace needs it: the end is recorded there (#583).
const END_WAIT: Duration = Duration::from_millis(500);

/// What one call asks the server.
pub enum RemoteRequest {
    /// Every change, in order, then one commit, on one stream.
    Change(Vec<Change>),
    /// The exports, the clients and the daemon's facts.
    View,
    /// `config get KEY`, or with an empty key `config list`.
    Config(String),
    /// Start indexing an export, then wait until the run ends.
    StartIndex(String),
    /// The indexing runs.
    Indexing,
    /// Make an invite (ADR-0059).
    CreateInvite(CreateInvite),
    /// The open invites.
    Invites,
    /// Cancel an invite by its number.
    CancelInvite(u64),
    /// The folders directly inside a path (empty: only the browse roots).
    Folders(String),
    /// Start indexing an export and answer as soon as the run has
    /// started: the daemon goes on with it after the call ends.
    BeginIndex(String),
}

/// The server refused the change numbered `change` in the request, for
/// `reason`. Shown, it is the reason alone.
#[derive(Debug)]
pub struct Nacked {
    pub change: u32,
    pub reason: String,
}

impl std::fmt::Display for Nacked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for Nacked {}

/// What the server answered.
pub enum RemoteOutcome {
    /// The change was applied: the lines the local command prints to stderr.
    Applied(Vec<String>),
    View(View),
    Config(Vec<String>),
    /// The run asked for, as it ended.
    Indexed(IndexRun),
    Indexing(Vec<IndexRun>),
    InviteCreated(InviteCreated),
    Invites(Vec<Invite>),
    InviteCancelled,
    Folders(Folders),
    /// The run [`RemoteRequest::BeginIndex`] started, or the one that was
    /// going already.
    IndexStarted(IndexRun),
}

/// Sends `req` to the server of `c` and returns its answer. A refusal, a
/// NACK or a failure is the error.
pub async fn run_remote(c: &Connected, req: RemoteRequest) -> anyhow::Result<RemoteOutcome> {
    let server = c.name.clone().unwrap_or_else(|| c.target.id.to_string());
    let client = c.endpoint.id();
    let conn = super::dial(c).await?;
    let answer = converse(&conn, &server, req).await;
    let answer = answer.map_err(|e| {
        irsync_engine::session::reconnect::explain(e, Some(&conn), &format!("{server}:"), &client)
    });
    conn.close(0u32.into(), b"done");
    answer
}

/// Asks the server on `conn` (named `server` in messages) `req` over a
/// new control stream and returns its answer. Opening the stream, sending
/// the request and reading the answer share one limit, [`REPLY_WAIT`]: a
/// server that takes the stream and then reads or answers nothing cannot
/// hang the client. A refusal, a NACK or a failure is the error.
pub async fn converse(
    conn: &iroh::endpoint::Connection,
    server: &str,
    req: RemoteRequest,
) -> anyhow::Result<RemoteOutcome> {
    let read_of = |what| admin_request::Msg::Read(Read { what: Some(what) });
    let wait = matches!(req, RemoteRequest::StartIndex(_));
    let (expect, requests) = match req {
        RemoteRequest::Change(changes) => (
            Expect::Ack,
            changes
                .into_iter()
                .map(admin_request::Msg::Change)
                .chain([admin_request::Msg::Commit(Commit {})])
                .collect(),
        ),
        RemoteRequest::View => (Expect::View, vec![read_of(read::What::View(ReadView {}))]),
        RemoteRequest::Config(key) => (
            Expect::Config,
            vec![read_of(read::What::Config(ReadConfig { key }))],
        ),
        RemoteRequest::StartIndex(export) | RemoteRequest::BeginIndex(export) => (
            Expect::IndexStarted,
            vec![admin_request::Msg::StartIndex(StartIndex { export })],
        ),
        RemoteRequest::Indexing => (
            Expect::Indexing,
            vec![read_of(read::What::Indexing(ReadIndexing {}))],
        ),
        RemoteRequest::CreateInvite(c) => (
            Expect::InviteCreated,
            vec![admin_request::Msg::CreateInvite(c)],
        ),
        RemoteRequest::Invites => (
            Expect::Invites,
            vec![read_of(read::What::Invites(ReadInvites {}))],
        ),
        RemoteRequest::Folders(path) => (
            Expect::Folders,
            vec![read_of(read::What::Folders(ReadFolders { path }))],
        ),
        RemoteRequest::CancelInvite(number) => (
            Expect::InviteCancelled,
            vec![admin_request::Msg::CancelInvite(CancelInvite { number })],
        ),
    };
    // A wait polls on the same stream: it stays open for writing.
    let keep_open = wait;
    let asked = tokio::time::timeout(REPLY_WAIT, ask(conn, server, requests, keep_open)).await;
    let Ok(asked) = asked else {
        bail!(
            "{server} did not answer within {} seconds",
            REPLY_WAIT.as_secs()
        );
    };
    let Asked {
        mut send,
        mut recv,
        tap,
        body,
    } = asked?;
    let outcome = async {
        Ok(match decode_reply(server, &body, &expect, &tap)? {
            admin_reply::Msg::Ack(ack) => RemoteOutcome::Applied(ack.results),
            admin_reply::Msg::View(v) => RemoteOutcome::View(v),
            admin_reply::Msg::Config(t) => RemoteOutcome::Config(t.lines),
            admin_reply::Msg::Indexing(i) => RemoteOutcome::Indexing(i.runs),
            admin_reply::Msg::InviteCreated(c) => RemoteOutcome::InviteCreated(c),
            admin_reply::Msg::Invites(i) => RemoteOutcome::Invites(i.invites),
            admin_reply::Msg::InviteCancelled(_) => RemoteOutcome::InviteCancelled,
            admin_reply::Msg::Folders(f) => RemoteOutcome::Folders(f),
            admin_reply::Msg::IndexStarted(s) => {
                let mine = s
                    .run
                    .with_context(|| format!("{server} did not say which run it started"))?;
                if !wait {
                    tap.finished();
                    return Ok(RemoteOutcome::IndexStarted(mine));
                }
                let done = wait_for(server, &mut send, &mut recv, &tap, mine).await;
                let _ = send.finish();
                tap.finished();
                RemoteOutcome::Indexed(done?)
            }
            _ => bail!("{server} sent an answer that does not fit the request"),
        })
    }
    .await;
    read_to_end(&mut recv, &tap).await;
    outcome
}

/// Reads the server's end of the stream, for at most [`END_WAIT`], so the
/// trace records it as a `FINISHED` event, as for a sync session's
/// control stream. Every answer is in by now: a late or missing end, or
/// anything else the server sends, changes nothing.
async fn read_to_end(recv: &mut iroh::endpoint::RecvStream, tap: &StreamTap) {
    let _ = tokio::time::timeout(END_WAIT, read_msg_tapped::<AdminReply, _>(recv, tap)).await;
}

/// The control stream of a [`converse`] and the body of the first answer
/// on it.
struct Asked {
    send: iroh::endpoint::SendStream,
    recv: iroh::endpoint::RecvStream,
    tap: StreamTap,
    body: Vec<u8>,
}

/// Opens the control stream on `conn`, sends the admin Hello and
/// `requests`, finishes the stream unless `keep_open`, and reads the
/// answer. Not bounded in time: [`converse`] bounds it.
async fn ask(
    conn: &iroh::endpoint::Connection,
    server: &str,
    requests: Vec<admin_request::Msg>,
    keep_open: bool,
) -> anyhow::Result<Asked> {
    let (mut send, mut recv) = conn.open_bi().await.context("open control stream")?;
    let tap = ConnTap::of(conn).stream(StreamKind::Control, u64::from(send.id()));
    let hello = irsync_engine::session::hello(hello::Request::Admin(OpenAdmin {}));
    // A daemon that refuses answers without waiting for the requests, and
    // may be gone, or have stopped the stream, when they are written: the
    // answer, not the write, says why.
    let sent = async {
        write_msg_tapped(&mut send, &hello, &tap).await?;
        for msg in requests {
            write_msg_tapped(&mut send, &AdminRequest { msg: Some(msg) }, &tap).await?;
        }
        if !keep_open {
            send.finish()?;
            tap.finished();
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    let body = match read_answer(&mut recv, &tap).await {
        Ok(Some(body)) => body,
        Err(e) if e.is::<SessionRefused>() => {
            return Err(refusal(server, e.downcast().expect("checked above")));
        }
        read => {
            sent.context("sending the request")?;
            match read {
                Err(e) => return Err(e).context("reading the reply"),
                _ => bail!("the server closed the stream without an answer"),
            }
        }
    };
    Ok(Asked {
        send,
        recv,
        tap,
        body,
    })
}

/// Asks every [`POLL`] how the run `mine` stands, until it has ended
/// (see [`wait_over`]); the run as it ended.
async fn wait_for(
    server: &str,
    send: &mut iroh::endpoint::SendStream,
    recv: &mut iroh::endpoint::RecvStream,
    tap: &StreamTap,
    mine: IndexRun,
) -> anyhow::Result<IndexRun> {
    if mine.ended_at > 0 {
        return Ok(mine);
    }
    loop {
        tokio::time::sleep(POLL).await;
        let ask = admin_request::Msg::Read(Read {
            what: Some(read::What::Indexing(ReadIndexing {})),
        });
        let polled = tokio::time::timeout(REPLY_WAIT, async {
            write_msg_tapped(send, &AdminRequest { msg: Some(ask) }, tap)
                .await
                .context("asking how the run stands")?;
            read_body(recv).await.context("reading the reply")
        })
        .await;
        let Ok(body) = polled else {
            bail!(
                "{server} did not answer within {} seconds",
                REPLY_WAIT.as_secs()
            );
        };
        let Some(body) = body? else {
            bail!("the server closed the stream without an answer");
        };
        let admin_reply::Msg::Indexing(i) = decode_reply(server, &body, &Expect::Indexing, tap)?
        else {
            bail!("{server} sent an answer that does not fit the request");
        };
        match wait_over(&mine, &i.runs) {
            Wait::On => {}
            Wait::Ended(done) => return Ok(done),
            Wait::Lost => bail!(
                "the run ended and another started before its end was seen, \
                 so how it ended is not known; see irsync remote {server} index"
            ),
        }
    }
}

/// How the wait for a run stands.
#[derive(Debug, PartialEq)]
enum Wait {
    /// The run goes on.
    On,
    /// The run, as it ended.
    Ended(IndexRun),
    /// The server no longer lists the run: it ended and a newer run of its
    /// folder replaced it between two polls.
    Lost,
}

/// Whether the wait for the run `mine` is over, from the runs the server
/// listed, found by its number.
fn wait_over(mine: &IndexRun, runs: &[IndexRun]) -> Wait {
    match runs.iter().find(|r| r.run == mine.run) {
        Some(r) if r.ended_at > 0 => Wait::Ended(r.clone()),
        Some(_) => Wait::On,
        None => Wait::Lost,
    }
}

/// Which reply a request wants.
enum Expect {
    Ack,
    View,
    Config,
    IndexStarted,
    Indexing,
    InviteCreated,
    Invites,
    InviteCancelled,
    Folders,
}

/// The answer to the request: the daemon's reply to Hello, which must open
/// the admin session, then the body of its first `AdminReply`; `None` when
/// the stream ends before it. A refusal of the Hello is a [`SessionRefused`].
async fn read_answer(
    recv: &mut iroh::endpoint::RecvStream,
    tap: &StreamTap,
) -> anyhow::Result<Option<Vec<u8>>> {
    match read_hello_reply(recv, tap, None).await? {
        hello_reply::Reply::AdminReady(_) => {}
        _ => bail!("the reply to Hello does not open an admin session"),
    }
    Ok(read_body(recv).await?)
}

/// The reply `body` to a request that wants `expect`. A NACK or a refusal
/// is the error. The reply is reported to `tap` as received.
fn decode_reply(
    server: &str,
    body: &[u8],
    expect: &Expect,
    tap: &StreamTap,
) -> anyhow::Result<admin_reply::Msg> {
    let msg = match AdminReply::decode(body) {
        Ok(AdminReply { msg: Some(msg) }) => {
            tap.received(
                &AdminReply {
                    msg: Some(msg.clone()),
                },
                body.len(),
            );
            msg
        }
        _ => {
            tap.reset("malformed reply");
            bail!("malformed reply from {server}")
        }
    };
    use admin_reply::Msg as M;
    match (msg, expect) {
        (M::Nack(n), Expect::Ack) => Err(Nacked {
            change: n.change,
            reason: n.reason,
        }
        .into()),
        (M::Refused(e), _) => Err(refusal(
            server,
            SessionRefused {
                code: e.code(),
                message: e.message,
            },
        )),
        (m @ M::Ack(_), Expect::Ack)
        | (m @ M::View(_), Expect::View)
        | (m @ M::Config(_), Expect::Config)
        | (m @ M::IndexStarted(_), Expect::IndexStarted)
        | (m @ M::Indexing(_), Expect::Indexing)
        | (m @ M::InviteCreated(_), Expect::InviteCreated)
        | (m @ M::Invites(_), Expect::Invites)
        | (m @ M::InviteCancelled(_), Expect::InviteCancelled)
        | (m @ M::Folders(_), Expect::Folders) => Ok(m),
        _ => bail!("{server} sent an answer that does not fit the request"),
    }
}

/// The error for a refusal: the plain words for the two the user can act on,
/// the daemon's own text otherwise.
fn refusal(server: &str, e: SessionRefused) -> anyhow::Error {
    match e.code {
        Code::Unauthorized => anyhow::anyhow!(
            "{server} does not let this client manage it \
             (it needs admin = \"rw\" or \"ro\" in its [clients] entry)"
        ),
        Code::VersionMismatch => match daemon_version(&e.message) {
            Some(n) if n < PROTOCOL_VERSION => {
                anyhow::anyhow!("{server} runs an older irsync: update it there")
            }
            _ => e.into(),
        },
        _ => anyhow::anyhow!("{}", e.message),
    }
}

/// N of "daemon speaks N" in a version refusal.
fn daemon_version(message: &str) -> Option<u32> {
    let rest = message.split("daemon speaks ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn run(path: &str) -> IndexRun {
        IndexRun {
            export: "photos".into(),
            path: path.into(),
            started_by: "laptop".into(),
            started_at: 100,
            examined: 4,
            hashed: 3,
            bytes: 30,
            ..IndexRun::default()
        }
    }
    #[test]
    fn the_wait_follows_the_run_by_its_number() {
        let mine = IndexRun {
            run: 7,
            ..run("/srv/photos")
        };
        // The same run, still going: wait on.
        assert_eq!(wait_over(&mine, &[run("/srv/a"), mine.clone()]), Wait::On);
        // The same run, ended: its last state.
        let ended = IndexRun {
            ended_at: 150,
            hashed: 4,
            ..mine.clone()
        };
        assert_eq!(
            wait_over(&mine, std::slice::from_ref(&ended)),
            Wait::Ended(ended)
        );
        // Another run of the path, started in the same second: ours ended
        // and was replaced before it was seen, so how it ended is unknown.
        let later = IndexRun {
            run: 8,
            started_by: "other".into(),
            ..run("/srv/photos")
        };
        assert_eq!(wait_over(&mine, &[later]), Wait::Lost);
        assert_eq!(wait_over(&mine, &[]), Wait::Lost);
    }

    fn version_error(n: u32) -> SessionRefused {
        SessionRefused {
            code: Code::VersionMismatch,
            message: format!("protocol version {PROTOCOL_VERSION} unsupported (daemon speaks {n})"),
        }
    }

    #[test]
    fn an_older_daemon_is_told_to_update() {
        let e = refusal("myserver", version_error(PROTOCOL_VERSION - 1));
        assert_eq!(
            e.to_string(),
            "myserver runs an older irsync: update it there"
        );
    }

    /// A refusal inside the admin session is read as one, for every request.
    #[test]
    fn a_refused_request_decodes_to_its_refusal() {
        for expect in [
            Expect::Ack,
            Expect::View,
            Expect::Config,
            Expect::IndexStarted,
            Expect::Indexing,
        ] {
            let body = AdminReply {
                msg: Some(admin_reply::Msg::Refused(irsync_proto::v1::Error {
                    code: Code::Unauthorized as i32,
                    message: "not allowed".into(),
                })),
            }
            .encode_to_vec();
            let Err(e) = decode_reply("myserver", &body, &expect, &StreamTap::off()) else {
                panic!("a refusal decoded as an answer");
            };
            assert!(
                e.to_string()
                    .starts_with("myserver does not let this client manage it"),
                "{e:#}"
            );
        }
    }

    #[test]
    fn a_nack_decodes_to_the_change_it_names() {
        let body = AdminReply {
            msg: Some(admin_reply::Msg::Nack(irsync_proto::v1::Nack {
                change: 2,
                reason: "exists".into(),
            })),
        }
        .encode_to_vec();
        let Err(e) = decode_reply("myserver", &body, &Expect::Ack, &StreamTap::off()) else {
            panic!("a nack decoded as an answer");
        };
        let n = e.downcast_ref::<Nacked>().expect("a Nacked");
        assert_eq!((n.change, n.reason.as_str()), (2, "exists"));
        assert_eq!(e.to_string(), "exists");
    }

    #[test]
    fn another_version_mismatch_keeps_the_usual_message() {
        let e = refusal("myserver", version_error(PROTOCOL_VERSION + 1));
        assert!(e.downcast_ref::<SessionRefused>().is_some(), "{e:#}");
    }

    #[test]
    fn a_plain_refusal_has_no_hint_of_the_server() {
        let e = SessionRefused {
            code: Code::Unauthorized,
            message: "not allowed".to_string(),
        };
        assert!(refusal("myserver", e)
            .to_string()
            .starts_with("myserver does not let this client manage it"));
    }
}
