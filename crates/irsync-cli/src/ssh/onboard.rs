//! The client side of `irsync pair`: set the server up over ssh, save a
//! server entry for it, and say what was done. It never asks first; it
//! acts, then reports.

use anyhow::Context;
use iroh::EndpointId;

use super::client::{client_host_name, ensure_installed, probe, run_setup, Install, Rsh};
use super::payload::Contents;
use super::setup::{Created, DaemonOutcome, Dht, GrantOutcome, Limited, SetupReport};
use crate::service::ServiceOutcome;
use irsync_daemon::manage::{self, servers::ServerFlags};
use irsync_engine::build_info::LONG_VERSION;
use irsync_engine::config::names::valid_name;
use irsync_engine::config::paths::Paths;
use irsync_proto::config as pb;

/// Why a root account is refused, on the client and by `ssh-setup` on the
/// server.
pub const ROOT_ACCOUNT: &str = "irsync does not set up a daemon as root";

/// Where the book explains running the daemon under its own account.
const RUN_THE_DAEMON_URL: &str = "https://irsync.org/book/how-to/run-the-daemon";

/// One server that onboarding wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedName {
    pub name: String,
    /// The id it pointed at before, when it changed.
    pub previous_id: Option<EndpointId>,
    /// It was saved before this run (with `previous_id` or the same id).
    pub existed: bool,
    /// The `ssh` value it had and keeps, when this run reached the host by
    /// an address: a name, or another spelling of that address. The
    /// address typed goes into `ssh_aliases`.
    pub kept_ssh: Option<String>,
}

/// What the host given to `irsync pair` is, as an ssh destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestKind {
    /// An IP address, with or without `user@`.
    Ip {
        v6: bool,
    },
    /// `user@host`, with `host` not an IP address.
    UserHost {
        host: String,
    },
    Plain,
}

pub(crate) fn dest_kind(dest: &str) -> DestKind {
    let (user, host) = match dest.rsplit_once('@') {
        Some((_, h)) => (true, h),
        None => (false, dest),
    };
    // A link-local IPv6 address may carry a zone: `fe80::1%eth0`.
    let bare = host.split_once('%').map_or(host, |(a, _)| a);
    match bare.parse::<std::net::IpAddr>() {
        Ok(ip) => DestKind::Ip { v6: ip.is_ipv6() },
        Err(_) if user => DestKind::UserHost {
            host: host.to_string(),
        },
        Err(_) => DestKind::Plain,
    }
}

/// The address in `dest`, when it is one (see [`DestKind::Ip`]).
fn ip_of(dest: &str) -> Option<std::net::IpAddr> {
    let host = dest.rsplit_once('@').map_or(dest, |(_, h)| h);
    host.split_once('%').map_or(host, |(a, _)| a).parse().ok()
}

/// Whether a first run to `dest` can go ahead, before any ssh call: ssh
/// must not take `dest` for an option, and `dest` must be an IP address
/// or a name that can be saved as a server name.
pub fn check_dest(dest: &str) -> anyhow::Result<()> {
    if dest.starts_with('-') {
        anyhow::bail!("{dest:?} is not a host name");
    }
    if !matches!(dest_kind(dest), DestKind::Ip { .. }) && !valid_name(dest) {
        return Err(manage::ManageError::BadName(dest.to_string()).into());
    }
    Ok(())
}

/// [`check_dest`], and after the probe: an IPv6 address cannot be a
/// server name, so the server must have given a host name (`server_name`) to
/// save it under. Checked before anything on the server is changed.
pub(crate) fn check_first(dest: &str, server_name: Option<&str>) -> anyhow::Result<()> {
    check_dest(dest)?;
    if dest_kind(dest) == (DestKind::Ip { v6: true }) && server_name.is_none() {
        anyhow::bail!(
            "{dest} gave no host name to save it under, and an IPv6 address \
             cannot be a server name.\n  Set a host name on that machine, or add \
             the server by hand with `irsync server add`"
        );
    }
    Ok(())
}

/// The names a first run to `dest` saves for the daemon `id`, the main
/// one first. An IP address goes under the server's host name
/// (`server_name`), with `-2`, `-3`, ... when that name belongs to another
/// daemon; without a name an IPv4 address is its own name. `user@host`
/// also gets the plain `host` when no server has that name yet (the first
/// one wins). `existing`: the id a name is saved with.
pub(crate) fn choose_names(
    dest: &str,
    server_name: Option<&str>,
    id: EndpointId,
    existing: &dyn Fn(&str) -> Option<EndpointId>,
) -> Vec<String> {
    match (dest_kind(dest), server_name) {
        (DestKind::Ip { .. }, Some(name)) => {
            let free = |a: &str| existing(a).is_none_or(|old| old == id);
            let mut candidate = name.to_string();
            let mut n = 2;
            while !free(&candidate) {
                candidate = format!("{name}-{n}");
                n += 1;
            }
            vec![candidate]
        }
        (DestKind::UserHost { host }, _) if valid_name(&host) && existing(&host).is_none() => {
            vec![dest.to_string(), host]
        }
        _ => vec![dest.to_string()],
    }
}

/// What onboarding `name` did.
#[derive(Debug, Clone)]
pub struct Onboarded {
    pub name: String,
    /// The server daemon's EndpointId, now saved under `name`.
    pub endpoint_id: EndpointId,
    /// Every name this run saved or checked, `name` first.
    pub saved: Vec<SavedName>,
    pub report: SetupReport,
    pub install: Install,
    /// The server's OS (`std::env::consts::OS` names), from the probe.
    pub os: Option<&'static str>,
    /// This client's EndpointId, the one `ssh-setup` granted.
    pub client: EndpointId,
    /// This client's host name, the name the server saved it under.
    pub client_name: String,
    /// The access asked for in place of full power, if any.
    pub limited: Option<Limited>,
}

