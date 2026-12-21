//! `irsync remote SERVER COMMAND`: the command line of the admin service.
//!
//! Each call plans one change and a commit, or one read, from the command
//! line, asks the server ([`irsync_client::admin`]) and prints what the
//! same command prints on the server. It never sets a server up: the
//! server must be saved or named by its EndpointId, and its daemon must be
//! running.

use std::io::Write;
use std::path::Path;

use crate::cli::{
    ClientCmd, GrantCmd, RemoteCmd, RemoteConfigCmd, RemoteExportCmd, RemoteInviteCmd,
};
use anyhow::{bail, Context};
use irsync_daemon::authz::Access;
use irsync_daemon::manage::{self, ClientSpec};
use irsync_engine::config::clients::{Clients, RIGHTS};
use irsync_engine::config::exports::Exports;
use irsync_engine::config::file::Config;
use irsync_engine::config::servers::Servers;
use irsync_engine::fs::paths::escape_text;
use irsync_proto::config as pb;
use irsync_proto::v1::{
    change::Op, Change, ClientAdd, ClientRemove, ClientRename, ClientSet, CreateInvite, ExportAdd,
    ExportRemove, ExportRename, ExportSet, GrantAdd, GrantRemove, IndexRun, Invite, InviteGrant,
    View,
};

mod group;
pub(crate) mod shell;

pub use irsync_client::admin::{run_remote, RemoteOutcome, RemoteRequest};

/// The wait of `remote index NAME` was interrupted (Ctrl-C); the run goes
/// on on the server.
#[derive(Debug)]
pub struct Interrupted;

impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("interrupted")
    }
}

impl std::error::Error for Interrupted {}

/// How [`print`] shows the answer.
pub enum Shape {
    Applied,
    ExportList,
    GrantList(Option<String>),
    ClientList,
    Show,
    ConfigGet,
    ConfigList,
    Indexed,
    IndexList,
    InviteMade,
    InviteList,
    InviteCancelled,
    Folders,
}

pub struct Plan {
    pub request: RemoteRequest,
    pub shape: Shape,
}

