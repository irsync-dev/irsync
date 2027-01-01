//! `irsync setup`: sets this machine up as a client, a daemon or both, and
//! keeps it set up (ADR-0046). It makes the keys for the roles chosen, and
//! for the daemon writes, starts or restarts its user service, or starts it
//! in the background.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use anyhow::Context;
use irsync_engine::config::file::Config;
use irsync_engine::config::settings::{Ciphers, Spelled};
use irsync_engine::manage;
use irsync_engine::platform::Platform;
use irsync_proto::config as pb;

use super::{file_paths, finish, id_path, write_key, IdRole};
use crate::cli::{FilesArgs, LogArgs, SetupArgs};
use crate::service::daemon::{self, DaemonOutcome};
use crate::service::ServiceOutcome;

/// A question `irsync setup` asks on the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// "Use this machine as a client?" (default yes).
    Client,
    /// "Run a daemon on this machine?" (no default).
    Daemon,
}

/// What the flags said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wanted {
    pub client: Option<bool>,
    pub daemon: Option<bool>,
    /// `--yes`: the defaults for what is left (no daemon).
    pub yes: bool,
}

/// The roles this machine has already.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Present {
    pub client: bool,
    pub daemon: bool,
}

/// The roles to set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub client: bool,
    pub daemon: bool,
    /// Nothing could be asked (no terminal) where a question was left: the
    /// defaults were taken, and setup says so.
    pub defaulted: bool,
}

/// Decides the roles. A flag decides its role. A machine that has a role
/// already (a second run, after an upgrade say) keeps what it has and is
/// asked nothing. Otherwise `ask` asks, when there is a terminal; with
/// none, or with `--yes`, the client is on and the daemon off. Where no
/// daemon can be set up (`daemon_here` false), the daemon is not
/// asked about and `--daemon=yes` is refused.
pub fn choose(
    w: Wanted,
    p: Present,
    daemon_here: bool,
    mut ask: Option<&mut dyn FnMut(Question) -> bool>,
) -> Result<Choice, String> {
    if w.daemon == Some(true) && !daemon_here {
        return Err(
            "the daemon cannot be set up on this system: start it yourself with `irsync daemon`; `irsync setup --daemon=no` sets up the client"
                .into(),
        );
    }
    let again = p.client || p.daemon;
    let mut defaulted = false;
    let mut decide = |flag: Option<bool>, had: bool, q: Question, default: bool| match flag {
        Some(v) => v,
        None if again => had,
        None if w.yes => default,
        None => match ask.as_mut() {
            Some(ask) => ask(q),
            None => {
                defaulted = true;
                default
            }
        },
    };
    let client = decide(w.client, p.client, Question::Client, true);
    let daemon = if daemon_here {
        decide(w.daemon, p.daemon, Question::Daemon, false)
    } else {
        false
    };
    Ok(Choice {
        client,
        daemon,
        defaulted,
    })
}

/// `irsync setup`: the lines it did on stderr, then one `ROLE ID` line
/// per role this machine has on stdout, as `irsync id list` prints them.
pub fn run(a: &SetupArgs, log: LogArgs, f: &FilesArgs) -> i32 {
    finish("setup", setup(a, log, f))
}

/// `irsync serve --setup`: makes or keeps the daemon and the panel,
/// without starting either, since `irsync serve` runs them itself. Does
/// nothing when both are set up already.
pub fn for_serve(log: LogArgs, f: &FilesArgs) -> anyhow::Result<()> {
    let a = SetupArgs {
        client: Some(false),
        daemon: Some(true),
        panel: Some(true),
        reset_panel_password: false,
        yes: true,
        no_service: true,
        service_account: None,
    };
    setup_roles(&a, log, f, Start::No)
}

/// Whether setup starts what it sets up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// As a user service, or in the background (`irsync setup`).
    Yes,
    /// Not at all (`irsync serve --setup`).
    No,
}

fn setup(a: &SetupArgs, log: LogArgs, f: &FilesArgs) -> anyhow::Result<()> {
    setup_roles(a, log, f, Start::Yes)
}