/// What an onboarding run is asked to do beyond the defaults.
#[derive(Debug, Clone, Default)]
pub struct SetupFlags {
    /// `name` is a saved host being checked, so `ssh-setup` must not add
    /// back a removed grant.
    pub recheck: bool,
    /// Turn the daemon's DHT publishing off.
    pub no_dht: bool,
    /// Copy nothing to the server: use the irsync already there.
    pub no_install: bool,
    /// Start the daemon in the background, not as a user service.
    pub no_service: bool,
    /// Grant only this, not full power (`--export`, `--all-exports`,
    /// `--admin`).
    pub limited: Option<Limited>,
}

/// Sets up `dest` (an ssh destination) for `client`: probe, install this
/// build, run `ssh-setup`, then save the host with `ssh = dest`.
/// `name`: a saved host being checked, the only entry updated; `None` on
/// a first run, which saves what `choose_names` says. `flags` says
/// what else to do.
pub fn onboard(
    paths: &Paths,
    rsh: &Rsh,
    name: Option<&str>,
    dest: &str,
    client: EndpointId,
    flags: SetupFlags,
) -> anyhow::Result<Onboarded> {
    match name {
        Some(a) => check(a, dest)?,
        None => check_dest(dest)?,
    }
    // The server knows this client by its host name: no name, no setup.
    let client_name = client_host_name()?;
    let p = probe(rsh, dest)?;
    // Before anything is installed or changed on the server.
    if p.root {
        anyhow::bail!(
            "the ssh account on {dest} is root, and {ROOT_ACCOUNT}.\n  \
             Use another account, or set the daemon up by hand:\n  \
             {RUN_THE_DAEMON_URL}"
        );
    }
    if name.is_none() {
        check_first(dest, p.hostname.as_deref())?;
    }
    let install = ensure_installed(rsh, dest, &p, flags.no_install, flags.no_service)?;
    // The setup is run by the irsync that was just put there, so a setup
    // that fails cannot leave the server without that install: say so.
    let report = run_setup(rsh, dest, client, &client_name, &flags).map_err(|e| {
        if install == Install::Current {
            e
        } else {
            anyhow::anyhow!("{e:#}\n  irsync was installed on {dest} before this; that stays")
        }
    })?;
    let mut lock = manage::lock_config(&paths.config)?;
    let mut msg = lock.load()?;
    let id = report.endpoint_id;
    let names = match name {
        Some(a) => vec![a.to_string()],
        None => choose_names(dest, p.hostname.as_deref(), id, &|a| saved_id(&msg, a)),
    };
    let typed_ip = ip_of(dest);
    let mut saved = Vec::new();
    for name in names {
        // Saved with a daemon id before: an entry that was a client only
        // is saved as a host now.
        let before = saved_id(&msg, &name);
        let existed = before.is_some();
        // An address goes stale, a name does not: the same daemon, saved
        // with a name to reach it by, keeps that name. It also keeps
        // another spelling of this address (`u@1.2.3.4` for `1.2.3.4`).
        // Only an address that differs is replaced: the old one is stale.
        let kept_ssh = (typed_ip.is_some() && before == Some(id))
            .then(|| saved_ssh(&msg, &name))
            .flatten()
            .filter(|old| old != dest && ip_of(old).is_none_or(|ip| Some(ip) == typed_ip));
        let server_flags = ServerFlags {
            ssh: kept_ssh.is_none().then(|| dest.to_string()),
            ..ServerFlags::default()
        };
        let previous_id = manage::servers::server_add(&mut msg, &name, id, &server_flags)
            .with_context(|| format!("saving server {name}"))?;
        if kept_ssh.is_some() {
            // So that typing this address again finds the host without ssh.
            manage::servers::server_add_ssh_alias(&mut msg, &name, dest);
        }
        saved.push(SavedName {
            name,
            previous_id,
            existed,
            kept_ssh,
        });
    }
    // A check that found a new daemon (the server was rebuilt): the other
    // names saved for that daemon through this ssh destination follow.
    if let (Some(_), Some(old)) = (name, saved[0].previous_id) {
        for other in names_of(&msg, old, dest) {
            manage::servers::server_add(&mut msg, &other, id, &ServerFlags::default())
                .with_context(|| format!("saving server {other}"))?;
            saved.push(SavedName {
                name: other,
                previous_id: Some(old),
                existed: true,
                kept_ssh: None,
            });
        }
    }
    lock.save(&mut msg)?;
    Ok(Onboarded {
        name: saved[0].name.clone(),
        endpoint_id: id,
        saved,
        install,
        os: p.os,
        client,
        client_name,
        report,
        limited: flags.limited,
    })
}

/// The server `name` of `msg`.
fn saved_host<'a>(msg: &'a pb::Config, name: &str) -> Option<&'a pb::ServerEntry> {
    msg.servers.iter().find(|s| s.name == name)
}

/// The id `[servers.NAME]` holds in `msg`.
fn saved_id(msg: &pb::Config, name: &str) -> Option<EndpointId> {
    manage::id_of(&saved_host(msg, name)?.endpoint_id)
}