/// The request `cmd` stands for, checked as far as the client can before it
/// dials. `server` is the name as typed, for messages. `home` is this
/// machine's home directory when a shell may have expanded `~` in the
/// arguments; `None` at the prompt, which leaves `~` alone.
pub fn plan(server: &str, cmd: &RemoteCmd, home: Option<&Path>) -> anyhow::Result<Plan> {
    let change = |op| Plan {
        request: RemoteRequest::Change(vec![Change { op: Some(op) }]),
        shape: Shape::Applied,
    };
    let view = |shape| Plan {
        request: RemoteRequest::View,
        shape,
    };
    Ok(match cmd {
        RemoteCmd::Export(e) => match e.cmd.as_ref().unwrap_or(&RemoteExportCmd::List) {
            RemoteExportCmd::Add(a) => {
                refuse_expanded_home(server, &a.target, home)?;
                change(Op::ExportAdd(ExportAdd {
                    target: a.target.clone(),
                    read_only: a.read_only,
                    index_at_start: a.index_at_start,
                }))
            }
            RemoteExportCmd::Set { name, settings } => change(Op::ExportSet(ExportSet {
                name: name.clone(),
                settings: settings.clone(),
            })),
            RemoteExportCmd::Rename { old, new } => change(Op::ExportRename(ExportRename {
                old: old.clone(),
                new: new.clone(),
            })),
            RemoteExportCmd::Remove { name } => {
                change(Op::ExportRemove(ExportRemove { name: name.clone() }))
            }
            RemoteExportCmd::List => view(Shape::ExportList),
        },
        RemoteCmd::Grant(g) => match g.cmd.as_ref().unwrap_or(&GrantCmd::List { target: None }) {
            GrantCmd::Add { export, who, ro } => change(Op::GrantAdd(GrantAdd {
                export: export.clone(),
                who: key_line_of(who).unwrap_or_else(|| who.clone()),
                ro: *ro,
            })),
            GrantCmd::Remove { export, who } => change(Op::GrantRemove(GrantRemove {
                export: export.clone(),
                who: key_line_of(who).unwrap_or_else(|| who.clone()),
            })),
            GrantCmd::List { target } => view(Shape::GrantList(target.clone())),
        },
        RemoteCmd::Client(c) => match c.cmd.as_ref().unwrap_or(&ClientCmd::List) {
            ClientCmd::Add { name, id } => change(Op::ClientAdd(ClientAdd {
                name: name.clone(),
                id: client_id_of(id)?.as_bytes().to_vec(),
            })),
            ClientCmd::Remove { name, force } => change(Op::ClientRemove(ClientRemove {
                name: name.clone(),
                force: *force,
            })),
            ClientCmd::Rename { old, new } => change(Op::ClientRename(ClientRename {
                old: old.clone(),
                new: new.clone(),
            })),
            ClientCmd::Set { name, settings } => change(Op::ClientSet(ClientSet {
                name: name.clone(),
                settings: settings.clone(),
            })),
            ClientCmd::List => view(Shape::ClientList),
        },
        RemoteCmd::Show => view(Shape::Show),
        RemoteCmd::Config(c) => match c.cmd.as_ref().unwrap_or(&RemoteConfigCmd::List) {
            RemoteConfigCmd::Get { key } => {
                if key.is_empty() {
                    bail!("config get needs a key");
                }
                Plan {
                    request: RemoteRequest::Config(key.clone()),
                    shape: Shape::ConfigGet,
                }
            }
            RemoteConfigCmd::List => Plan {
                request: RemoteRequest::Config(String::new()),
                shape: Shape::ConfigList,
            },
        },
        RemoteCmd::Folders { path } => Plan {
            request: RemoteRequest::Folders(path.clone().unwrap_or_default()),
            shape: Shape::Folders,
        },
        RemoteCmd::Invite(i) => match i.cmd.as_ref().unwrap_or(&RemoteInviteCmd::List) {
            RemoteInviteCmd::Add { grants, expires } => {
                let lifetime = irsync_engine::config::duration::parse(expires).map_err(|_| {
                    anyhow::anyhow!("--expires {expires:?}: give a time such as 30m, 2h or 1d")
                })?;
                Plan {
                    request: RemoteRequest::CreateInvite(CreateInvite {
                        grants: grants
                            .iter()
                            .map(|g| invite_grant(g))
                            .collect::<anyhow::Result<_>>()?,
                        lifetime_secs: u32::try_from(lifetime.as_secs()).unwrap_or(u32::MAX),
                    }),
                    shape: Shape::InviteMade,
                }
            }
            RemoteInviteCmd::List => Plan {
                request: RemoteRequest::Invites,
                shape: Shape::InviteList,
            },
            RemoteInviteCmd::Cancel { number } => Plan {
                request: RemoteRequest::CancelInvite(*number),
                shape: Shape::InviteCancelled,
            },
        },
        RemoteCmd::Index { export: Some(name) } => Plan {
            request: RemoteRequest::StartIndex(name.clone()),
            shape: Shape::Indexed,
        },
        RemoteCmd::Index { export: None } => Plan {
            request: RemoteRequest::Indexing,
            shape: Shape::IndexList,
        },
    })
}

/// `EXPORT=rw` or `EXPORT=ro` of `invite add`.
fn invite_grant(arg: &str) -> anyhow::Result<InviteGrant> {
    let bad = || {
        anyhow::anyhow!("{arg:?}: give an export and its access, such as photos=rw or photos=ro")
    };
    let (export, access) = arg.rsplit_once('=').ok_or_else(bad)?;
    let ro = match access {
        "rw" => false,
        "ro" => true,
        _ => return Err(bad()),
    };
    if export.is_empty() {
        return Err(bad());
    }
    Ok(InviteGrant {
        export: export.to_string(),
        ro,
    })
}