fn setup_roles(a: &SetupArgs, log: LogArgs, f: &FilesArgs, start: Start) -> anyhow::Result<()> {
    let paths = file_paths(f);
    let settings = Config::load(&paths)?.settings;
    let client_key = id_path(f, &settings, IdRole::Client);
    let daemon_key = id_path(f, &settings, IdRole::Daemon);
    let daemon_here = Platform::CURRENT.sets_up_a_daemon();
    let present = Present {
        client: exists(&client_key),
        daemon: has_daemon_role(f, &settings),
    };
    let wanted = Wanted {
        client: a.client,
        daemon: a.daemon,
        yes: a.yes,
    };
    let terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let mut on_terminal = ask_on_terminal;
    let ask: Option<&mut dyn FnMut(Question) -> bool> = if terminal {
        Some(&mut on_terminal)
    } else {
        None
    };
    let choice = choose(wanted, present, daemon_here, ask).map_err(anyhow::Error::msg)?;
    let web_key = id_path(f, &settings, IdRole::Panel);
    let panel_here = Platform::CURRENT.sets_up_a_panel();
    let panel = panel_wanted(a.panel, exists(&web_key), choice.daemon, panel_here)
        .map_err(anyhow::Error::msg)?;
    if choice.defaulted {
        // Said even with -q: what was chosen for the user.
        eprintln!(
            "irsync: no terminal to ask, so this machine is set up as {}; \
             --client=yes|no and --daemon=yes|no choose",
            match (choice.client, choice.daemon) {
                (true, true) => "a client and a daemon",
                (true, false) => "a client, without a daemon",
                (false, true) => "a daemon, without a client",
                (false, false) => "neither a client nor a daemon",
            }
        );
    }
    // Before any key is made: the daemon refuses to run as root.
    if choice.daemon && super::running_as_root() {
        anyhow::bail!(
            "this account is root, and {}",
            crate::ssh::onboard::ROOT_ACCOUNT
        );
    }
    // Quiet: setup says what it made in its own words.
    let quiet = LogArgs { quiet: true, ..log };
    let mut ids = Vec::new();
    if choice.client {
        if !exists(&client_key) {
            write_key(
                f,
                quiet,
                &settings,
                &client_key,
                IdRole::Client.comment(),
                false,
            )?;
            say!(
                log,
                "irsync: made the client identity {}",
                client_key.display()
            );
        }
        ids.push(("client", public_id(&client_key)?));
    }
    if choice.daemon {
        if !exists(&daemon_key) {
            // Never encrypted: a service starts it with no one to type a
            // passphrase.
            let plain = FilesArgs {
                config: f.config.clone(),
                passphrase_file: None,
                identity: f.identity.clone(),
            };
            write_key(
                &plain,
                quiet,
                &settings,
                &daemon_key,
                IdRole::Daemon.comment(),
                false,
            )?;
            say!(
                log,
                "irsync: made the daemon identity {}",
                daemon_key.display()
            );
        }
        let tuned = match prefer_chacha20(
            &paths.config,
            irsync_engine::platform::has_aes_instructions(),
        ) {
            Ok(tuned) => tuned,
            // The daemon works without it, only slower: a config file that
            // cannot be written does not stop the setup.
            Err(e) => {
                say!(
                    log,
                    "irsync: warning: could not set ciphers = \"chacha20\" for this CPU: {e:#}"
                );
                false
            }
        };
        if tuned {
            say!(
                log,
                "irsync: this CPU has no AES instructions: set ciphers = \"chacha20\" in [daemon]"
            );
        }
        let state = irsync_engine::config::paths::require_state_dir(&settings.state_dir)?;
        if start == Start::Yes {
            // A daemon that keeps running is told of the new setting.
            let (outcome, service) =
                daemon::run(&paths, state, a.no_service, a.service_account, tuned)?;
            for line in daemon_lines(&outcome, &service, &daemon::log_path(state)) {
                say!(log, "irsync: {line}");
            }
            // Raw, so the unit file and commands can be pasted.
            let os = Some(std::env::consts::OS);
            for line in crate::ssh::onboard::howto(os, &outcome, &service, state) {
                say!(log, "{line}");
            }
        }
        ids.push(("daemon", public_id(&daemon_key)?));
    } else if a.daemon == Some(false) && daemon_here {
        // The panel goes first: it manages this daemon.
        if a.panel == Some(false) {
            remove_panel(&paths.config, &web_key, log)?;
        }
        let r = daemon::remove(&paths, &settings.state_dir)?;
        if r.stopped {
            say!(log, "irsync: stopped the daemon");
        }
        if let Some(file) = &r.service_file {
            say!(log, "irsync: removed its service {}", file.display());
        }
        if let Some(name) = &r.windows_service {
            say!(log, "irsync: removed its Windows service {name}");
        }
        for line in &r.left {
            say!(log, "irsync: {line}");
        }
        if !r.stopped
            && r.service_file.is_none()
            && r.windows_service.is_none()
            && r.left.is_empty()
        {
            say!(log, "irsync: no daemon was set up here");
        }
        if exists(&daemon_key) {
            say!(
                log,
                "irsync: kept the daemon identity {}",
                daemon_key.display()
            );
        }
    }
    if panel {
        if !exists(&web_key) {
            // Never encrypted: a service starts it with no one to type a
            // passphrase.
            let plain = FilesArgs {
                config: f.config.clone(),
                passphrase_file: None,
                identity: f.identity.clone(),
            };
            write_key(
                &plain,
                quiet,
                &settings,
                &web_key,
                IdRole::Panel.comment(),
                false,
            )?;
            say!(log, "irsync: made the panel identity {}", web_key.display());
        }
        let id = public_id(&web_key)?;
        if grant_panel(&paths.config, id)? {
            say!(
                log,
                "irsync: the panel may manage this daemon: [clients.{PANEL}] with admin = \"rw\""
            );
        }
        ids.push(("panel", id));
        start_panel(&paths.config, &settings, a, log, start)?;
    } else if a.panel == Some(false) && a.daemon != Some(false) {
        remove_panel(&paths.config, &web_key, log)?;
    }
    if a.reset_panel_password {
        if !panel {
            anyhow::bail!("--reset-panel-password: no panel is set up here");
        }
        reset_panel_password(&settings, log)?;
    }
    for (role, id) in ids {
        println!("{role} {id}");
    }
    Ok(())
}