/// The names of the servers in `msg` saved with the daemon `id` and
/// `ssh = dest`.
fn names_of(msg: &pb::Config, id: EndpointId, dest: &str) -> Vec<String> {
    msg.servers
        .iter()
        .filter(|s| manage::id_of(&s.endpoint_id) == Some(id) && s.ssh.as_deref() == Some(dest))
        .map(|s| s.name.clone())
        .collect()
}

/// The `ssh` value `[servers.NAME]` holds in `msg`.
fn saved_ssh(msg: &pb::Config, name: &str) -> Option<String> {
    saved_host(msg, name)?.ssh.clone()
}

/// Whether `name` can be saved and `dest` is a host name ssh will not
/// take for an option. Checked before any ssh call, so the server is
/// never changed for a name that can't be saved.
pub fn check(name: &str, dest: &str) -> anyhow::Result<()> {
    if dest.starts_with('-') {
        anyhow::bail!("{dest:?} is not a host name");
    }
    if !valid_name(name) {
        return Err(manage::ManageError::BadName(name.to_string()).into());
    }
    Ok(())
}

/// The report, one line each, without the `irsync: ` prefix. The service
/// how-to is separate: see [`howto`].
pub fn summary(o: &Onboarded) -> Vec<String> {
    let dest = &o.name;
    let dir = "~/.local/bin";
    let version = &*LONG_VERSION;
    let r = &o.report;
    let mut out = vec![format!("set up {dest} over ssh:")];
    let (replaced, note, contents) = match &o.install {
        Install::Current => (None, String::new(), None),
        Install::Copied { replaced, contents } => (Some(replaced), String::new(), Some(contents)),
        Install::Downloaded {
            replaced,
            platform,
            contents,
        } => (
            Some(replaced),
            format!(" (release files for {platform})"),
            Some(contents),
        ),
    };
    if let (Some(replaced), Some(contents)) = (replaced, contents) {
        let what = contents_phrase(contents, &note);
        match replaced {
            None => out.push(format!("  installed irsync {version} in {dir}{what}")),
            Some(old) => {
                let old = old.strip_prefix("irsync ").unwrap_or(old);
                out.push(format!(
                    "  replaced irsync {old} with {version} in {dir}{what}"
                ));
            }
        }
    }
    if r.identity == Created::Generated {
        out.push("  generated the daemon identity".into());
    }
    match r.grant {
        GrantOutcome::Added => out.push(format!(
            "  granted this client ({}, {}) access to any path",
            o.client_name,
            short(&o.client)
        )),
        GrantOutcome::Already => {}
        GrantOutcome::Missing => out.push(format!(
            "  this client's ({}) all_paths on {dest} was lowered or removed; \
             it is left as it is",
            short(&o.client)
        )),
        GrantOutcome::AllPathsOff => out.push(format!(
            "  allow_all_paths is off on {dest}: only exports granted to this client are reachable"
        )),
        GrantOutcome::Limited { ref lowered } => {
            let want = o.limited.as_ref();
            out.push(format!(
                "  granted this client ({}, {}) only {}",
                o.client_name,
                short(&o.client),
                want.map(Limited::describe).unwrap_or_default()
            ));
            for (right, old) in lowered {
                let new = want
                    .and_then(|l| l.rights().into_iter().find(|(r, _)| r == right))
                    .and_then(|(_, a)| a)
                    .map_or("none", |a| a.as_str());
                out.push(format!(
                    "  lowered this client's {} on {dest} from {} to {new}",
                    right.key(),
                    old.as_str()
                ));
            }
        }
    }
    if r.dht == Dht::TurnedOff {
        out.push(format!(
            "  turned off DHT publishing on {dest} ([daemon] dht = false)"
        ));
    }
    match &r.daemon {
        DaemonOutcome::Running => {}
        DaemonOutcome::Reloaded => {
            out.push("  told the daemon to reload its settings".into());
        }
        // A service's output goes to the service manager, not to that log.
        DaemonOutcome::Started
            if matches!(r.service, ServiceOutcome::Systemd | ServiceOutcome::Launchd) =>
        {
            out.push("  started the daemon".into());
        }
        DaemonOutcome::Started => {
            out.push(format!("  started the daemon (log: {})", r.log.display()));
        }
        DaemonOutcome::Restarted { old_version } => {
            out.push(format!("  restarted the daemon (was {old_version})"));
        }
        DaemonOutcome::Foreign { exe, version } => {
            out.push(format!(
                "  another irsync daemon is running there ({}, {version}); left it alone",
                exe.display()
            ));
            out.push(format!(
                "  server {dest} is saved with the daemon identity of this config; if that \
                 daemon uses another config, syncs may fail"
            ));
        }
    }
    if let Some(line) = service_line(&r.service, &r.log) {
        out.push(line);
    }
    for a in &o.saved {
        let name = &a.name;
        match a.previous_id {
            None if a.existed => {
                // Already saved with this id (a restart): nothing to say,
                // unless the host was reached another way than it is saved.
                if let Some(ssh) = &a.kept_ssh {
                    out.push(format!("  server {name} keeps ssh = {ssh}"));
                }
            }
            None => out.push(format!(
                "  saved server {name} -> {}",
                short(&o.endpoint_id)
            )),
            Some(old) => out.push(format!(
                "  updated server {name}: {} -> {}",
                short(&old),
                short(&o.endpoint_id)
            )),
        }
    }
    out
}