/// A Unix time as `2026-12-20T11:15:00Z`.
fn utc(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(|| secs.to_string(), |t| t.to_string())
}

/// One line of `invite list`: `3: photos rw, music ro, by laptop, until T`.
fn invite_line(i: &Invite) -> String {
    let grants: Vec<String> = i
        .grants
        .iter()
        .map(|g| format!("{} {}", g.export, if g.ro { "ro" } else { "rw" }))
        .collect();
    format!(
        "{}: {}, by {}, until {}",
        i.number,
        grants.join(", "),
        i.created_by,
        utc(i.expires_at)
    )
}

/// An `export add` path that starts with this machine's home directory is
/// the shell's doing: it expanded an unquoted `~`. The server would take it
/// as a path of its own, so it is refused before anything is dialled.
fn refuse_expanded_home(server: &str, target: &str, home: Option<&Path>) -> anyhow::Result<()> {
    let (_, raw) = manage::exports::split_target(target);
    let Some(home) = home.filter(|h| h.parent().is_some()) else {
        return Ok(());
    };
    let Ok(rest) = Path::new(raw).strip_prefix(home) else {
        return Ok(());
    };
    let tilde = if rest.as_os_str().is_empty() {
        "~".to_string()
    } else if irsync_engine::platform::Platform::CURRENT.separator() == b'/' {
        format!("~/{}", rest.display())
    } else {
        // Windows: Git Bash expands `~` too, into a path with `\`; the
        // server reads `~/` followed by `/` between names on any system.
        let names: Vec<_> = rest.iter().map(|c| c.to_string_lossy()).collect();
        format!("~/{}", names.join("/"))
    };
    let name = manage::exports::target_name(target);
    bail!(
        "{raw} looks like your own home: the shell expanded ~. Quote it: \
         irsync remote {server} export add '{name}:{tilde}'"
    )
}

/// The first line of the `.pub` file `who` names, or `who` itself when it
/// is a public key line: what the server reads as a key. `None` for a
/// client name or an EndpointId, which the server resolves itself. Only the
/// key line leaves this machine, never the file's other contents.
fn key_line_of(who: &str) -> Option<String> {
    let line = match std::fs::read_to_string(who) {
        Ok(text) => text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())?
            .to_string(),
        Err(_) => who.trim().to_string(),
    };
    ssh_key::PublicKey::from_openssh(&line).ok()?;
    Some(line)
}

/// The id of `client add NAME ID`: an EndpointId, a public key line or a
/// `.pub` file, read here.
fn client_id_of(id: &str) -> anyhow::Result<iroh::EndpointId> {
    let empty = Path::new("");
    let clients = Clients::from_message(&[], empty)?;
    let servers = Servers::from_message(&[], empty)?;
    match ClientSpec::parse(id, &clients, &servers) {
        Ok(ClientSpec::Id { id, .. }) => Ok(id),
        _ => Err(irsync_engine::identity::parse_endpoint_id(id)
            .map_or_else(anyhow::Error::from, |_| anyhow::anyhow!("not an ID"))
            .context(format!("ID {id:?}"))),
    }
}