/// The name of the panel's client entry on its daemon.
pub const PANEL: &str = "panel";

/// Whether to set up the panel (ADR-0059): `--panel` decides; a
/// machine that has its key keeps it. It needs the daemon on this machine
/// (`daemon`), and a system that sets the panel up (`panel_here`).
pub fn panel_wanted(
    flag: Option<bool>,
    present: bool,
    daemon: bool,
    panel_here: bool,
) -> Result<bool, String> {
    let wanted = flag.unwrap_or(present);
    if !wanted {
        return Ok(false);
    }
    if !panel_here {
        return Err("the panel cannot be set up on Windows yet".into());
    }
    if !daemon {
        return Err(if flag == Some(true) {
            "the panel needs the daemon on this machine: add --daemon=yes".into()
        } else {
            "the panel needs the daemon on this machine: --panel=no removes it too".into()
        });
    }
    Ok(true)
}

/// Lets the key `id` manage the daemon of the config file `config`, as
/// client [`PANEL`] with `admin = "rw"`. Returns whether it changed
/// anything. A client of that name with another id is the admin's own:
/// refused, not replaced.
fn grant_panel(config: &Path, id: iroh::EndpointId) -> anyhow::Result<bool> {
    use irsync_daemon::manage::clients::{client_add, client_set, parse_setting};
    let (changed, _) = manage::edit(config, |msg| -> anyhow::Result<bool> {
        let entry = msg.clients.iter().find(|c| c.name == PANEL);
        let same_id = entry.is_some_and(|c| irsync_daemon::manage::id_of(&c.client_id) == Some(id));
        if entry.is_some() && !same_id {
            anyhow::bail!(
                "a client named {PANEL} with another id is in the config; remove it first \
                 (irsync client remove {PANEL}), or give it another name (irsync client \
                 rename {PANEL} NAME)"
            );
        }
        let before = msg.clients.clone();
        client_add(msg, PANEL, id)?;
        client_set(msg, PANEL, &[parse_setting("admin=rw")?])?;
        Ok(msg.clients != before)
    })?;
    Ok(changed)
}