/// How the daemon runs, after the daemon line; none when the service was
/// not touched. `log`: where a launchd agent's output goes.
/// Why `irsync pair` failed when its check, for `limit`, never found the
/// daemon it set up: what the daemon reported about where it can be
/// reached, and that running `pair` again checks once more.
pub fn not_found(o: &Onboarded, limit: std::time::Duration) -> String {
    let name = &o.name;
    let r = &o.report;
    let mut where_ = Vec::new();
    if let Some(relay) = &r.relay {
        where_.push(format!("home relay {relay}"));
    }
    if !r.addrs.is_empty() {
        let addrs: Vec<String> = r.addrs.iter().map(ToString::to_string).collect();
        where_.push(format!("direct addresses {}", addrs.join(", ")));
    }
    let why = if where_.is_empty() {
        format!(
            "The daemon there reported no relay and no direct address, so it may not \
             be on the network: see its log, {}.",
            home_tilde(&r.log)
        )
    } else {
        format!(
            "The daemon there is running ({}), but the lookups have not found it yet; \
             a daemon that has just started can take a minute to be found.",
            where_.join("; ")
        )
    };
    format!(
        "{name} is set up and saved, but this machine could not reach its daemon over \
         iroh within {} s. {why} Run `irsync pair {name}` again to check once more; \
         it keeps what was set up.",
        limit.as_secs()
    )
}

fn service_line(s: &ServiceOutcome, log: &std::path::Path) -> Option<String> {
    const UNTIL: &str = "the daemon runs in the background until the server reboots";
    Some(match s {
        ServiceOutcome::Systemd => "  the daemon runs as a systemd user service (irsync.service), \
                                    also after a reboot"
            .into(),
        ServiceOutcome::Launchd => format!(
            "  the daemon runs as a launchd agent (org.irsync.daemon, log: {}); after a \
             reboot it starts when you log in on the Mac",
            log.display()
        ),
        ServiceOutcome::Skipped => format!("  {UNTIL} (--no-service)"),
        ServiceOutcome::Unavailable => {
            format!("  no systemd or launchd user session there: {UNTIL}")
        }
        ServiceOutcome::Failed(e) => format!(
            "  warning: could not make the daemon a user service: {}; it runs in the \
             background until the server reboots",
            e.replace(['\r', '\n'], " ")
        ),
        ServiceOutcome::Foreign(p) => format!(
            "  {} was not written by irsync; left it alone. The daemon runs in the \
             background until the server reboots",
            home_tilde(p)
        ),
        ServiceOutcome::NotTouched => return None,
    })
}

/// What an install put beside `irsync`, as the tail of the install line:
/// `, with fileset, the manual pages and the HTML manual`, or what it
/// left out and why, then `note`.
fn contents_phrase(c: &Contents, note: &str) -> String {
    const WHY: &str = "this machine has none beside its irsync";
    let parts = [
        (c.fileset, "fileset", "no fileset"),
        (c.man, "the manual pages", "no manual pages"),
        (c.html, "the HTML manual", "no HTML manual"),
    ];
    let with: Vec<&str> = parts.iter().filter(|p| p.0).map(|p| p.1).collect();
    let without: Vec<&str> = parts.iter().filter(|p| !p.0).map(|p| p.2).collect();
    let mut s = String::new();
    if let Some((last, rest)) = with.split_last() {
        s += ", with ";
        if !rest.is_empty() {
            s += &rest.join(", ");
            s += " and ";
        }
        s += last;
    }
    if !without.is_empty() {
        s += &format!(" ({}: {WHY})", without.join(", "));
    }
    s + note
}

/// A service file's path with the home part shown as `~`. The two files
/// the setup looks at have fixed places under the home directory.
fn home_tilde(path: &std::path::Path) -> String {
    let p = path.to_string_lossy();
    for tail in [
        "/.config/systemd/user/irsync.service",
        "/Library/LaunchAgents/org.irsync.daemon.plist",
    ] {
        if p.ends_with(tail) {
            return format!("~{tail}");
        }
    }
    p.into_owned()
}

fn short(id: &EndpointId) -> String {
    id.fmt_short().to_string()
}

/// After a daemon was started or restarted in the background because
/// irsync could not make it a user service: how to do that by hand on the
/// server's OS. Printed without a prefix so it can be pasted. Empty
/// otherwise.
pub fn howto(o: &Onboarded) -> Vec<String> {
    let by_hand = matches!(
        o.report.service,
        ServiceOutcome::Unavailable | ServiceOutcome::Failed(_) | ServiceOutcome::Foreign(_)
    );
    if !by_hand
        || !matches!(
            o.report.daemon,
            DaemonOutcome::Started | DaemonOutcome::Restarted { .. }
        )
    {
        return Vec::new();
    }
    // The daemon irsync started holds this lock, in its state directory
    // (an older irsync names none: its log was there too); the service
    // can't start until that daemon is stopped.
    let lock = match &o.report.state {
        Some(s) => server_child(s, "daemon.lock"),
        None => server_sibling(&o.report.log, "daemon.lock"),
    };
    // The service starts only once the old daemon has let go of the lock.
    let stop = [
        format!("  pid=\"$(sed -n 's/^pid=//p' {})\"", shell_path(&lock)),
        "  kill \"$pid\"".to_string(),
        "  while kill -0 \"$pid\" 2>/dev/null; do sleep 0.2; done".to_string(),
    ];
    let (file, body, start): (&str, &[&str], &[&str]) = match o.os {
        Some("macos") => (
            "~/Library/LaunchAgents/org.irsync.daemon.plist (with your home directory for $HOME)",
            &[
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
                "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">",
                "<plist version=\"1.0\"><dict>",
                "  <key>Label</key><string>org.irsync.daemon</string>",
                "  <key>ProgramArguments</key><array><string>$HOME/.local/bin/irsync</string><string>daemon</string><string>-vv</string></array>",
                "  <key>RunAtLoad</key><true/>",
                "  <key>KeepAlive</key><true/>",
                "</dict></plist>",
            ],
            &["  launchctl load -w ~/Library/LaunchAgents/org.irsync.daemon.plist"],
        ),
        _ => (
            "~/.config/systemd/user/irsync.service",
            &[
                "[Unit]",
                "Description=irsync daemon",
                "[Service]",
                "ExecStart=%h/.local/bin/irsync daemon -vv",
                "Restart=on-failure",
                "[Install]",
                "WantedBy=default.target",
            ],
            &[
                "  systemctl --user enable --now irsync",
                "  loginctl enable-linger $USER",
            ],
        ),
    };
    let mut out = vec![
        "To keep the daemon running after a reboot, make it a user service.".to_string(),
        format!("Put this in {file}:"),
    ];
    out.extend(body.iter().map(|l| l.to_string()));
    out.push("Then stop the daemon irsync started and let the service take over:".into());
    out.extend(stop);
    out.extend(start.iter().map(|l| l.to_string()));
    out
}

