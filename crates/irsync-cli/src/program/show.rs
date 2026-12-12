//! `irsync show`: plain, `--debug` and `--debug=json`, each hidden unless
//! `--redacted=no` (ADR-0042).

mod facts;
mod node;
mod print;
mod redact;

use std::io::Write;

use anyhow::Context;
use irsync_daemon::manage;
use irsync_engine::config::file::Config;
use irsync_engine::identity::{
    client_key_path, public_key_line, read_public, refuse_open_key, KeySource, PassphraseSource,
};

use crate::cli::{DebugFormat, FilesArgs, LogArgs, ShowArgs};
use facts::Facts;
use redact::Redactor;

/// The last line of every hidden output.
pub const CLOSING: &str =
    "Private details are hidden (names, paths, ids, host and user); --redacted=no shows them.";

/// `irsync show`, in the form `args` asks for. 0, or 1 when plain `show`
/// fails or the output cannot be written.
pub fn run(args: &ShowArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    let redacted = args.redacted();
    let facts = Facts::new(files);
    let out = match args.debug {
        None => match plain(&facts, files, redacted) {
            Ok(out) => out,
            Err(e) => {
                eprintln!("irsync show: {e:#}");
                return 1;
            }
        },
        Some(format) => {
            let report = print::report(&facts);
            let report = if redacted {
                print::hide(&report, &Redactor::new(&facts.private()))
            } else {
                report
            };
            match format {
                DebugFormat::Human => print::human(&report),
                DebugFormat::Json => format!("{}\n", print::json(&report, redacted)),
            }
        }
    };
    // The closing line ends stdout, except for JSON: stdout stays JSON, and
    // the line goes to stderr, where `-q` leaves it out.
    let json = matches!(args.debug, Some(DebugFormat::Json));
    let out = if redacted && !json {
        format!("{out}{CLOSING}\n")
    } else {
        out
    };
    let mut stdout = std::io::stdout().lock();
    if let Err(e) = stdout
        .write_all(out.as_bytes())
        .and_then(|()| stdout.flush())
    {
        eprintln!("irsync show: writing the output: {e}");
        return 1;
    }
    if redacted && json && !log.quiet {
        eprintln!("{CLOSING}");
    }
    0
}

/// Plain `show`: the config, both identities, servers, clients and
/// exports, as `manage::show::report` prints them; hidden when `redacted`.
fn plain(facts: &Facts, files: &FilesArgs, redacted: bool) -> anyhow::Result<String> {
    let paths = facts.paths();
    // Loaded here, not through `facts`, so a bad config fails with its
    // whole error, as before.
    let config = Config::load(paths)?;
    let settings = &config.settings;
    // The servers and clients sections are `server list` and
    // `client list`, line for line.
    let msg = manage::load_message(&paths.config)?;
    let server_lines = manage::servers::server_list(&msg);
    let client_lines = manage::clients::client_list(&msg);
    let (path, ssh) = match files.identity.as_deref() {
        Some(p) => (p, None),
        None => (
            settings.identity.as_path(),
            settings.ssh_identity.as_deref(),
        ),
    };
    let key = client_key_path(path, ssh);
    // A key that exists is read from its public half: no passphrase. One
    // that does not is generated, as `show` always has.
    let (client, client_line) = if key.symlink_metadata().is_ok() {
        // As before, a key that other users can read stops `show`.
        let p = refuse_open_key(key, settings.unsafe_config_allowed)
            .and_then(|()| read_public(key, "irsync"))
            .with_context(|| format!("loading identity {}", key.display()))?;
        (p.id, p.line)
    } else {
        let pass = PassphraseSource::from_env(
            files.passphrase_file.clone(),
            settings.unsafe_config_allowed,
        );
        let (secret, source) =
            irsync_client::client_identity(files.identity.as_deref(), settings, &pass)?;
        if let KeySource::Generated(p) = &source {
            let path = p.display().to_string();
            let path = if redacted {
                // The config's names and roots, for a key path outside the
                // home.
                let _ = facts.config();
                Redactor::new(&facts.private()).text(&path)
            } else {
                path
            };
            eprintln!("irsync: generated identity {path}");
        }
        (secret.public(), public_key_line(&secret, "irsync"))
    };
    // Read-only, like `id show`: the daemon's key is never made here.
    let daemon_path = &settings.daemon.identity;
    let daemon = if daemon_path.symlink_metadata().is_ok() {
        let comment = super::IdRole::Daemon.comment();
        let p = refuse_open_key(daemon_path, settings.unsafe_config_allowed)
            .and_then(|()| read_public(daemon_path, comment))
            .with_context(|| format!("identity {}", daemon_path.display()))?;
        Some(p.id)
    } else {
        None
    };
    let out = manage::show::report(
        paths,
        &config,
        &server_lines,
        &client_lines,
        (&client, &client_line),
        daemon.as_ref(),
    );
    if !redacted {
        return Ok(out);
    }
    // The names, roots and ids the config holds.
    let _ = facts.config();
    let mut private = facts.private();
    note(&mut private.ids, &client.to_string());
    // The key line is hidden whole, as in `--debug`.
    note(&mut private.public_keys, &client_line);
    if let Some(id) = &daemon {
        note(&mut private.ids, &id.to_string());
    }
    Ok(Redactor::new(&private).text(&out))
}

fn note(list: &mut Vec<String>, v: &str) {
    if !list.iter().any(|x| x == v) {
        list.push(v.to_string());
    }
}