/// A [`pb::Config`] with what `v` holds, so the printers of the local
/// commands run on it unchanged.
pub fn view_to_config(v: &View) -> pb::Config {
    let entries = |values: &[String]| {
        values
            .iter()
            .map(|value| pb::Entry {
                value: value.clone(),
                ..pb::Entry::default()
            })
            .collect()
    };
    pb::Config {
        exports: v
            .exports
            .iter()
            .map(|e| pb::Export {
                name: e.name.clone(),
                path: e.path.clone(),
                read_only: e.read_only.then_some(true),
                index_at_start: e.index_at_start.then_some(true),
                fsync: e.fsync.then_some(true),
                auto: e.is_auto.then_some(true),
                rw: entries(&e.rw),
                rw_set: !e.rw.is_empty(),
                ro: entries(&e.ro),
                ro_set: !e.ro.is_empty(),
                ..pb::Export::default()
            })
            .collect(),
        clients: v
            .clients
            .iter()
            .map(|c| {
                let mut entry = pb::ClientEntry {
                    name: c.name.clone(),
                    client_id: c.id.clone(),
                    ..pb::ClientEntry::default()
                };
                for right in RIGHTS {
                    if let Some(a) = c.rights.get(right.key()).and_then(|s| Access::parse(s)) {
                        right.set(&mut entry, Some(a));
                    }
                }
                entry
            })
            .collect(),
        ..pb::Config::default()
    }
}

/// One line of `remote index` with no name: how a run stands.
fn index_line(r: &IndexRun) -> String {
    let state = if r.ended_at == 0 {
        "running".to_string()
    } else if !r.error.is_empty() {
        format!("failed: {}", r.error)
    } else if r.incomplete {
        "incomplete".to_string()
    } else {
        "done".to_string()
    };
    let failed = if r.failed > 0 {
        format!(", {} failed", r.failed)
    } else {
        String::new()
    };
    let by = if r.at_start {
        " (index_at_start)".to_string()
    } else {
        format!(" (by {})", r.started_by)
    };
    format!(
        "{}: {}: {state}, {} file(s), {} hashed ({} bytes){failed}{by}",
        r.export, r.path, r.examined, r.hashed, r.bytes
    )
}