/// The file `name` beside `path`, a path on the server: a Unix host, so
/// `/` separates its components wherever this runs. On Unix that is
/// [`Path::with_file_name`]; elsewhere the text before the last `/`, as
/// a separator of this system (`\` on Windows) is no separator there.
fn server_sibling(path: &std::path::Path, name: &str) -> String {
    if irsync_engine::platform::Platform::CURRENT == irsync_engine::platform::Platform::Unix {
        return path.with_file_name(name).to_string_lossy().into_owned();
    }
    match path.to_string_lossy().rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{name}"),
        None => name.to_string(),
    }
}

/// `name` in the server's directory `dir`, joined with `/` as the server
/// does, whatever this machine's own separator.
fn server_child(dir: &std::path::Path, name: &str) -> String {
    let dir = dir.to_string_lossy();
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// `path` for a shell command: under `~` when it is the default state dir
/// (`$HOME/.local/state/irsync`), else as is, quoted when it holds anything
/// but plain path characters.
fn shell_path(path: &str) -> String {
    const DEFAULT: &str = "/.local/state/irsync/daemon.lock";
    if path.starts_with('/') && path.ends_with(DEFAULT) {
        return format!("~{DEFAULT}");
    }
    let plain = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+,@".contains(c));
    if plain {
        path.to_string()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Neither `fileset` nor the man pages.
    const ALONE: Contents = Contents {
        fileset: false,
        man: false,
        html: false,
    };

    fn id(b: u8) -> EndpointId {
        iroh::SecretKey::from_bytes(&[b; 32]).public()
    }

    /// ssh would read `-oProxyCommand=…` as an option: such a destination
    /// is refused before any ssh call, as name or as `ssh` value.
    #[test]
    fn dash_destination_is_not_a_host_name() {
        for (name, dest) in [("-oProxyCommand=x", "-oProxyCommand=x"), ("nas", "-x")] {
            let e = check(name, dest).unwrap_err();
            assert_eq!(e.to_string(), format!("{dest:?} is not a host name"));
        }
        check("nas", "me@myserver").unwrap();
    }

    #[test]
    fn chooses_names() {
        let none = |_: &str| None;
        let pick = |dest, name, ex: &dyn Fn(&str) -> Option<EndpointId>| {
            choose_names(dest, name, id(1), ex)
        };
        assert_eq!(pick("myserver", None, &none), ["myserver"]);
        assert_eq!(
            pick("mike@myserver", Some("x"), &none),
            ["mike@myserver", "myserver"]
        );
        // First one wins: plain name taken, by anyone.
        let taken = |a: &str| (a == "myserver").then(|| id(2));
        assert_eq!(pick("bob@myserver", None, &taken), ["bob@myserver"]);
        let own = |a: &str| (a == "myserver").then(|| id(1));
        assert_eq!(pick("bob@myserver", None, &own), ["bob@myserver"]);
        // IP addresses take the server's name.
        assert_eq!(pick("192.168.1.5", Some("myserver"), &none), ["myserver"]);
        assert_eq!(
            pick("mike@192.168.1.5", Some("myserver"), &none),
            ["myserver"]
        );
        assert_eq!(pick("fe80::1", Some("myserver"), &none), ["myserver"]);
        assert_eq!(pick("fe80::1%eth0", Some("myserver"), &none), ["myserver"]);
        assert_eq!(pick("192.168.1.5", Some("myserver"), &own), ["myserver"]);
        assert_eq!(
            pick("192.168.1.5", Some("myserver"), &taken),
            ["myserver-2"]
        );
        let two = |a: &str| match a {
            "myserver" => Some(id(2)),
            "myserver-2" => Some(id(1)),
            _ => None,
        };
        assert_eq!(pick("192.168.1.5", Some("myserver"), &two), ["myserver-2"]);
        assert_eq!(pick("192.168.1.5", None, &none), ["192.168.1.5"]);
    }

    #[test]
    fn first_run_checks() {
        assert!(check_first("192.168.1.5", None).is_ok());
        assert!(check_first("fe80::1", Some("myserver")).is_ok());
        let e = check_first("mike@fe80::1", None).unwrap_err().to_string();
        assert!(e.contains("host name"), "{e}");
        assert!(check_first("-oProxyCommand=x", None).is_err());
        assert!(check_first("all", None).is_err());
    }

    /// One line for each name saved or changed; none for one that was
    /// already saved with this id.
    #[test]
    fn summary_lists_every_saved_name() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Running, Some("linux"));
        o.name = "u@myserver".into();
        o.saved = vec![
            SavedName {
                name: "u@myserver".into(),
                previous_id: None,
                existed: true,
                kept_ssh: None,
            },
            SavedName {
                name: "myserver".into(),
                previous_id: None,
                existed: false,
                kept_ssh: None,
            },
        ];
        let s = summary(&o).join("\n");
        assert!(!s.contains("server u@myserver"), "{s}");
        assert!(
            s.contains(&format!("  saved server myserver -> {}", id(2).fmt_short())),
            "{s}"
        );
    }

    fn onboarded(install: Install, daemon: DaemonOutcome, os: Option<&'static str>) -> Onboarded {
        Onboarded {
            name: "myserver".into(),
            endpoint_id: id(2),
            saved: vec![SavedName {
                name: "myserver".into(),
                previous_id: Some(id(3)),
                existed: true,
                kept_ssh: None,
            }],
            report: SetupReport {
                version: LONG_VERSION.clone(),
                endpoint_id: id(2),
                identity: Created::Existing,
                grant: GrantOutcome::Already,
                dht: Dht::On,
                daemon,
                log: PathBuf::from("/s/daemon.log"),
                state: None,
                relay: None,
                addrs: Vec::new(),
                // Says nothing, so each test adds only the lines it checks.
                service: ServiceOutcome::NotTouched,
            },
            install,
            os,
            client: id(1),
            client_name: "myclient".into(),
            limited: None,
        }
    }

    /// A limited grant says what was granted, and each right it lowered.
    #[test]
    fn limited_grant_says_what_it_granted_and_lowered() {
        use irsync_daemon::authz::Access;
        use irsync_engine::config::clients::Right;
        let mut o = onboarded(Install::Current, DaemonOutcome::Running, Some("linux"));
        o.limited = Limited::from_flags(&["photos=rw".into()], Some("ro"), None).unwrap();
        o.report.grant = GrantOutcome::Limited {
            lowered: vec![
                (Right::AllExports, Access::ReadWrite),
                (Right::AllPaths, Access::ReadWrite),
                (Right::Admin, Access::ReadWrite),
            ],
        };
        let s = summary(&o);
        let at = |want: &str| {
            s.iter()
                .position(|l| l == want)
                .unwrap_or_else(|| panic!("{want:?} not in {s:#?}"))
        };
        let granted = at(&format!(
            "  granted this client (myclient, {}) only photos=rw all_exports=ro",
            short(&o.client)
        ));
        assert_eq!(
            at("  lowered this client's all_exports on myserver from rw to ro"),
            granted + 1
        );
        assert_eq!(
            at("  lowered this client's all_paths on myserver from rw to none"),
            granted + 2
        );
        assert_eq!(
            at("  lowered this client's admin on myserver from rw to none"),
            granted + 3
        );
        assert!(!s.iter().any(|l| l.contains("any path")), "{s:#?}");
    }

    /// A check that never found the daemon says what the daemon reported,
    /// or that it reported nothing, and to pair again.
    #[test]
    fn not_found_says_where_the_daemon_is() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Started, Some("linux"));
        let limit = std::time::Duration::from_secs(30);
        let m = not_found(&o, limit);
        assert!(
            m.starts_with(
                "myserver is set up and saved, but this machine could not reach its \
                 daemon over iroh within 30 s. The daemon there reported no relay and no \
                 direct address"
            ),
            "{m}"
        );
        assert!(m.contains("/s/daemon.log"), "{m}");
        assert!(
            m.ends_with(
                "Run `irsync pair myserver` again to check once more; it keeps what was set up."
            ),
            "{m}"
        );
        o.report.relay = Some("https://relay.example./".parse().unwrap());
        o.report.addrs = vec![
            "192.0.2.1:7000".parse().unwrap(),
            "[2001:db8::1]:7000".parse().unwrap(),
        ];
        let m = not_found(&o, limit);
        assert!(
            m.contains(
                "The daemon there is running (home relay https://relay.example./; direct \
                 addresses 192.0.2.1:7000, [2001:db8::1]:7000), but the lookups have not \
                 found it yet"
            ),
            "{m}"
        );
    }

    const ALL: Contents = Contents {
        fileset: true,
        man: true,
        html: true,
    };

    #[test]
    fn downloaded_says_which_platform() {
        let o = onboarded(
            Install::Downloaded {
                replaced: None,
                platform: "linux aarch64".into(),
                contents: ALL,
            },
            DaemonOutcome::Started,
            Some("linux"),
        );
        let s = summary(&o);
        let want = format!(
            "  installed irsync {} in ~/.local/bin, with fileset, the manual pages and the HTML manual (release files for linux aarch64)",
            *LONG_VERSION
        );
        assert!(s.contains(&want), "{s:?}");
        let o = onboarded(
            Install::Downloaded {
                replaced: Some("irsync 0.0.1 (old)".into()),
                platform: "linux aarch64".into(),
                contents: ALL,
            },
            DaemonOutcome::Started,
            Some("linux"),
        );
        let s = summary(&o);
        let want = format!(
            "  replaced irsync 0.0.1 (old) with {} in ~/.local/bin, with fileset, the manual pages and the HTML manual (release files for linux aarch64)",
            *LONG_VERSION
        );
        assert!(s.contains(&want), "{s:?}");
    }

    /// A copy of this machine's files says what it left out, and why.
    #[test]
    fn copied_says_what_is_missing() {
        let why = "this machine has none beside its irsync";
        let v = &*LONG_VERSION;
        for (contents, want) in [
            (ALL, format!("  installed irsync {v} in ~/.local/bin, with fileset, the manual pages and the HTML manual")),
            (ALONE, format!("  installed irsync {v} in ~/.local/bin (no fileset, no manual pages, no HTML manual: {why})")),
            (
                Contents { fileset: true, man: false, html: false },
                format!("  installed irsync {v} in ~/.local/bin, with fileset (no manual pages, no HTML manual: {why})"),
            ),
            (
                Contents { fileset: false, man: true, html: true },
                format!("  installed irsync {v} in ~/.local/bin, with the manual pages and the HTML manual (no fileset: {why})"),
            ),
            (
                Contents { fileset: true, man: true, html: false },
                format!("  installed irsync {v} in ~/.local/bin, with fileset and the manual pages (no HTML manual: {why})"),
            ),
        ] {
            let o = onboarded(
                Install::Copied { replaced: None, contents },
                DaemonOutcome::Started,
                Some("linux"),
            );
            let s = summary(&o);
            assert!(s.contains(&want), "{want}\n{s:#?}");
        }
    }

    #[test]
    fn replaced_restarted_on_macos() {
        let mut o = onboarded(
            Install::Copied {
                replaced: Some("irsync 0.0.1 (old)".into()),
                contents: ALL,
            },
            DaemonOutcome::Restarted {
                old_version: "0.0.1 (old)".into(),
            },
            Some("macos"),
        );
        o.report.service = ServiceOutcome::Unavailable;
        let s = summary(&o).join("\n");
        assert!(s.contains(&format!(
            "  replaced irsync 0.0.1 (old) with {} in ~/.local/bin, with fileset, the manual pages and the HTML manual",
            *LONG_VERSION
        )));
        assert!(s.contains("  restarted the daemon (was 0.0.1 (old))"));
        assert!(s.contains(&format!(
            "  updated server myserver: {} -> {}",
            id(3).fmt_short(),
            id(2).fmt_short()
        )));
        assert!(!s.contains("generated the daemon identity"));
        assert!(!s.contains("granted"));
        let h = howto(&o);
        let text = h.join("\n");
        assert!(text.contains("org.irsync.daemon.plist"));
        assert!(text.contains("<key>KeepAlive</key>"));
        assert!(!text.contains("systemctl"));
        // The plist body starts at column 0 so it can be pasted as a file.
        assert!(h.iter().any(|l| l.starts_with("<?xml ")));
        at(&h, "  <key>ProgramArguments</key><array><string>$HOME/.local/bin/irsync</string><string>daemon</string><string>-vv</string></array>");
        let pid = at(&h, "  pid=\"$(sed -n 's/^pid=//p' /s/daemon.lock)\"");
        let wait = at(
            &h,
            "  while kill -0 \"$pid\" 2>/dev/null; do sleep 0.2; done",
        );
        assert!(at(&h, "  kill \"$pid\"") < wait);
        assert!(pid < wait);
        assert!(
            wait < at(
                &h,
                "  launchctl load -w ~/Library/LaunchAgents/org.irsync.daemon.plist"
            )
        );
    }

    /// The index of the line equal to `want`.
    fn at(lines: &[String], want: &str) -> usize {
        lines
            .iter()
            .position(|l| l == want)
            .unwrap_or_else(|| panic!("no line {want:?} in {lines:#?}"))
    }

    #[test]
    fn started_on_linux_stops_then_hands_over() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Started, Some("linux"));
        o.report.service = ServiceOutcome::Unavailable;
        o.report.log = PathBuf::from("/home/u/.local/state/irsync/daemon.log");
        let h = howto(&o);
        assert_eq!(
            h[0],
            "To keep the daemon running after a reboot, make it a user service."
        );
        assert_eq!(h[1], "Put this in ~/.config/systemd/user/irsync.service:");
        at(&h, "ExecStart=%h/.local/bin/irsync daemon -vv");
        at(&h, "Restart=on-failure");
        let pid = at(
            &h,
            "  pid=\"$(sed -n 's/^pid=//p' ~/.local/state/irsync/daemon.lock)\"",
        );
        let wait = at(
            &h,
            "  while kill -0 \"$pid\" 2>/dev/null; do sleep 0.2; done",
        );
        assert!(at(&h, "  kill \"$pid\"") < wait);
        let enable = at(&h, "  systemctl --user enable --now irsync");
        assert!(pid < wait && wait < enable);
        assert!(enable < at(&h, "  loginctl enable-linger $USER"));
        assert!(!h.join("\n").contains("launchctl"));
        // Odd paths are quoted for the shell.
        o.report.log = PathBuf::from("/srv/my state/daemon.log");
        at(
            &howto(&o),
            "  pid=\"$(sed -n 's/^pid=//p' '/srv/my state/daemon.lock')\"",
        );
        // A newer server names its state directory: the lock is there,
        // wherever its log is.
        o.report.log = PathBuf::from("/home/u/Library/Logs/irsync/daemon.log");
        o.report.state = Some(PathBuf::from("/home/u/.local/state/irsync"));
        at(
            &howto(&o),
            "  pid=\"$(sed -n 's/^pid=//p' ~/.local/state/irsync/daemon.lock)\"",
        );
    }

    #[test]
    fn foreign_daemon_gets_no_howto() {
        let o = onboarded(
            Install::Current,
            DaemonOutcome::Foreign {
                exe: "/usr/bin/irsync".into(),
                version: "0.0.9 (x)".into(),
            },
            Some("linux"),
        );
        let s = summary(&o);
        assert_eq!(
            s[1],
            "  another irsync daemon is running there (/usr/bin/irsync, 0.0.9 (x)); left it alone"
        );
        assert!(
            s[2].starts_with("  server myserver is saved with the daemon identity of this config")
        );
        assert!(!s.join("\n").contains("installed"));
        assert!(howto(&o).is_empty());
    }

    /// `pair --server-no-dht` on a running daemon: the setting line, then the
    /// reload; no how-to, since the daemon kept running.
    #[test]
    fn dht_turned_off_and_reloaded() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Reloaded, Some("linux"));
        o.report.dht = Dht::TurnedOff;
        let s = summary(&o);
        let off = at(
            &s,
            "  turned off DHT publishing on myserver ([daemon] dht = false)",
        );
        assert!(off < at(&s, "  told the daemon to reload its settings"));
        assert!(howto(&o).is_empty());
        o.report.dht = Dht::Off;
        assert!(!summary(&o).join("\n").contains("DHT"));
    }

    /// `saved` for a new name, `updated` for a changed id, and nothing
    /// about the name when it existed with the same id (a plain restart).
    #[test]
    fn name_line_says_saved_updated_or_nothing() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Started, Some("linux"));
        o.saved[0].previous_id = None;
        o.saved[0].existed = false;
        let s = summary(&o).join("\n");
        assert!(
            s.contains(&format!("  saved server myserver -> {}", id(2).fmt_short())),
            "{s}"
        );
        o.saved[0].existed = true;
        let s = summary(&o);
        let all = s.join("\n");
        assert!(
            !all.contains("saved server") && !all.contains("updated server"),
            "{s:#?}"
        );
        assert_eq!(
            s.last().unwrap(),
            "  started the daemon (log: /s/daemon.log)"
        );
        o.saved[0].previous_id = Some(id(3));
        let s = summary(&o).join("\n");
        assert!(
            s.contains(&format!(
                "  updated server myserver: {} -> {}",
                id(3).fmt_short(),
                id(2).fmt_short()
            )),
            "{s}"
        );
    }

    /// One line after the daemon line says how the daemon runs.
    #[test]
    fn summary_names_the_service() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Started, Some("linux"));
        o.saved[0].existed = true;
        o.saved[0].previous_id = None;
        for (service, want) in [
            (
                ServiceOutcome::Systemd,
                Some("  the daemon runs as a systemd user service (irsync.service), also after a reboot".to_string()),
            ),
            (
                ServiceOutcome::Launchd,
                Some("  the daemon runs as a launchd agent (org.irsync.daemon, log: /s/daemon.log); after a reboot it starts when you log in on the Mac".to_string()),
            ),
            (
                ServiceOutcome::Skipped,
                Some("  the daemon runs in the background until the server reboots (--no-service)".to_string()),
            ),
            (
                ServiceOutcome::Unavailable,
                Some("  no systemd or launchd user session there: the daemon runs in the background until the server reboots".to_string()),
            ),
            (
                ServiceOutcome::Failed("linger: access denied".into()),
                Some("  warning: could not make the daemon a user service: linger: access denied; it runs in the background until the server reboots".to_string()),
            ),
            (
                ServiceOutcome::Foreign(PathBuf::from("/home/u/.config/systemd/user/irsync.service")),
                Some("  ~/.config/systemd/user/irsync.service was not written by irsync; left it alone. The daemon runs in the background until the server reboots".to_string()),
            ),
            (ServiceOutcome::NotTouched, None),
        ] {
            o.report.service = service.clone();
            let s = summary(&o);
            // A service's output does not go to the log.
            let daemon = match service {
                ServiceOutcome::Systemd | ServiceOutcome::Launchd => at(&s, "  started the daemon"),
                _ => at(&s, "  started the daemon (log: /s/daemon.log)"),
            };
            match want {
                Some(want) => {
                    assert_eq!(s.len(), daemon + 2, "{s:#?}");
                    assert_eq!(s[daemon + 1], want);
                }
                None => assert_eq!(s.len(), daemon + 1, "{s:#?}"),
            }
        }
    }

    /// A multi-line error is one line of the summary.
    #[test]
    fn failed_service_error_is_one_line() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Started, Some("linux"));
        o.report.service = ServiceOutcome::Failed("first\nsecond".into());
        at(
            &summary(&o),
            "  warning: could not make the daemon a user service: first second; it runs in the background until the server reboots",
        );
    }

    /// The manual steps only when irsync could not make the service itself.
    #[test]
    fn howto_only_without_a_service() {
        let mut o = onboarded(Install::Current, DaemonOutcome::Started, Some("linux"));
        for (service, steps) in [
            (ServiceOutcome::Systemd, false),
            (ServiceOutcome::Launchd, false),
            (ServiceOutcome::Skipped, false),
            (ServiceOutcome::NotTouched, false),
            (ServiceOutcome::Unavailable, true),
            (ServiceOutcome::Failed("no".into()), true),
            (
                ServiceOutcome::Foreign(PathBuf::from("/h/.config/systemd/user/irsync.service")),
                true,
            ),
        ] {
            o.report.service = service.clone();
            assert_eq!(!howto(&o).is_empty(), steps, "{service:?}");
        }
    }
}
