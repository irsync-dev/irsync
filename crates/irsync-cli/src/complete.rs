//! What Tab offers: `irsync --tab-complete WORD...`, which the scripts of
//! `irsync completions` run on each Tab (ADR-0070).
//!
//! The words are the command line up to the cursor, `irsync` first and the
//! word being typed last. The answer is lines on stdout: `files` when a local
//! path can go there, else `-`, then one match a line. The shell lists the
//! files itself. Scripts of other versions call this too, so a change to
//! either must leave them working, or offer nothing.
//!
//! It only reads the config file: no network, no logging, no question.

use crate::cli::Args;
use clap_complete::engine::{complete, ArgValueCompleter, CompletionCandidate};
use irsync_engine::config::file::Config;
use irsync_engine::config::keys::{Kind, KEYS};
use irsync_engine::config::paths::Paths;
use irsync_engine::config::writer;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

/// The first argument that asks for an answer. A flag, not a command: an
/// older irsync refuses an unknown flag, but would take a new command's
/// name for a path and the line for a sync.
pub const FLAG: &str = "--tab-complete";

/// Matches that are notes to [`answer`], never shown. A name cannot hold a
/// control character (see [`Names::of`]), so none looks like these.
const FILES: &str = "\u{1}files";
const NO_COMMANDS: &str = "\u{1}no-commands";

/// The heading clap_complete files the commands under.
const COMMANDS: &str = "Commands";

/// The saved names an argument takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    /// `SERVER:` or a local path.
    Operand,
    /// `SERVER:`.
    Listing,
    Server,
    /// A server where a command could go too, but does not make sense.
    ServerFirst,
    Client,
    /// A client, or the file of a public key.
    Grantee,
    Export,
    ExportOrClient,
    /// A key of the config, tables included.
    KeyOrTable,
    /// A key that holds a value.
    Key,
    File,
}

/// Which argument of which command takes which names. Not on the arguments
/// themselves: `irsync grant` and `irsync remote SERVER grant` share theirs, and
/// this machine knows no names for the second.
const TABLE: &[(&str, &str, What)] = &[
    ("", "paths", What::Operand),
    ("sync", "paths", What::Operand),
    ("list", "operand", What::Listing),
    ("remote", "server", What::ServerFirst),
    ("update", "host", What::Server),
    ("server remove", "name", What::Server),
    ("server rename", "old", What::Server),
    ("client remove", "name", What::Client),
    ("client rename", "old", What::Client),
    ("client set", "name", What::Client),
    ("export add", "target", What::File),
    ("export remove", "name", What::Export),
    ("export rename", "old", What::Export),
    ("export set", "name", What::Export),
    ("index", "exports", What::Export),
    ("grant add", "export", What::Export),
    ("grant add", "who", What::Grantee),
    ("grant remove", "export", What::Export),
    ("grant remove", "who", What::Grantee),
    ("grant list", "target", What::ExportOrClient),
    ("config get", "key", What::KeyOrTable),
    ("config set", "key", What::Key),
    ("config remove", "key", What::KeyOrTable),
];

/// The names the config holds; none when it is missing or broken.
#[derive(Debug, Default)]
struct Names {
    servers: Vec<String>,
    clients: Vec<String>,
    exports: Vec<String>,
}

impl Names {
    fn load(config: Option<&Path>) -> Names {
        let Ok(c) = Config::load(&Paths::resolve(config)) else {
            return Names::default();
        };
        Names {
            servers: Names::of(c.servers.entries.keys()),
            clients: Names::of(c.clients.entries.keys()),
            exports: Names::of(c.exports.exports.keys()),
        }
    }

    /// Without the names that have a control character: one match is one
    /// line, and a terminal acts on some of them.
    fn of<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
        names
            .filter(|n| !n.chars().any(char::is_control))
            .cloned()
            .collect()
    }

    fn all(&self, what: What) -> Vec<String> {
        let hosts = || self.servers.iter().map(|s| format!("{s}:"));
        let note = |n: &str| n.to_string();
        match what {
            What::Operand => hosts().chain([note(FILES)]).collect(),
            What::Listing => hosts().collect(),
            What::Server => self.servers.clone(),
            What::ServerFirst => {
                let servers = self.servers.iter().cloned();
                servers.chain([note(NO_COMMANDS)]).collect()
            }
            What::Client => self.clients.clone(),
            What::Grantee => {
                let clients = self.clients.iter().cloned();
                clients.chain([note(FILES)]).collect()
            }
            What::Export => self.exports.clone(),
            What::ExportOrClient => {
                let exports = self.exports.iter();
                exports.chain(&self.clients).cloned().collect()
            }
            What::KeyOrTable => self.keys(true),
            What::Key => self.keys(false),
            What::File => vec![note(FILES)],
        }
    }

    /// The keys of the config, a `*` in one standing for each name of its
    /// table, spelled as `irsync config get` reads them.
    fn keys(&self, tables: bool) -> Vec<String> {
        let mut out = Vec::new();
        for key in KEYS.iter().filter(|k| tables || k.kind != Kind::Table) {
            let Some((table, rest)) = key.path.split_once(".*") else {
                out.push(key.path.to_string());
                continue;
            };
            let names = match table {
                "servers" => &self.servers,
                "clients" => &self.clients,
                "exports" => &self.exports,
                _ => continue,
            };
            for name in names {
                out.push(format!("{table}.{}{rest}", writer::key(name)));
            }
        }
        out
    }

    /// The matches for `typed`, and the notes that go with them.
    fn matches(&self, what: What, typed: &str) -> Vec<CompletionCandidate> {
        self.all(what)
            .into_iter()
            .filter(|n| {
                if n == FILES {
                    // After `SERVER:` the path is the server's.
                    return what != What::Operand || !typed.contains(':');
                }
                // `nas:` for `nas:` would add nothing.
                n == NO_COMMANDS || (n.starts_with(typed) && !(n == typed && n.ends_with(':')))
            })
            .map(CompletionCandidate::new)
            .collect()
    }
}