/// Prints the end of the run `r` on `server` as local `irsync index`
/// prints it, without the files that failed: the server's log names them.
/// The exit code: 1 when the run failed, 23 when files failed or the walk
/// was incomplete.
fn print_indexed(
    server: &str,
    r: &IndexRun,
    quiet: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> anyhow::Result<i32> {
    let path = escape_text(&r.path);
    if !r.error.is_empty() {
        writeln!(
            err,
            "irsync: indexing {path} on {server} failed: {}",
            escape_text(&r.error)
        )?;
        return Ok(1);
    }
    if !quiet {
        writeln!(
            out,
            "{path}: {} file(s), {} hashed ({} bytes)",
            r.examined, r.hashed, r.bytes
        )?;
    }
    let mut code = 0;
    if r.failed > 0 {
        writeln!(
            err,
            "irsync: {} file(s) could not be read; the log on {server} names them",
            r.failed
        )?;
        code = 23;
    }
    if r.incomplete {
        writeln!(
            err,
            "irsync: {server} could not list everything under {path}"
        )?;
        code = 23;
    }
    Ok(code)
}

/// The config the printers read from `msg`, the view of `server`
/// ([`view_to_config`]). The export paths are the server's, kept as it
/// sent them ([`Exports::as_sent`]): they are shown, never opened here.
pub fn view_config(msg: &pb::Config, server: &str) -> anyhow::Result<Config> {
    let without_exports = pb::Config {
        exports: Vec::new(),
        ..msg.clone()
    };
    let mut config = Config::from_message(&without_exports, Path::new(server))?;
    config.exports = Exports::as_sent(msg, Path::new(server))?;
    Ok(config)
}

/// Prints `outcome` the way the local command does; the exit code.
pub fn print(
    shape: &Shape,
    server: &str,
    outcome: RemoteOutcome,
    quiet: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> anyhow::Result<i32> {
    match outcome {
        // What a change did: a status line, which `-q` leaves out.
        RemoteOutcome::Applied(_) if quiet => {}
        RemoteOutcome::Applied(results) => {
            for line in results.iter().flat_map(|r| r.split('\n')) {
                writeln!(err, "{}", escape_text(line))?;
            }
        }
        RemoteOutcome::Indexed(run) => return print_indexed(server, &run, quiet, out, err),
        RemoteOutcome::IndexStarted(_) | RemoteOutcome::Indexing(_) if quiet => {}
        RemoteOutcome::IndexStarted(run) => writeln!(out, "{}", escape_text(&index_line(&run)))?,
        RemoteOutcome::Indexing(runs) => {
            for run in &runs {
                writeln!(out, "{}", escape_text(&index_line(run)))?;
            }
        }
        RemoteOutcome::InviteCreated(c) => {
            // The code is the output; the rest is for the person reading.
            println!("{}", c.code);
            if !quiet {
                if let Some(i) = &c.invite {
                    eprintln!("irsync: {}", escape_text(&invite_line(i)));
                }
                eprintln!(
                    "irsync: on the new device, run: irsync pair --code {}",
                    c.code
                );
                eprintln!("irsync: the code works once and is shown only now");
            }
        }
        RemoteOutcome::Invites(list) => {
            for i in &list {
                println!("{}", escape_text(&invite_line(i)));
            }
        }
        RemoteOutcome::Folders(f) => {
            let lines = if f.path.is_empty() {
                &f.roots
            } else {
                &f.names
            };
            for line in lines {
                println!("{}", escape_text(line));
            }
            if f.more && !quiet {
                eprintln!(
                    "irsync: {} holds more folders than these {}",
                    escape_text(&f.path),
                    f.names.len()
                );
            }
        }
        RemoteOutcome::InviteCancelled => {
            if !quiet {
                eprintln!("irsync: cancelled the invite on {server}");
            }
        }
        RemoteOutcome::Config(lines) => {
            if matches!(shape, Shape::ConfigGet) && lines.is_empty() {
                return Ok(1);
            }
            for line in lines {
                writeln!(out, "{}", escape_text(&line))?;
            }
        }
        RemoteOutcome::View(v) => {
            let msg = view_to_config(&v);
            let config =
                view_config(&msg, server).with_context(|| format!("the answer of {server}"))?;
            match shape {
                Shape::ExportList => {
                    write!(
                        out,
                        "{}",
                        manage::show::export_blocks(&config.exports, &config.clients)
                    )?;
                }
                Shape::GrantList(target) => write!(
                    out,
                    "{}",
                    super::grant_list_text(
                        &config.exports,
                        &config.clients,
                        v.allow_all_paths,
                        target.as_deref(),
                        &format!("the config of {server}"),
                    )?
                )?,
                Shape::ClientList => {
                    for line in manage::clients::client_list(&msg) {
                        writeln!(out, "{}", escape_text(&line))?;
                    }
                }
                Shape::Show => {
                    match irsync_daemon::manage::id_of(&v.daemon_id) {
                        Some(id) => writeln!(out, "daemon identity: {id}")?,
                        None => writeln!(out, "daemon identity: (unknown)")?,
                    }
                    writeln!(out, "clients:")?;
                    for line in manage::clients::client_list(&msg) {
                        writeln!(out, "{}", escape_text(&line))?;
                    }
                    writeln!(out, "exports:")?;
                    write!(
                        out,
                        "{}",
                        manage::show::export_blocks(&config.exports, &config.clients)
                    )?;
                }
                _ => bail!("{server} sent an answer that does not fit the request"),
            }
        }
    }
    Ok(0)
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
    fn an_index_line_says_how_the_run_stands() {
        let running = run("/srv/photos");
        assert_eq!(
            index_line(&running),
            "photos: /srv/photos: running, 4 file(s), 3 hashed (30 bytes) (by laptop)"
        );
        let done = IndexRun {
            ended_at: 200,
            failed: 2,
            ..run("/srv/photos")
        };
        assert_eq!(
            index_line(&done),
            "photos: /srv/photos: done, 4 file(s), 3 hashed (30 bytes), 2 failed (by laptop)"
        );
        let failed = IndexRun {
            ended_at: 200,
            error: "gone".into(),
            ..run("/srv/photos")
        };
        assert_eq!(
            index_line(&failed),
            "photos: /srv/photos: failed: gone, 4 file(s), 3 hashed (30 bytes) (by laptop)"
        );
        let at_start = IndexRun {
            ended_at: 200,
            incomplete: true,
            at_start: true,
            started_by: String::new(),
            ..run("/srv/photos")
        };
        assert_eq!(
            index_line(&at_start),
            "photos: /srv/photos: incomplete, 4 file(s), 3 hashed (30 bytes) (index_at_start)"
        );
    }

    fn printed(outcome: RemoteOutcome, quiet: bool) -> (i32, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = print(&Shape::Applied, "srv", outcome, quiet, &mut out, &mut err).unwrap();
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn print_sends_results_to_err_and_listings_to_out() {
        let applied = || RemoteOutcome::Applied(vec!["added photos".into()]);
        assert_eq!(
            printed(applied(), false),
            (0, String::new(), "added photos\n".into())
        );
        assert_eq!(printed(applied(), true), (0, String::new(), String::new()));

        let r = run("/srv/photos");
        let listing = RemoteOutcome::Indexing(vec![r.clone()]);
        assert_eq!(
            printed(listing, false),
            (0, format!("{}\n", index_line(&r)), String::new())
        );

        let failed = IndexRun {
            ended_at: 200,
            error: "gone".into(),
            ..run("/srv/photos")
        };
        let (code, out, err) = printed(RemoteOutcome::Indexed(failed), false);
        assert_eq!(code, 1);
        assert!(out.is_empty(), "{out}");
        assert!(err.contains("failed: gone"), "{err}");
    }

    #[test]
    fn a_view_becomes_a_config_the_printers_read() {
        let v = View {
            exports: vec![irsync_proto::v1::ExportView {
                name: "photos".into(),
                path: "/srv/photos".into(),
                read_only: true,
                rw: vec!["bob".into()],
                ..Default::default()
            }],
            clients: vec![irsync_proto::v1::ClientView {
                name: "bob".into(),
                id: iroh::SecretKey::from_bytes(&[3; 32])
                    .public()
                    .as_bytes()
                    .to_vec(),
                rights: [("admin".to_string(), "ro".to_string())].into(),
            }],
            ..Default::default()
        };
        let msg = view_to_config(&v);
        let config = view_config(&msg, "server").unwrap();
        let text = manage::show::export_blocks(&config.exports, &config.clients);
        assert!(text.contains("photos: /srv/photos"), "{text}");
        assert!(text.contains("read_only"), "{text}");
        assert!(manage::clients::client_list(&msg)[0].contains("admin=ro"));
    }

    #[test]
    fn a_path_under_the_local_home_is_the_shells_doing() {
        let home = Path::new("/home/me");
        let e = refuse_expanded_home("myserver", "photos:/home/me/Photos", Some(home)).unwrap_err();
        assert_eq!(
            e.to_string(),
            "/home/me/Photos looks like your own home: the shell expanded ~. Quote it: \
             irsync remote myserver export add 'photos:~/Photos'"
        );
        assert!(refuse_expanded_home("s", "photos:~/Photos", Some(home)).is_ok());
        assert!(refuse_expanded_home("s", "photos:/srv/Photos", Some(home)).is_ok());
        assert!(refuse_expanded_home("s", "photos:/home/mee/Photos", Some(home)).is_ok());
    }

    /// On Windows (Git Bash expands `~` as well) the hint puts `/` between
    /// the names below the home, as the server reads them.
    #[cfg(windows)]
    #[test]
    fn the_hint_on_windows_has_slashes() {
        let home = Path::new(r"C:\Users\me");
        let e =
            refuse_expanded_home("s", r"photos:C:\Users\me\Photos\2024", Some(home)).unwrap_err();
        assert!(
            e.to_string()
                .ends_with("irsync remote s export add 'photos:~/Photos/2024'"),
            "{e}"
        );
    }
}