/// Gets the panel running: its certificate first, when it has none,
/// then its service; and says where to finish the setup, when no password
/// is set yet.
fn start_panel(
    config: &Path,
    settings: &irsync_engine::config::settings::Settings,
    a: &SetupArgs,
    log: LogArgs,
    start: Start,
) -> anyhow::Result<()> {
    use crate::service::panel::{self, WebOutcome};
    let w = &settings.panel;
    if w.tls && !exists(&w.cert) {
        let fp = irsync_web::cert::make(&w.cert, &w.cert_key)?;
        say!(
            log,
            "irsync: made the panel's self-signed certificate {} (SHA-256 {fp})",
            w.cert.display()
        );
    }
    let state = irsync_engine::config::paths::require_state_dir(&settings.state_dir)?;
    // The lines of the panel that starts now, not of an earlier one.
    let _ = std::fs::remove_file(irsync_web::setup_file::path(state));
    if start == Start::No {
        return Ok(());
    }
    let outcome = panel::run(config, state, a.no_service)?;
    let started = match &outcome {
        WebOutcome::Started(_) => {
            say!(log, "irsync: started the panel as a user service");
            true
        }
        WebOutcome::Restarted(_) => {
            say!(log, "irsync: restarted the panel on this build");
            true
        }
        WebOutcome::Skipped | WebOutcome::Unavailable => {
            say!(
                log,
                "irsync: the panel is not started as a service here: `irsync panel` runs it"
            );
            false
        }
        WebOutcome::Foreign(file) => {
            say!(
                log,
                "irsync: {} was not written by irsync; left it alone",
                file.display()
            );
            false
        }
        WebOutcome::Failed(e) => {
            say!(log, "irsync: warning: could not start the panel: {e}");
            false
        }
    };
    if started {
        print_setup_lines(settings, state, log);
    }
    Ok(())
}