/// What the argument `a` of the command `path` takes: from [`TABLE`], else
/// files when its type or its value's name says so.
fn what_goes_in(path: &str, a: &clap::Arg) -> Option<What> {
    let id = a.get_id().as_str();
    if let Some((_, _, what)) = TABLE.iter().find(|(p, i, _)| *p == path && *i == id) {
        return Some(*what);
    }
    let is_path = matches!(
        a.get_value_hint(),
        clap::ValueHint::AnyPath | clap::ValueHint::FilePath | clap::ValueHint::DirPath
    );
    let named = a.get_value_names().unwrap_or_default();
    let is_named = named
        .iter()
        .any(|n| matches!(n.as_str(), "FILE" | "DIR" | "PATH"));
    (a.get_action().takes_values() && (is_path || is_named)).then_some(What::File)
}

/// `c`, the command `path`, with [`what_goes_in`] each argument, at every
/// level. The arguments keep their order, which is the order of the operands.
fn with_names(c: clap::Command, path: &str, names: &Arc<Names>) -> clap::Command {
    c.mut_args(|a| {
        let Some(what) = what_goes_in(path, &a) else {
            return a;
        };
        let names = names.clone();
        let operand = a.is_positional();
        a.add(ArgValueCompleter::new(move |typed: &OsStr| {
            let typed = typed.to_string_lossy();
            // Where an operand goes, `-` starts a flag.
            if operand && typed.starts_with('-') {
                return Vec::new();
            }
            names.matches(what, &typed)
        }))
    })
    .mut_subcommands(|s| {
        let path = format!("{path} {}", s.get_name());
        with_names(s, path.trim_start(), names)
    })
}

/// The value of the last `--config` among `words`, but not the one being typed.
fn config_on(words: &[OsString]) -> Option<&Path> {
    let typed = words.len().saturating_sub(1);
    let mut found = None;
    for (i, w) in words[..typed].iter().enumerate() {
        if w == "--" {
            break;
        }
        if w == "--config" && i + 1 < typed {
            found = Some(Path::new(&words[i + 1]));
        } else if let Some(f) = w.to_str().and_then(|w| w.strip_prefix("--config=")) {
            found = Some(Path::new(f));
        }
    }
    found
}

/// The answer for `words`, the last one being typed; `None` when nothing can
/// be said about them.
fn answer(words: Vec<OsString>) -> Option<Vec<String>> {
    let cursor = words.len().checked_sub(1)?;
    let names = Arc::new(Names::load(config_on(&words)));
    let dash = words[cursor].to_string_lossy().starts_with('-');
    let mut cmd = with_names(Args::visible_tree(), "", &names);
    let found = complete(&mut cmd, words, cursor, None).ok()?;
    // A note can come with a flag in front: `--config=` and the note.
    let has = |note| {
        let mut all = found.iter().map(|c| c.get_value().to_string_lossy());
        all.any(|v| v.ends_with(note))
    };
    let no_commands = has(NO_COMMANDS);
    let mut lines = vec![if has(FILES) { "files" } else { "-" }.to_string()];
    lines.extend(
        found
            .iter()
            .filter(|c| !(no_commands && c.get_tag().is_some_and(|t| t.to_string() == COMMANDS)))
            .map(|c| c.get_value().to_string_lossy().into_owned())
            .filter(|v| !v.contains(char::is_control))
            // Every flag, wherever one could go, would bury the names.
            .filter(|v| dash || !v.starts_with('-')),
    );
    Some(lines)
}

/// Answers `irsync --tab-complete WORDS`, and returns the exit code.
pub fn run(words: Vec<OsString>) -> i32 {
    let Some(lines) = answer(words) else {
        return 1;
    };
    let text = lines.join("\n") + "\n";
    match std::io::stdout().lock().write_all(text.as_bytes()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command or an argument that is renamed takes its row with it,
    /// instead of quietly offering nothing.
    #[test]
    fn every_row_names_an_argument() {
        let tree = Args::visible_tree();
        for (path, id, _) in TABLE {
            let mut c = &tree;
            for name in path.split_whitespace() {
                c = c
                    .get_subcommands()
                    .find(|s| s.get_name() == name)
                    .unwrap_or_else(|| panic!("no command {path:?}"));
            }
            assert!(
                c.get_arguments().any(|a| a.get_id() == *id),
                "{path:?} has no argument {id:?}"
            );
        }
    }
}