/// The panel's "Finish setup at" lines, once it has written them,
/// while no password is set.
fn print_setup_lines(
    settings: &irsync_engine::config::settings::Settings,
    state: &Path,
    log: LogArgs,
) {
    let hash = irsync_web::password::path_for(&settings.panel.identity);
    if exists(&hash) {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(lines) = irsync_web::read_setup_file(state) {
            for l in lines.lines() {
                // Said even with -q: the setup cannot go on without it.
                eprintln!("{l}");
            }
            return;
        }
        if std::time::Instant::now() >= deadline {
            say!(
                log,
                "irsync: the panel has not said where to finish the setup yet; its log has it"
            );
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// `--reset-panel-password`: forgets the password, and restarts a running
/// panel so it prints a new code.
fn reset_panel_password(
    settings: &irsync_engine::config::settings::Settings,
    log: LogArgs,
) -> anyhow::Result<()> {
    let hash = irsync_web::password::path_for(&settings.panel.identity);
    match std::fs::remove_file(&hash) {
        Ok(()) => say!(log, "irsync: removed the panel's password"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            say!(log, "irsync: the panel has no password yet");
        }
        Err(e) => return Err(e).with_context(|| format!("removing {}", hash.display())),
    }
    let state = &settings.state_dir;
    let _ = std::fs::remove_file(irsync_web::setup_file::path(state));
    if crate::service::panel::restart()? {
        say!(log, "irsync: restarted the panel");
        print_setup_lines(settings, state, log);
    } else {
        say!(
            log,
            "irsync: the next start of the panel prints a new one-time code"
        );
    }
    Ok(())
}

/// `--panel=no`: stops and removes the panel's service, removes
/// client [`PANEL`] from the config file `config`, the panel's
/// key at `key` and its password, and the certificate irsync made for
/// it; says what it did.
fn remove_panel(config: &Path, key: &Path, log: LogArgs) -> anyhow::Result<()> {
    let (file, left) = crate::service::panel::remove()?;
    if let Some(file) = file {
        say!(
            log,
            "irsync: stopped the panel and removed its service {}",
            file.display()
        );
    }
    for line in left {
        say!(log, "irsync: {line}");
    }
    let settings =
        Config::load(&irsync_engine::config::paths::Paths::resolve(Some(config)))?.settings;
    let w = &settings.panel;
    let _ = std::fs::remove_file(irsync_web::password::path_for(key));
    let _ = std::fs::remove_file(irsync_web::setup_file::path(&settings.state_dir));
    let ours =
        std::fs::read_to_string(&w.cert).is_ok_and(|t| t.starts_with(irsync_web::cert::MARKER));
    if ours {
        for p in [&w.cert, &w.cert_key] {
            let _ = std::fs::remove_file(p);
        }
        say!(
            log,
            "irsync: removed the panel's certificate {}",
            w.cert.display()
        );
    }
    let (removed, _) = manage::edit(config, |msg| -> anyhow::Result<bool> {
        if !msg.clients.iter().any(|c| c.name == PANEL) {
            return Ok(false);
        }
        irsync_daemon::manage::clients::client_remove(msg, PANEL, true)?;
        Ok(true)
    })?;
    if removed {
        say!(
            log,
            "irsync: removed client {PANEL} from {}",
            config.display()
        );
    }
    let had_key = exists(key);
    if had_key {
        let public = super::pub_path_of(key);
        for p in [key, public.as_path()] {
            match std::fs::remove_file(p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("removing {}", p.display())),
            }
        }
        say!(log, "irsync: removed the panel identity {}", key.display());
    }
    if !removed && !had_key {
        say!(log, "irsync: no panel was set up here");
    }
    Ok(())
}

/// Sets `[daemon] ciphers = "chacha20"` in the config file when this CPU has
/// no AES instructions (`has_aes`) and the file does not set `ciphers`
/// yet: a value already there is the admin's. Returns whether it did.
fn prefer_chacha20(config: &Path, has_aes: bool) -> anyhow::Result<bool> {
    let set = |msg: &pb::Config| msg.daemon.as_ref().is_some_and(|d| d.ciphers.is_some());
    if has_aes || set(&manage::load_message(config)?) {
        return Ok(false);
    }
    let (tuned, _) = manage::edit_as_is(config, |msg| {
        // Read again under the lock.
        if set(msg) {
            return Ok(false);
        }
        let d = msg.daemon.get_or_insert_default();
        d.ciphers = Some(Ciphers::Chacha20.to_message());
        let comment = pb::Comment {
            above: vec![CIPHERS_COMMENT.into()],
            ..Default::default()
        };
        d.key_comments.insert("ciphers".into(), comment);
        Ok(true)
    })?;
    Ok(tuned)
}

/// What setup writes above the `ciphers` it sets.
const CIPHERS_COMMENT: &str =
    "# Set by irsync setup: this CPU has no AES instructions. \"all\" turns it off.";

/// This machine has the daemon role: a daemon key, and its daemon set up
/// (a service irsync wrote, or a daemon running).
fn has_daemon_role(f: &FilesArgs, settings: &irsync_engine::config::settings::Settings) -> bool {
    Platform::CURRENT.sets_up_a_daemon()
        && exists(&id_path(f, settings, IdRole::Daemon))
        && daemon::installed(&settings.state_dir)
}

/// `irsync ssh-info`: what `pair` reads first on a server
/// ([`crate::ssh::compat::Info`]). Reads only; makes no key.
pub fn run_ssh_info(f: &FilesArgs) -> i32 {
    finish(
        "ssh-info",
        (|| {
            let settings = Config::load(&file_paths(f))?.settings;
            let info = crate::ssh::compat::Info {
                version: irsync_engine::build_info::LONG_VERSION.clone(),
                speaks: crate::ssh::compat::Speaks::this_build(),
                client: exists(&id_path(f, &settings, IdRole::Client)),
                daemon: has_daemon_role(f, &settings),
                running: daemon::running(&settings.state_dir).is_ok(),
                daemon_id: Some(id_path(f, &settings, IdRole::Daemon))
                    .filter(|k| exists(k))
                    .map(|k| public_id(&k))
                    .transpose()?
                    .map(|id| id.to_string()),
            };
            print!("{}", info.to_lines());
            Ok(())
        })(),
    )
}

/// Whether anything is at `path`, a dangling link included.
fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// The EndpointId of the key at `path`, from its public half: no
/// passphrase needed.
fn public_id(path: &Path) -> anyhow::Result<iroh::EndpointId> {
    Ok(irsync_engine::identity::read_public(path, "")
        .with_context(|| format!("reading {}", path.display()))?
        .id)
}

/// What became of the daemon, and how it runs; `log` is where it keeps
/// its own log outside systemd.
fn daemon_lines(d: &DaemonOutcome, s: &ServiceOutcome, log: &Path) -> Vec<String> {
    let until = irsync_engine::platform::daemonize::BACKGROUND_UNTIL;
    let until = format!("the daemon runs in the background {until}");
    let log = log.display();
    let mut out = Vec::new();
    match d {
        DaemonOutcome::Running => {}
        DaemonOutcome::Reloaded => out.push("told the daemon to reload its settings".into()),
        DaemonOutcome::Started => out.push("started the daemon".into()),
        DaemonOutcome::Restarted { old_version } => out.push(format!(
            "restarted the daemon on this build (was {old_version})"
        )),
        DaemonOutcome::Foreign { exe, version } => out.push(format!(
            "another irsync daemon is running here ({}, {version}); left it alone",
            exe.display()
        )),
    }
    out.extend(match s {
        ServiceOutcome::Systemd => Some(
            "the daemon runs as a systemd user service (irsync.service), also after a \
             reboot; its log: journalctl --user -u irsync"
                .to_string(),
        ),
        ServiceOutcome::Launchd => Some(format!(
            "the daemon runs as a launchd agent (org.irsync.daemon); after a reboot it \
             starts when you log in. Its log: {log}"
        )),
        ServiceOutcome::Skipped => Some(format!("{until} (--no-service). Its log: {log}")),
        ServiceOutcome::Unavailable => Some(format!(
            "no systemd or launchd user session here: {until}. Its log: {log}"
        )),
        ServiceOutcome::Failed(e) => Some(format!(
            "warning: could not make the daemon a user service: {}; {until}. Its log: {log}",
            e.replace(['\r', '\n'], " ")
        )),
        ServiceOutcome::Foreign(p) => Some(format!(
            "{} was not written by irsync; left it alone, and {until}. Its log: {log}",
            p.display()
        )),
        ServiceOutcome::WindowsService(name) => Some(format!(
            "the daemon runs as the Windows service {name}, also after a reboot, before \
             anyone signs in. Its firewall rule lets it receive connections on every \
             network, public ones too. Its log: {log}"
        )),
        ServiceOutcome::ForeignService(name) => Some(format!(
            "the Windows service {name} was not set up by irsync; left it alone, and {until}. \
             Its log: {log}"
        )),
        ServiceOutcome::NotTouched => None,
    });
    out
}

/// Asks `q` on the terminal until it gets an answer. An empty answer takes
/// the default where there is one; the end of input takes it too, or no.
fn ask_on_terminal(q: Question) -> bool {
    let (prompt, default) = match q {
        Question::Client => (
            "Use this machine as a client, to sync with servers? [Y/n] ",
            Some(true),
        ),
        Question::Daemon => (
            "Run a daemon on this machine, so others can sync with it? [y/n] ",
            None,
        ),
    };
    ask_yes_no(prompt, default)
}

/// Asks `prompt` on the terminal until it gets a yes or a no. An empty
/// answer takes `default` where there is one; the end of input takes it
/// too, or no.
pub(super) fn ask_yes_no(prompt: &str, default: Option<bool>) -> bool {
    let stdin = std::io::stdin();
    loop {
        eprint!("irsync: {prompt}");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => return default.unwrap_or(false),
            Ok(_) => {}
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return true,
            "n" | "no" => return false,
            "" if default.is_some() => return default.unwrap_or(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRESH: Present = Present {
        client: false,
        daemon: false,
    };

    /// `choose` with a terminal that answers `answers` in turn; returns the
    /// choice and the questions asked.
    fn asked(
        w: Wanted,
        p: Present,
        daemon_here: bool,
        answers: &[bool],
    ) -> (Result<Choice, String>, Vec<Question>) {
        let mut asked = Vec::new();
        let mut it = answers.iter();
        let mut ask = |q: Question| {
            asked.push(q);
            *it.next().expect("asked more than expected")
        };
        let c = choose(w, p, daemon_here, Some(&mut ask));
        (c, asked)
    }

    /// `prefer_chacha20` on a config file with `text` (none: no file): what
    /// it returned, and the file after it.
    fn tuned(text: Option<&str>, has_aes: bool) -> (bool, Option<String>) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("irsync.toml");
        if let Some(t) = text {
            irsync_engine::fs::private::write(&file, t).unwrap();
        }
        let did = prefer_chacha20(&file, has_aes).unwrap();
        (did, std::fs::read_to_string(&file).ok())
    }

    #[test]
    fn a_cpu_without_aes_gets_chacha20_in_the_config() {
        let (did, text) = tuned(None, false);
        assert!(did);
        let text = text.unwrap();
        assert!(
            text.contains(&format!("{CIPHERS_COMMENT}\nciphers = \"chacha20\"\n")),
            "{text}"
        );
        // What the file had stays.
        let (did, text) = tuned(Some("[daemon]\n# why\nportmap = false\n"), false);
        assert!(did);
        let text = text.unwrap();
        assert!(text.contains("# why\nportmap = false\n"), "{text}");
        assert!(text.contains("ciphers = \"chacha20\"\n"), "{text}");
    }

    #[test]
    fn a_cpu_with_aes_and_a_set_value_leave_the_config_alone() {
        assert_eq!(tuned(None, true), (false, None));
        for value in ["all", "chacha20"] {
            let text = format!("[daemon]\nciphers = \"{value}\"   # mine\n");
            assert_eq!(tuned(Some(&text), false), (false, Some(text.clone())));
        }
    }

    fn c(client: bool, daemon: bool, defaulted: bool) -> Choice {
        Choice {
            client,
            daemon,
            defaulted,
        }
    }

    #[test]
    fn the_panel_is_kept_by_default_and_needs_the_daemon() {
        // Not asked: a flag adds it, a machine that has it keeps it.
        assert_eq!(panel_wanted(None, false, true, true), Ok(false));
        assert_eq!(panel_wanted(None, true, true, true), Ok(true));
        assert_eq!(panel_wanted(Some(true), false, true, true), Ok(true));
        assert_eq!(panel_wanted(Some(false), true, true, true), Ok(false));
        let e = panel_wanted(Some(true), false, false, true).unwrap_err();
        assert!(e.contains("add --daemon=yes"), "{e}");
        let e = panel_wanted(None, true, false, true).unwrap_err();
        assert!(e.contains("--panel=no removes it too"), "{e}");
        let e = panel_wanted(Some(true), false, false, false).unwrap_err();
        assert!(e.contains("Windows"), "{e}");
        // Taking it away needs no daemon.
        assert_eq!(panel_wanted(Some(false), true, false, false), Ok(false));
    }

    #[test]
    fn a_terminal_is_asked_both_questions() {
        let (r, q) = asked(Wanted::default(), FRESH, true, &[false, true]);
        assert_eq!(r, Ok(c(false, true, false)));
        assert_eq!(q, [Question::Client, Question::Daemon]);
    }

    #[test]
    fn flags_answer_their_questions() {
        let w = Wanted {
            client: Some(false),
            daemon: None,
            yes: false,
        };
        let (r, q) = asked(w, FRESH, true, &[true]);
        assert_eq!(r, Ok(c(false, true, false)));
        assert_eq!(q, [Question::Daemon]);
        let w = Wanted {
            client: Some(true),
            daemon: Some(true),
            yes: false,
        };
        let (r, q) = asked(w, FRESH, true, &[]);
        assert_eq!(r, Ok(c(true, true, false)));
        assert!(q.is_empty());
    }

    #[test]
    fn yes_takes_the_defaults_and_asks_nothing() {
        let w = Wanted {
            yes: true,
            ..Wanted::default()
        };
        let (r, q) = asked(w, FRESH, true, &[]);
        assert_eq!(r, Ok(c(true, false, false)));
        assert!(q.is_empty());
    }

    #[test]
    fn no_terminal_takes_the_defaults_and_says_so() {
        assert_eq!(
            choose(Wanted::default(), FRESH, true, None),
            Ok(c(true, false, true))
        );
        // Nothing was left to ask: nothing to say.
        let w = Wanted {
            client: Some(true),
            daemon: Some(false),
            yes: false,
        };
        assert_eq!(choose(w, FRESH, true, None), Ok(c(true, false, false)));
    }

    #[test]
    fn a_machine_with_a_role_keeps_what_it_has_and_is_asked_nothing() {
        let daemon_only = Present {
            client: false,
            daemon: true,
        };
        let (r, q) = asked(Wanted::default(), daemon_only, true, &[]);
        assert_eq!(r, Ok(c(false, true, false)));
        assert!(q.is_empty());
        assert_eq!(
            choose(Wanted::default(), daemon_only, true, None),
            Ok(c(false, true, false))
        );
        // A flag still adds a role or takes one away.
        let w = Wanted {
            client: Some(true),
            daemon: Some(false),
            yes: false,
        };
        assert_eq!(
            choose(w, daemon_only, true, None),
            Ok(c(true, false, false))
        );
    }

    #[test]
    fn without_a_daemon_here_the_daemon_is_not_asked_about_and_refused() {
        let (r, q) = asked(Wanted::default(), FRESH, false, &[true]);
        assert_eq!(r, Ok(c(true, false, false)));
        assert_eq!(q, [Question::Client]);
        assert_eq!(
            choose(Wanted::default(), FRESH, false, None),
            Ok(c(true, false, true))
        );
        let w = Wanted {
            daemon: Some(true),
            ..Wanted::default()
        };
        let e = choose(w, FRESH, false, None).unwrap_err();
        assert!(e.contains("cannot be set up on this system"), "{e}");
    }
}
