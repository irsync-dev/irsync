pub mod progress;

use clap::{ArgAction, Args as _, CommandFactory, FromArgMatches, Parser, Subcommand};
use irsync_client::Operands;
use irsync_engine::config::duration;
use irsync_engine::config::settings::{parse_debug_addr, parse_log_size, PqKeyExchange};
use irsync_engine::location::Location;
pub use irsync_engine::location::UsageError;
use irsync_engine::net::addr::HostPort;
use irsync_engine::options::{Append, DeleteMode, Direction, FilterRule, Preserve, SyncOptions};
use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The help of `--debug-addr`: the port stays open until what ends the wait
/// (`platform::wait_for_exit_signal`), SIGINT or SIGHUP on Unix, Ctrl-C or
/// Ctrl-Break on Windows.
const DEBUG_ADDR_HELP: &str = match irsync_engine::platform::Platform::CURRENT {
    irsync_engine::platform::Platform::Unix => {
        "Serve metrics and span timings over HTTP at `IP:PORT` (a bare port means \
         127.0.0.1); the port stays open after the sync until SIGINT or SIGHUP"
    }
    irsync_engine::platform::Platform::Windows => {
        "Serve metrics and span timings over HTTP at `IP:PORT` (a bare port means \
         127.0.0.1); the port stays open after the sync until Ctrl-C or Ctrl-Break"
    }
};

/// Exactly one side must be remote; several sources only for local -> remote.
pub fn validate(src: &[Location], dest: &Location) -> Result<Direction, UsageError> {
    if src.is_empty() {
        return Err(UsageError("missing source argument".into()));
    }
    let remote_srcs = src.iter().filter(|l| l.is_remote()).count();
    match (remote_srcs, dest.is_remote()) {
        (0, true) => Ok(Direction::ClientSends),
        (0, false) => Err(UsageError(
            "neither source nor destination is remote; irsync needs one remote side".into(),
        )),
        (_, true) => Err(UsageError(
            "source and destination cannot both be remote".into(),
        )),
        (1, false) if src.len() == 1 => Ok(Direction::DaemonSends),
        _ => Err(UsageError(
            "multiple sources are only supported from local paths to a remote destination".into(),
        )),
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "irsync",
    version = irsync_engine::build_info::LONG_VERSION.as_str(),
    about = "rsync-like directory sync over iroh",
    help_template = HELP_TEMPLATE,
    after_help = AFTER_HELP,
    propagate_version = true
)]
#[command(disable_help_subcommand = true)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Option<Command>,
    #[command(flatten)]
    pub log: LogArgs,
    #[command(flatten)]
    pub files: FilesArgs,
    #[command(flatten)]
    pub sync: SyncArgs,
}

/// clap's default template with the build info on top; subcommands get it
/// in [`Args::command_tree`] since the template is not inherited.
const HELP_TEMPLATE: &str = "{name} {version}\n{about-with-newline}\n\
                             {usage-heading} {usage}\n\n{all-args}{after-help}";

/// A first sync, from nothing to a push and a pull: over ssh, or by hand.
const AFTER_HELP: &str = "\
Quick start over ssh (irsync installed on the client only):
  If `ssh myserver` logs you in, set the server up once:
    irsync pair myserver
  This installs this version of irsync on the server, grants this client
  access to any path (all_paths=rw), starts the daemon and saves `myserver`
  as a server. Then push and pull over iroh:
    irsync -av ~/Photos/ myserver:/srv/photos/
    irsync -av myserver:/srv/photos/ ~/Photos/  # pull them back
  Only `irsync pair` uses ssh; a sync never does. To share only named
  directories instead of any path, set the server up by hand as below.

Getting started by hand (irsync installed on both sides):
  On the client, make its identity and print its id:
    irsync id add                               # `irsync id list` once it has one

  On the server, export a directory, let the client in and start the daemon:
    irsync export add photos:/srv/photos        # prints the daemon's id
    irsync client add myclient <client-id>
    irsync grant add photos myclient
    irsync daemon

  On the client, name the server, then list, push and pull:
    irsync server add myserver <server-id>
    irsync myserver:                            # the exports you may use
    irsync -av ~/Photos/ myserver:photos/       # push the contents of ~/Photos
    irsync -av myserver:photos/ ~/Photos/       # pull them back
    irsync -avn --delete ~/Photos/ myserver:photos/   # dry run, with deletions

  A trailing / on the source copies its contents, as in rsync.
  The book: https://irsync.org/book/";

/// The short help: the commands and a few examples, without the sync
/// options and the quick start of `--help`. A bare `irsync` prints it,
/// and so does an unknown first word.
const SHORT_TEMPLATE: &str = "{name} {version}\n{about-with-newline}\n\
                              {usage-heading} {usage}\n\nCommands:\n{subcommands}{after-help}";

/// The examples each command's help ends with. A command that needs more
/// words (`irsync server`, `irsync remote HOST export`) prints its short help,
/// these included (#519).
mod examples {
    pub const TOP: &str = "\
Examples:
  irsync -av ~/Photos/ myserver:photos/   # push the contents of ~/Photos
  irsync -av myserver:photos/ ~/Photos/   # pull them back
  irsync myserver:                        # the exports you may use
  irsync pair myserver                    # set a server up over ssh
  irsync id list                          # this machine's identities

A command alone, such as `irsync server`, shows its own help.
`irsync --help` shows every option and a quick start.";

    pub const SERVER: &str = "\
Examples:
  irsync server list
  irsync server add nas <server-id>       # the daemon line of `irsync id list` there
  irsync server add nas <server-id> --relay transfer
  irsync server rename nas backup
  irsync server remove backup";

    pub const CLIENT: &str = "\
Examples:
  irsync client list
  irsync client add laptop <client-id>    # the client line of `irsync id list` there
  irsync client set laptop all_exports=ro
  irsync client rename laptop old-laptop
  irsync client remove -f old-laptop      # with its grants";

    pub const EXPORT: &str = "\
Examples:
  irsync export list
  irsync export add photos:/srv/photos
  irsync export set photos read_only=true
  irsync export rename photos pictures
  irsync export remove pictures";

    pub const GRANT: &str = "\
Examples:
  irsync grant list
  irsync grant add photos laptop
  irsync grant add photos laptop --ro     # read-only
  irsync grant list laptop                # what laptop may reach
  irsync grant remove photos laptop";

    pub const ID: &str = "\
Examples:
  irsync id list                          # each identity and its EndpointId
  irsync id add                           # make the client's identity
  irsync id add daemon                    # make the daemon's
  irsync id set client ~/backup/irsync_key   # copy a saved key into place
  irsync id remove -f daemon";

    pub const CONFIG: &str = "\
Examples:
  irsync config list
  irsync config get daemon.listen
  irsync config set exports.photos.read_only true
  irsync config remove servers.old";

    pub const INDEX: &str = "\
Examples:
  irsync index ~/Photos
  irsync index -n ~/Photos                # count only
  irsync index --export photos            # as the daemon's account";

    pub const PAIR: &str = "\
Examples:
  irsync pair myserver
  irsync pair me@myserver --export photos=rw
  irsync pair myserver --no-service";

    pub const UPDATE: &str = "\
Examples:
  irsync update                           # this machine
  irsync update myserver                  # a server, over ssh
  irsync update --yes myserver            # without a question
  irsync update --beta                    # from a stable release to a beta";

    pub const REMOTE: &str = "\
Examples:
  irsync remote nas export list
  irsync remote nas export add photos:/srv/photos
  irsync remote nas grant add photos laptop
  irsync remote nas client list
  irsync remote nas show
  irsync remote nas index photos
  irsync remote nas folders '~/'
  irsync remote nas                 # a prompt for nas: begin ... commit";

    pub const REMOTE_EXPORT: &str = "\
Examples:
  irsync remote nas export list
  irsync remote nas export add 'photos:~/Photos'
  irsync remote nas export set photos read_only=true
  irsync remote nas export rename photos pictures
  irsync remote nas export remove pictures";

    pub const REMOTE_INVITE: &str = "\
Examples:
  irsync remote myserver invite add photos=rw
  irsync remote myserver invite add photos=ro music=ro --expires 1d
  irsync remote myserver invite list
  irsync remote myserver invite cancel 3
On the new device: irsync pair --code CODE";

    pub const REMOTE_GRANT: &str = "\
Examples:
  irsync remote nas grant list
  irsync remote nas grant add photos laptop --ro
  irsync remote nas grant remove photos laptop";

    pub const REMOTE_CLIENT: &str = "\
Examples:
  irsync remote nas client list
  irsync remote nas client add laptop <client-id>
  irsync remote nas client set laptop admin=ro
  irsync remote nas client remove laptop";

    pub const REMOTE_CONFIG: &str = "\
Examples:
  irsync remote nas config list
  irsync remote nas config get daemon.listen";
}

/// The short help of irsync itself.
fn short_top() -> clap::Command {
    Args::command_tree()
        .help_template(SHORT_TEMPLATE)
        .after_help(examples::TOP)
}

/// A bare `irsync`: the short help, exit 2, as clap prints a help for a
/// command that needs more.
fn top_help() -> clap::Error {
    short_top()
        .arg_required_else_help(true)
        .try_get_matches_from(["irsync"])
        .expect_err("no arguments: the help")
}

/// The short help of a command with no subcommands, such as `pair`: its
/// usage and examples, without the options.
const BARE_TEMPLATE: &str = "{name} {version}\n{about-with-newline}\n\
                             {usage-heading} {usage}{after-help}";

/// Where a short help points for the options it leaves out.
const BARE_HINT: &str = "With -h, the command shows all its options.";

/// The command at `path` (`["remote", "export"]`) typed without its
/// subcommand or its arguments: its short help, exit 2, as for a bare
/// `irsync`. It leaves the options out, the global ones included, and
/// says where to find them (#740).
fn bare_help(path: &[&str]) -> clap::Error {
    let mut c = Args::command_tree();
    c.build();
    let mut sub = &c;
    for name in path {
        sub = sub.find_subcommand(name).expect("a subcommand");
    }
    let bin = sub.get_bin_name().unwrap_or(sub.get_name()).to_string();
    let template = if sub.has_subcommands() {
        SHORT_TEMPLATE
    } else {
        BARE_TEMPLATE
    };
    let after = match sub.get_after_help() {
        Some(examples) => format!("{examples}\n\n{BARE_HINT}"),
        None => BARE_HINT.to_string(),
    };
    sub.clone()
        .help_template(template)
        .after_help(after)
        .arg_required_else_help(true)
        .try_get_matches_from([bin])
        .expect_err("no arguments: the help")
}

/// The commands a line names, in order (`irsync -v remote`: `["remote"]`),
/// for a line clap found to name a command without its arguments: the
/// words that are subcommands, with the flags and their values skipped.
fn named_commands(argv: &[OsString]) -> Vec<String> {
    let mut c = Args::command_tree();
    c.build();
    let mut cur = &c;
    let mut path = Vec::new();
    let mut words = argv.iter().skip(1).filter_map(|a| a.to_str());
    while let Some(word) = words.next() {
        let flag = if let Some(long) = word.strip_prefix("--") {
            (!long.contains('='))
                .then(|| cur.get_arguments().find(|a| a.get_long() == Some(long)))
                .flatten()
        } else if let Some(short) = word.strip_prefix('-') {
            let mut chars = short.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => cur.get_arguments().find(|a| a.get_short() == Some(ch)),
                _ => None,
            }
        } else if let Some(sub) = cur.find_subcommand(word) {
            path.push(sub.get_name().to_string());
            cur = sub;
            continue;
        } else {
            None
        };
        if flag.is_some_and(|a| a.get_action().takes_values()) {
            words.next();
        }
    }
    path
}

/// The command a line names but cannot run, for want of its subcommand.
fn bare_command(cmd: &Option<Command>) -> Option<&'static [&'static str]> {
    let path: &'static [&'static str] = match cmd.as_ref()? {
        Command::Server(ServerArgs { cmd: None }) => &["server"],
        Command::Client(ClientArgs { cmd: None }) => &["client"],
        Command::Export(ExportArgs { cmd: None }) => &["export"],
        Command::Grant(GrantArgs { cmd: None }) => &["grant"],
        Command::Id(IdArgs { cmd: None }) => &["id"],
        Command::Config(ConfigArgs { cmd: None }) => &["config"],
        Command::Remote(RemoteArgs { cmd: Some(r), .. }) => match r {
            RemoteCmd::Export(RemoteExportArgs { cmd: None }) => &["remote", "export"],
            RemoteCmd::Grant(GrantArgs { cmd: None }) => &["remote", "grant"],
            RemoteCmd::Client(ClientArgs { cmd: None }) => &["remote", "client"],
            RemoteCmd::Config(RemoteConfigArgs { cmd: None }) => &["remote", "config"],
            RemoteCmd::Invite(RemoteInviteArgs { cmd: None }) => &["remote", "invite"],
            _ => return None,
        },
        _ => return None,
    };
    Some(path)
}

/// A lone first word that is no command and no path: `irsync bogus` is a
/// mistyped command more likely than a sync missing its DEST.
fn unknown_command(word: &str) -> Option<clap::Error> {
    let wordlike = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    if !wordlike || Path::new(word).exists() {
        return None;
    }
    Some(clap::Error::raw(
        clap::error::ErrorKind::InvalidSubcommand,
        format!(
            "unrecognized command '{word}'\n\n{}",
            short_top().render_help()
        ),
    ))
}

impl Args {
    /// The command with the help template applied to the subcommands too,
    /// at every level (`irsync server add --help` included). On Windows
    /// usage names the program `irsync`, where clap would take
    /// `irsync.exe` from the first argument.
    fn command_tree() -> clap::Command {
        fn apply(c: clap::Command) -> clap::Command {
            c.help_template(HELP_TEMPLATE).mut_subcommands(apply)
        }
        let c = Args::command();
        // On Unix clap names the program as it was started (argv[0]'s file
        // name), as it always did.
        let c = if irsync_engine::platform::Platform::CURRENT
            == irsync_engine::platform::Platform::Windows
        {
            c.bin_name("irsync")
        } else {
            c
        };
        c.mut_subcommands(apply)
    }

    /// The commands and flags that are not hidden, for completion.
    pub(crate) fn visible_tree() -> clap::Command {
        without_hidden(&Args::command_tree())
    }

    /// Like `Parser::try_parse_from`, but also records the command-line order
    /// of the include/exclude options, which clap keeps per option.
    pub fn try_parse_from<I, T>(it: I) -> Result<Args, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let argv: Vec<OsString> =
            irsync_man::rewrite_args(it.into_iter().map(Into::into).collect());
        let m = match Args::command_tree().try_get_matches_from(&argv) {
            // A path came first, so the line is a sync, as it always was:
            // clap only took a later path for a command because a flag
            // (`h:photos/ -v gc`) ended the run of paths.
            Ok(m) if m.subcommand_name().is_some() && paths_given(&m) => sync_reading(&argv)?,
            Ok(m) => m,
            // The same when the would-be command fails to parse
            // (`h:photos/ -v host add`). A line that starts with a command
            // name after the flags (`-v gc host:path`) keeps its error.
            Err(e) => match sync_reading(&argv) {
                Ok(m) if paths_given(&m) && !names_a_command(&m) => m,
                // `-a server h:photos/` with a local `server`: say how to
                // copy it, not that `server` has no `h:photos/`.
                Ok(m) if let Some(conflict) = local_path_conflict(&m) => return Err(conflict),
                // `irsync pair` alone: the short help, as for a bare
                // `irsync server`, not clap's whole help.
                _ if e.kind()
                    == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand =>
                {
                    let path = named_commands(&argv);
                    if path.is_empty() {
                        return Err(e);
                    }
                    let path: Vec<&str> = path.iter().map(String::as_str).collect();
                    return Err(bare_help(&path));
                }
                _ => return Err(with_local_path_hint(e, &argv)),
            },
        };
        reject_sync_args_with_command(&m, &argv)?;
        let mut args = Args::from_arg_matches(&m)?;
        if let Some(path) = bare_command(&args.cmd) {
            return Err(bare_help(path));
        }
        args.cmd = match args.cmd.take() {
            None => {
                let mut s = std::mem::take(&mut args.sync);
                s.filters = ordered_filters(&m);
                Some(sync_or_list(s, &m)?)
            }
            Some(Command::Sync(mut s)) => {
                let sub = sub_matches(&m, "sync");
                s.filters = ordered_filters(sub);
                Some(sync_or_list(s, sub)?)
            }
            Some(Command::List(mut l)) => {
                l.filters = ordered_filters(sub_matches(&m, "list"));
                Some(Command::List(list_operand(l)?))
            }
            other => other,
        };
        Ok(args)
    }

    /// Every path option the user typed, as this system means it
    /// ([`irsync_engine::platform::local_path`]; on Unix each is kept as it is),
    /// for the command to keep and open: the binary calls it right after
    /// parsing (the parse itself keeps the text as typed). A relative
    /// `--partial-dir` is relative to the destination and stays so. The
    /// sync operands are strings until they are read as locations; a local
    /// one is made so where its session starts.
    pub fn local_paths(&mut self) {
        use irsync_engine::platform::local_path;
        let one = |p: &mut PathBuf| *p = local_path(p);
        let opt = |p: &mut Option<PathBuf>| {
            if let Some(p) = p {
                *p = local_path(p);
            }
        };
        let from_files = |filters: &mut Vec<FilterRule>| {
            for f in filters {
                match f {
                    FilterRule::IncludeFrom(p) | FilterRule::ExcludeFrom(p) => *p = local_path(p),
                    FilterRule::Include(_) | FilterRule::Exclude(_) => {}
                }
            }
        };
        opt(&mut self.files.config);
        opt(&mut self.files.passphrase_file);
        opt(&mut self.files.identity);
        let sync = |s: &mut SyncArgs| {
            // A rooted path without a drive (`\tmp`, Windows) is not
            // relative to the destination either (on Unix `has_root` is
            // `is_absolute`).
            if let Some(p) = s
                .partial_dir
                .as_mut()
                .filter(|p| p.is_absolute() || p.has_root())
            {
                *p = local_path(p);
            }
            from_files(&mut s.filters);
        };
        sync(&mut self.sync);
        match &mut self.cmd {
            Some(Command::Sync(s)) => sync(s),
            Some(Command::List(l)) => from_files(&mut l.filters),
            Some(Command::Index(ix)) => ix.targets.iter_mut().for_each(one),
            Some(Command::Id(IdArgs {
                cmd: Some(IdCmd::Generate { out, .. }),
                ..
            })) => opt(out),
            Some(Command::Id(IdArgs {
                cmd: Some(IdCmd::Set { key, .. }),
            })) => one(key),
            _ => {}
        }
    }

    /// The options of a `sync`, which every sync is by the time
    /// [`Args::try_parse_from`] returns.
    pub fn sync_args(&self) -> &SyncArgs {
        match &self.cmd {
            Some(Command::Sync(s)) => s,
            _ => panic!("sync_args: not a sync command"),
        }
    }

    pub fn parse() -> Args {
        let argv: Vec<OsString> = std::env::args_os().collect();
        Args::try_parse_from(argv.clone()).unwrap_or_else(|e| exit_with(e, &argv))
    }
}

/// Prints the error of a command line clap refused, and exits. A bare
/// `irsync`, with no arguments at all, prints its short help on stdout and
/// exits 0, as `cargo` does: winget's validation runs every program it
/// installs that way and wants 0 (#1140). Every other short help, such as
/// `irsync server` or `irsync -v` alone, is still a usage error: exit 2.
fn exit_with(e: clap::Error, argv: &[OsString]) -> ! {
    if argv.len() <= 1
        && e.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    {
        let _ = short_top().print_help();
        std::process::exit(0);
    }
    e.exit()
}

/// The paths of a sync were given on the command line.
fn paths_given(m: &clap::ArgMatches) -> bool {
    m.value_source("paths") == Some(clap::parser::ValueSource::CommandLine)
}

/// The line read as a sync, the way irsync read every line before the
/// global flags: once any argument is seen, no command is looked for.
fn sync_reading(argv: &[OsString]) -> Result<clap::ArgMatches, clap::Error> {
    Args::command_tree()
        .args_conflicts_with_subcommands(true)
        .try_get_matches_from(argv)
}

/// The first path of a sync reading is the name of a command, so the line
/// was meant as that command (`-v gc host:path`), not as a sync.
fn names_a_command(m: &clap::ArgMatches) -> bool {
    first_path_command(m).is_some()
}

/// The first path of a sync reading and the full name of the command it
/// names: `ls` and `list`.
fn first_path_command(m: &clap::ArgMatches) -> Option<(String, String)> {
    let first = m.get_many::<String>("paths")?.next()?;
    let cmd = Args::command()
        .get_subcommands()
        .find(|c| c.get_name() == first || c.get_all_aliases().any(|a| a == first))?
        .get_name()
        .to_string();
    Some((first.clone(), cmd))
}

/// The first sync option (not a path) set on the command line for which
/// `counts` holds, given its id: how it is typed, and whether a value
/// follows it.
fn sync_option(m: &clap::ArgMatches, counts: impl Fn(&str) -> bool) -> Option<(String, bool)> {
    let sync = SyncArgs::augment_args(clap::Command::new("sync"));
    let found = sync.get_arguments().find_map(|arg| {
        let id = arg.get_id().as_str();
        if m.value_source(id) != Some(clap::parser::ValueSource::CommandLine) || !counts(id) {
            return None;
        }
        let flag = match (arg.get_short(), arg.get_long()) {
            (Some(c), _) => format!("-{c}"),
            (None, Some(l)) => format!("--{l}"),
            // The paths.
            (None, None) => return None,
        };
        Some((flag, arg.get_action().takes_values()))
    });
    found
}

fn sync_option_conflict(flag: &str, cmd: &str, hint: &str) -> clap::Error {
    Args::command().error(
        clap::error::ErrorKind::ArgumentConflict,
        format!("{flag} is a sync option and cannot be used with '{cmd}'{hint}"),
    )
}

/// With a command, every sync argument set on the command line is an
/// error: clap no longer rejects it once `-v`/`-q` may come first.
fn reject_sync_args_with_command(
    m: &clap::ArgMatches,
    argv: &[OsString],
) -> Result<(), clap::Error> {
    let Some(cmd) = m.subcommand_name() else {
        return Ok(());
    };
    // Never the paths: a line with a path and a command is re-read as a
    // sync in `Args::try_parse_from` before this check.
    let Some((flag, _)) = sync_option(m, |_| true) else {
        return Ok(());
    };
    Err(sync_reading(argv)
        .ok()
        .and_then(|m| local_path_conflict(&m))
        .unwrap_or_else(|| sync_option_conflict(&flag, cmd, "")))
}

/// The error for a sync reading whose first path comes after a sync option
/// and names both a command and something in the current folder
/// (`-a ls nas:photos/` next to a file `ls`), with a hint at the form that
/// copies it (#793).
fn local_path_conflict(m: &clap::ArgMatches) -> Option<clap::Error> {
    let (word, cmd) = first_path_command(m)?;
    // An option after the word may be the command's own (`gc -n`).
    let at = m.index_of("paths")?;
    let (flag, value) = sync_option(m, |id| m.index_of(id).is_some_and(|i| i < at))?;
    // A symlink that leads nowhere can be copied too.
    Path::new(&word).symlink_metadata().ok()?;
    let value = if value { " ..." } else { "" };
    Some(sync_option_conflict(
        &flag,
        &cmd,
        &format!("\n{}", sync_first_hint(&format!("{flag}{value} "), &word)),
    ))
}

/// How to copy the local path `word`, which is named like a command;
/// `options` come before it, each with a space after it.
fn sync_first_hint(options: &str, word: &str) -> String {
    format!(
        "hint: to copy the local path '{word}', put sync first: irsync sync {options}{word} ..."
    )
}

/// `e`, the error of a command that failed to parse. When the line would
/// copy a local path named like that command (`server nas:photos/` next to
/// a folder `server`), its message also says how (#813).
fn with_local_path_hint(e: clap::Error, argv: &[OsString]) -> clap::Error {
    let Some(word) = copied_path_named_like_a_command(argv) else {
        return e;
    };
    let text = e.render().to_string();
    // The message, then clap's usage. Anything else is not such an error.
    match text
        .strip_prefix("error: ")
        .and_then(|t| t.split_once("\n\n"))
    {
        Some((message, usage)) => clap::Error::raw(
            e.kind(),
            format!("{message}\n{}\n\n{usage}", sync_first_hint("", &word)),
        ),
        None => e,
    }
}

/// The first path of the line with `sync` put first, when that line is a
/// push of local paths that are all here and the first is named like a
/// command. A mistyped command (`server lsit`) is no such push.
fn copied_path_named_like_a_command(argv: &[OsString]) -> Option<String> {
    let (program, rest) = argv.split_first()?;
    let line = [program.clone(), "sync".into()]
        .into_iter()
        .chain(rest.iter().cloned());
    let m = Args::command_tree().try_get_matches_from(line).ok()?;
    let sync = m.subcommand_matches("sync")?;
    let (word, _) = first_path_command(sync)?;
    let paths: Vec<&String> = sync.get_many("paths")?.collect();
    let locations: Vec<Location> = paths
        .iter()
        .map(|p| Location::parse(p).ok())
        .collect::<Option<_>>()?;
    let (dest, srcs) = locations.split_last()?;
    // The first path is local, so a valid pair is a push.
    validate(srcs, dest).ok()?;
    paths[..srcs.len()]
        .iter()
        .all(|p| {
            irsync_engine::platform::local_path(Path::new(p))
                .symlink_metadata()
                .is_ok()
        })
        .then_some(word)
}

fn sub_matches<'a>(m: &'a clap::ArgMatches, name: &str) -> &'a clap::ArgMatches {
    m.subcommand_matches(name)
        .expect("clap parsed this subcommand")
}

/// A sync with one remote operand is a listing (`irsync HOST:`, `irsync
/// HOST:PATH`), which takes the flags of `list` only; a lone local path
/// is a usage error. The operands of a sync are checked here, so that
/// every usage error exits 2. Read as any sync operand: on Windows
/// `irsync C:` is the drive, so a usage error.
fn sync_or_list(s: SyncArgs, m: &clap::ArgMatches) -> Result<Command, clap::Error> {
    // Nothing to sync: `irsync` alone, or with flags only.
    if s.paths.is_empty() {
        return Err(top_help());
    }
    let locations = s
        .paths
        .iter()
        .map(|p| Location::parse(p))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| usage_error(&e))?;
    if let [one] = locations.as_slice() {
        if !one.is_remote() {
            if let Some(e) = unknown_command(&s.paths[0]) {
                return Err(e);
            }
        }
        if one.is_remote() {
            reject_sync_only_args(m)?;
            let mut paths = s.paths;
            return Ok(Command::List(ListArgs {
                operand: paths.remove(0),
                recursive: s.recursive,
                conn: s.conn,
                filter_args: s.filter_args,
                filters: s.filters,
            }));
        }
    }
    let Some((dest, srcs)) = locations.split_last().filter(|(_, s)| !s.is_empty()) else {
        return Err(Args::command().error(
            clap::error::ErrorKind::MissingRequiredArgument,
            "the following required arguments were not provided:\n  <SRC>... <DEST>",
        ));
    };
    validate(srcs, dest).map_err(|e| usage_error(&e))?;
    Ok(Command::Sync(s))
}

/// A flag of a sync that a listing does not take, set on the command
/// line of `irsync HOST:[PATH]`, is an error, as it is for `irsync list`.
fn reject_sync_only_args(m: &clap::ArgMatches) -> Result<(), clap::Error> {
    let list = ListArgs::augment_args(clap::Command::new("list"));
    let sync = SyncArgs::augment_args(clap::Command::new("sync"));
    for arg in sync.get_arguments() {
        let id = arg.get_id();
        if list.get_arguments().any(|a| a.get_id() == id)
            || m.value_source(id.as_str()) != Some(clap::parser::ValueSource::CommandLine)
        {
            continue;
        }
        let flag = match (arg.get_short(), arg.get_long()) {
            (Some(c), _) => format!("-{c}"),
            (None, Some(l)) => format!("--{l}"),
            (None, None) => continue,
        };
        return Err(list_error(
            clap::error::ErrorKind::ArgumentConflict,
            &format!("{flag} is a sync option and cannot be used with a listing"),
        ));
    }
    Ok(())
}

/// A usage error of the operands, as clap reports its own: exit code 2.
fn usage_error(e: &UsageError) -> clap::Error {
    Args::command().error(clap::error::ErrorKind::ValueValidation, &e.0)
}

/// `list` takes one remote operand; a bare `HOST` means `HOST:`.
fn list_operand(mut l: ListArgs) -> Result<ListArgs, clap::Error> {
    let op = &mut l.operand;
    // `.` and `..` are paths, not hosts: no `:` for them.
    if !op.contains(':') && !op.contains('/') && op != "." && op != ".." {
        op.push(':');
    }
    let remote = Location::parse_listed(op)
        .map_err(|e| list_error(clap::error::ErrorKind::ValueValidation, &e.0))?
        .is_remote();
    if !remote {
        return Err(list_error(
            clap::error::ErrorKind::ValueValidation,
            "list takes one operand: HOST or HOST:PATH",
        ));
    }
    Ok(l)
}

/// A usage error that prints the usage of `list`, not of the top level.
fn list_error(kind: clap::error::ErrorKind, msg: &str) -> clap::Error {
    let mut c = Args::command_tree();
    c.build();
    c.find_subcommand_mut("list")
        .expect("list is a subcommand")
        .error(kind, msg)
}

fn ordered_filters(m: &clap::ArgMatches) -> Vec<FilterRule> {
    let mut v: Vec<(usize, FilterRule)> = Vec::new();
    let mut collect = |id: &str, mk: fn(String) -> FilterRule| {
        if let (Some(vals), Some(idx)) = (m.get_many::<String>(id), m.indices_of(id)) {
            v.extend(idx.zip(vals).map(|(i, s)| (i, mk(s.clone()))));
        }
    };
    collect("exclude", FilterRule::Exclude);
    collect("include", FilterRule::Include);
    collect("exclude_from", |s| FilterRule::ExcludeFrom(s.into()));
    collect("include_from", |s| FilterRule::IncludeFrom(s.into()));
    v.sort_by_key(|(i, _)| *i);
    v.into_iter().map(|(_, r)| r).collect()
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Copy files to or from a server (the rsync-style form, named).
    Sync(SyncArgs),
    /// List a server's exports, or the files a pull of HOST:PATH would fetch.
    #[command(visible_alias = "ls")]
    List(ListArgs),
    /// Run the daemon.
    ///
    /// Serves the exports in the config file to the clients they are granted to
    /// until interrupted, and prints its EndpointId at start. Logs go to
    /// stderr at warning level (-vv: info, -vvv: debug, -vvvv: trace, -q:
    /// errors only; RUST_LOG overrides).
    Daemon(DaemonArgs),
    /// The daemon as a Windows service: what the service `irsync setup`
    /// installs runs (ADR-0071). Started by Windows' service manager, never
    /// by hand; it stops when the service manager asks, not on console
    /// events. Takes the options of `daemon`. Windows only.
    #[command(hide = true)]
    ServiceDaemon(ServiceDaemonArgs),
    /// What `irsync setup` asks Windows to run with an admin's rights: the
    /// steps of the daemon's service that need one, read from `--plan`,
    /// with what happened written to `--result`. Windows only.
    #[command(hide = true)]
    ServiceAdmin {
        #[arg(long, value_name = "FILE")]
        plan: PathBuf,
        #[arg(long, value_name = "FILE")]
        result: PathBuf,
    },
    /// Run the panel: serve the page for managing this machine's
    /// daemon, until interrupted.
    ///
    /// `irsync setup --panel=yes` sets it up and runs it as a user
    /// service. While no password is set it prints the page's address, a
    /// one-time setup code and its certificate's fingerprint.
    Panel(PanelArgs),
    /// Run the daemon and the panel together, until interrupted: for a
    /// container, where no service manager runs them.
    ///
    /// Starts `irsync daemon` and `irsync panel` as two child
    /// processes and starts either again when it stops. Their output goes
    /// to this command's, each line marked `daemon:` or `panel:`.
    /// SIGTERM or Ctrl-C stops both. -v, -vv and -q pass on to both.
    Serve(ServeArgs),
    /// Check that the daemon and the panel of this machine are well: for
    /// a container's health check.
    ///
    /// Exits 0 when the daemon runs and takes connections, and the panel,
    /// where it is set up, answers; else 1, and says what is wrong.
    Health,
    /// Garbage-collect resume state.
    ///
    /// Removes abandoned partial files and dormant sessions older than 7
    /// days under every local root irsync has synced, the index entries of
    /// files that are gone, and index files an older irsync left; prints
    /// the paths removed and a count. A sync does the same for its own root
    /// at most daily. Exits 23 when something could not be read or
    /// removed.
    Gc {
        /// List what would be removed without removing anything.
        #[arg(short = 'n', long)]
        dry_run: bool,
    },
    /// Hash the files under local roots, or of the daemon's exports, into
    /// their index, so a destination irsync did not create contributes
    /// chunks and rename candidates from the first session on. Exits 23
    /// when a file could not be read or a directory could not be listed.
    #[command(after_help = examples::INDEX, arg_required_else_help = true)]
    Index(IndexArgs),
    /// Manage the servers this machine connects to (edits irsync.toml).
    #[command(after_help = examples::SERVER)]
    Server(ServerArgs),
    /// Manage the clients this machine's daemon lets in (edits irsync.toml).
    #[command(after_help = examples::CLIENT)]
    Client(ClientArgs),
    /// Manage exports (edits irsync.toml).
    #[command(after_help = examples::EXPORT)]
    Export(ExportArgs),
    /// Manage grants: who may use which export (edits irsync.toml).
    #[command(after_help = examples::GRANT)]
    Grant(GrantArgs),
    /// Manage this machine's identities: the client's and the daemon's.
    #[command(after_help = examples::ID)]
    Id(IdArgs),
    /// Read and edit any key of the config file by its dotted path, as
    /// `git config` does: `config get daemon.listen`, `config set
    /// exports.photos.read_only true`.
    #[command(after_help = examples::CONFIG)]
    Config(ConfigArgs),
    /// Set a server up over ssh: install irsync there, let this client in,
    /// start the daemon and save the server. Syncs then go over iroh; ssh is
    /// used only here.
    #[command(after_help = examples::PAIR, arg_required_else_help = true)]
    Pair(PairArgs),
    /// Set this machine up as a client, a daemon or both: make their keys,
    /// and run the daemon as a user service (systemd or launchd), or in
    /// the background. Asks what the flags leave open. Run it again after
    /// an upgrade: it keeps the roles and restarts the daemon on the new
    /// build.
    Setup(SetupArgs),
    /// Update irsync on this machine, or on a server over ssh, to the
    /// newest release on this irsync's channel (stable, beta or alpha), or
    /// to its own version when that is newer. Asks first, keeps the machine's roles and restarts its
    /// daemon on the new build.
    #[command(after_help = examples::UPDATE)]
    Update(UpdateArgs),
    /// Show the config files, identities, servers, clients and exports.
    Show(ShowArgs),
    /// Show the manual: irsync(1), or the page named, irsync.toml(5) or
    /// fileset(1). `--man`, `help --man` and `help --full` do the same.
    ///
    /// On Unix this runs man; `--html` opens the HTML copy instead. On
    /// Windows it opens the HTML copy in the default browser, and prints the
    /// page as text when there is no desktop to show it on (over SSH) or the
    /// output is not a terminal.
    Man(irsync_man::ManArgs),
    /// Manage a server from this machine: its exports, grants and
    /// clients. Needs `admin = "rw"` in this client's entry on the server
    /// (`admin = "ro"` for the listings). The server must be running.
    ///
    /// Each command changes or reads the server's config file at once, as the
    /// same command does on the server itself.
    ///
    /// With no COMMAND, opens a prompt for SERVER: type the commands one
    /// after another, and `begin` ... `commit` to apply several changes
    /// together, all or none. Lines can be piped in too.
    #[command(after_help = examples::REMOTE, arg_required_else_help = true)]
    Remote(RemoteArgs),
    /// Print a tab completion script for bash, zsh, fish or PowerShell.
    ///
    /// The installer writes it into the shell files it keeps in
    /// ~/.local/share/irsync/shell (on Windows, in the shell folder beside
    /// irsync.exe), which the shell's startup file loads. By hand, in bash:
    /// `source <(irsync completions bash)`.
    Completions {
        /// The shell the script is for.
        shell: CompletionShell,
    },
    /// What `pair` reads first on a server: this irsync's version, the
    /// protocols and pair command versions it speaks, and whether this
    /// machine has the daemon role, one `key=value` line each. Reads only.
    #[command(hide = true)]
    SshInfo,
    /// The server side of SSH onboarding, run by the client over ssh:
    /// gives the client `all_paths = "rw"` and reports the daemon that
    /// `irsync setup --daemon=yes` set up. Makes no key and starts nothing.
    #[command(hide = true)]
    SshSetup {
        /// The client's EndpointId.
        #[arg(long)]
        client: String,
        /// The client's host name, as hex digits of its UTF-8 bytes: the
        /// name this server knows the client by.
        #[arg(long)]
        client_name_hex: String,
        /// A client pairing a server it already has: do not add back an
        /// `all_paths` right the owner removed from a client this server still
        /// knows. A client it does not know is granted as on a first pairing.
        #[arg(long)]
        recheck: bool,
        /// Turn the daemon's DHT publishing off (`[daemon] dht`).
        #[arg(long)]
        no_dht: bool,
        /// Grant only what these flags say, never `all_paths`: the export
        /// (its name as hex digits of its UTF-8 bytes) with `=rw` or `=ro`.
        #[arg(long, value_name = "HEX=rw|ro")]
        export_hex: Vec<String>,
        /// Grant only what these flags say: `all_exports` at this level.
        #[arg(long, value_name = "rw|ro")]
        all_exports: Option<String>,
        /// Grant only what these flags say, and `admin = "rw"`.
        #[arg(long)]
        admin: bool,
    },
    /// Checks a minisign signature of FILE against the irsync release keys
    /// (or the keys given). Used by install.sh. Exit 0 is a good signature,
    /// 1 a bad, missing or untrusted one, 2 a usage error.
    #[command(hide = true)]
    VerifySignature {
        /// The signature file, FILE.minisig (Ed25519, the default) or
        /// FILE.minisig2 (post-quantum, minisign 2). Each is checked
        /// against the keys of its own kind.
        #[arg(long)]
        signature: Option<PathBuf>,
        /// A public key (the base64 line of a minisign .pub file). Can be
        /// repeated. Replaces the built-in release keys.
        #[arg(long = "public-key")]
        public_key: Vec<String>,
        /// The signature's trusted comment must be exactly this.
        #[arg(long)]
        trusted_comment: Option<String>,
        /// The file that was signed.
        file: PathBuf,
    },
}

#[derive(Debug, clap::Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub cmd: Option<ConfigCmd>,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCmd {
    /// Print a key: a bare scalar, one array element per line, or a
    /// table's keys as `key = value` lines. An unset settings key prints
    /// its default; a key with no value and no default exits 1.
    Get {
        /// A dotted path such as `daemon.listen` or `servers.home.relay`;
        /// quote a segment that has a dot: `exports."www.example.com".path`.
        key: String,
    },
    /// Set a key, in its type; for an array key every VALUE is one
    /// element (no VALUE: an empty array). Tables are created as needed;
    /// the edited file is validated before it is written.
    Set {
        key: String,
        #[arg(value_name = "VALUE")]
        values: Vec<String>,
    },
    /// Remove a key, or a whole table (`config remove servers.home`).
    #[command(visible_aliases = ["rm", "unset"])]
    Remove { key: String },
    /// Every key the file sets, as `dotted.key = value`, file order.
    #[command(visible_alias = "ls")]
    List,
}

#[derive(Debug, clap::Args)]
pub struct RemoteArgs {
    /// A server name from `irsync server list`, or its daemon's EndpointId.
    #[arg(value_name = "SERVER")]
    pub server: String,
    #[command(subcommand)]
    pub cmd: Option<RemoteCmd>,
}

#[derive(Debug, Subcommand)]
pub enum RemoteCmd {
    /// Manage the server's exports.
    #[command(after_help = examples::REMOTE_EXPORT)]
    Export(RemoteExportArgs),
    /// Manage the server's grants.
    #[command(after_help = examples::REMOTE_GRANT)]
    Grant(GrantArgs),
    /// Manage the clients the server lets in.
    #[command(after_help = examples::REMOTE_CLIENT)]
    Client(ClientArgs),
    /// Show the server's identity, clients and exports.
    Show,
    /// Read the server's config file.
    #[command(after_help = examples::REMOTE_CONFIG)]
    Config(RemoteConfigArgs),
    /// List the folders directly inside PATH on the server, those an
    /// export could use: only under `[daemon] browse_roots`. With no PATH,
    /// list the roots. Needs `admin = "rw"`.
    Folders {
        /// A path on the server: absolute, or starting with `~` (quote it).
        path: Option<String>,
    },
    /// Make, list and cancel invites: one-time codes that let a new
    /// device pair with `irsync pair --code`.
    #[command(after_help = examples::REMOTE_INVITE)]
    Invite(RemoteInviteArgs),
    /// Hash an export's files on the server into its index, and wait until
    /// done. With no name, show the indexing runs since the daemon started.
    Index {
        /// The export's name.
        #[arg(value_name = "EXPORT")]
        export: Option<String>,
    },
}

#[derive(Debug, clap::Args)]
pub struct RemoteInviteArgs {
    #[command(subcommand)]
    pub cmd: Option<RemoteInviteCmd>,
}

#[derive(Debug, Subcommand)]
pub enum RemoteInviteCmd {
    /// Make an invite that grants these exports, and print its code. The
    /// code is shown only now; it works once.
    Add {
        /// An export and the access the new device gets, such as
        /// `photos=rw`; repeat for more.
        #[arg(required = true, value_name = "EXPORT=rw|ro")]
        grants: Vec<String>,
        /// How long the code works, from 1m to 7d (such as 30m, 2h, 1d).
        #[arg(long, value_name = "DURATION", default_value = "1h")]
        expires: String,
    },
    /// The open invites: number, grants, who made each and when it ends.
    #[command(visible_alias = "ls")]
    List,
    /// Cancel an open invite by its number.
    #[command(visible_alias = "rm")]
    Cancel {
        /// The invite's number, from `invite list`.
        number: u64,
    },
}

#[derive(Debug, clap::Args)]
pub struct RemoteExportArgs {
    #[command(subcommand)]
    pub cmd: Option<RemoteExportCmd>,
}

#[derive(Debug, Subcommand)]
pub enum RemoteExportCmd {
    /// Export a directory of the server, or change the path of an export
    /// and turn the flags given on. Quote a path that starts with ~, so the
    /// shell leaves it for the server: `'photos:~/Photos'`.
    Add(RemoteExportAddArgs),
    /// Set an export's settings: read_only, index_at_start and fsync,
    /// each true or false.
    Set {
        /// The export's name.
        name: String,
        /// A setting and its value, such as `read_only=true`.
        #[arg(required = true, value_name = "KEY=VALUE")]
        settings: Vec<String>,
    },
    /// Rename an export. Its path, settings and grants stay; clients
    /// then name it by the new name in HOST:PATH.
    Rename {
        /// The current name.
        old: String,
        /// The new name.
        new: String,
    },
    /// Stop exporting a directory, with its grants.
    #[command(visible_alias = "rm")]
    Remove {
        /// The export's name.
        name: String,
    },
    /// List the exports with their paths, flags and grants.
    #[command(visible_alias = "ls")]
    List,
}

#[derive(Debug, clap::Args)]
pub struct RemoteConfigArgs {
    #[command(subcommand)]
    pub cmd: Option<RemoteConfigCmd>,
}

#[derive(Debug, Subcommand)]
pub enum RemoteConfigCmd {
    /// Print a key, as `irsync config get` does on the server.
    Get {
        /// A dotted path such as `daemon.listen`.
        key: String,
    },
    /// Every key the server's file sets, as `dotted.key = value`.
    #[command(visible_alias = "ls")]
    List,
}

#[derive(Debug, clap::Args)]
pub struct IdArgs {
    #[command(subcommand)]
    pub cmd: Option<IdCmd>,
}

#[derive(Debug, Subcommand)]
pub enum IdCmd {
    /// List the identities this machine has, one line each: `client`,
    /// `daemon` or `panel`, then its EndpointId. Makes none. -v adds the id in
    /// z-base-32, as the daemon's DNS record spells it.
    #[command(visible_alias = "ls")]
    List,
    /// Make an identity: a new Ed25519 key, and its public key as `.pub`
    /// beside it. Prints its line as `list` does. Refuses to replace an
    /// identity that exists unless --force is given.
    Add {
        /// `client` (the default), `daemon` or `panel`.
        #[arg(value_enum, default_value_t = IdName::Client)]
        name: IdName,
        /// Replace an existing key. The old key is gone for good: every
        /// grant made for it stops working.
        #[arg(short, long)]
        force: bool,
    },
    /// Copy an existing private key into place as identity NAME, replacing
    /// the one there: to move an identity from another machine or a
    /// backup. The file is copied as it is, encrypted or not.
    Set {
        /// `client`, `daemon` or `panel`.
        #[arg(value_enum)]
        name: IdName,
        /// The OpenSSH Ed25519 private key to copy.
        #[arg(value_name = "KEYFILE")]
        key: PathBuf,
    },
    /// Delete identity NAME: its private key and `.pub` file. Needs
    /// --force, as the key is gone for good.
    #[command(visible_alias = "rm")]
    Remove {
        /// `client`, `daemon` or `panel`.
        #[arg(value_enum)]
        name: IdName,
        /// Delete it: every grant made for it stops working.
        #[arg(short, long)]
        force: bool,
    },
    /// The older form of `list`: the public key line and EndpointId of the
    /// client (default), the daemon, or both, each under a `client:` or
    /// `daemon:` label. A missing identity is an error; none is made.
    #[command(hide = true)]
    Show {
        /// The daemon's identity instead of the client's.
        #[arg(long, conflicts_with = "all")]
        daemon: bool,
        /// Both identities.
        #[arg(short = 'a', long)]
        all: bool,
    },
    /// The older form of `add`: generate an Ed25519 identity and print its
    /// public key line and EndpointId. Refuses to overwrite an existing key
    /// or .pub file unless --force is given.
    #[command(hide = true)]
    Generate {
        /// The daemon's identity instead of the client's: at its
        /// configured path, or at --out.
        #[arg(long)]
        daemon: bool,
        /// Write the private key here instead of the configured path; the
        /// .pub file goes beside it.
        #[arg(long, value_name = "PATH")]
        out: Option<PathBuf>,
        /// Replace an existing key and .pub file. The old key is gone for
        /// good: every grant made for it stops working.
        #[arg(short, long)]
        force: bool,
    },
}

/// The identities a machine has. Only these two for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum IdName {
    /// The key this machine connects to servers with.
    Client,
    /// The key this machine's daemon serves with.
    Daemon,
    /// The key the panel manages this machine's daemon with
    /// (`irsync setup --panel=yes` makes it).
    Panel,
}

#[derive(Debug, clap::Args)]
pub struct ServerArgs {
    #[command(subcommand)]
    pub cmd: Option<ServerCmd>,
}

#[derive(Debug, Subcommand)]
pub enum ServerCmd {
    /// Add a server, or update the keys given for an existing one.
    Add(ServerAddArgs),
    /// Remove a server.
    #[command(visible_alias = "rm")]
    Remove {
        /// The server's name.
        name: String,
    },
    /// Rename a server.
    Rename {
        /// The current name.
        old: String,
        /// The new name.
        new: String,
    },
    /// List servers. -v adds each id in z-base-32, as the daemon's DNS
    /// record spells it.
    #[command(visible_alias = "ls")]
    List,
}

#[derive(Debug, clap::Args)]
pub struct ClientArgs {
    #[command(subcommand)]
    pub cmd: Option<ClientCmd>,
}

#[derive(Debug, Subcommand)]
pub enum ClientCmd {
    /// Add a client, or change the id of an existing one.
    Add {
        /// The name (no ':' or '/', not an EndpointId).
        name: String,
        /// The client's EndpointId (the `client` line of `irsync id list`
        /// on that machine).
        id: String,
    },
    /// Remove a client. Refused while grants name it.
    #[command(visible_alias = "rm")]
    Remove {
        /// The client's name.
        name: String,
        /// Also remove every grant that names the client.
        #[arg(short, long)]
        force: bool,
    },
    /// Rename a client, and every grant that names it.
    Rename {
        /// The current name.
        old: String,
        /// The new name.
        new: String,
    },
    /// Set a client's server-wide rights: all_exports, all_paths or admin,
    /// each rw, ro or none.
    Set {
        /// The client's name.
        name: String,
        /// A right and its value: `none` removes the right.
        #[arg(required = true, value_name = "KEY=VALUE")]
        settings: Vec<String>,
    },
    /// List clients, with their server-wide rights.
    #[command(visible_alias = "ls")]
    List,
}

#[derive(Debug, clap::Args)]
pub struct ExportArgs {
    #[command(subcommand)]
    pub cmd: Option<ExportCmd>,
}

#[derive(Debug, Subcommand)]
pub enum ExportCmd {
    /// Export a directory from this machine's daemon and print the
    /// daemon's id. For an existing name, change its path and turn the
    /// flags given on; its other settings and its grants stay.
    Add(ExportAddArgs),
    /// Set an export's settings: read_only, index_at_start and fsync,
    /// each true or false.
    Set {
        /// The export's name.
        name: String,
        /// A setting and its value, such as `read_only=true`.
        #[arg(required = true, value_name = "KEY=VALUE")]
        settings: Vec<String>,
    },
    /// Rename an export. Its path, settings and grants stay; clients
    /// then name it by the new name in HOST:PATH.
    Rename {
        /// The current name.
        old: String,
        /// The new name.
        new: String,
    },
    /// Stop exporting a directory, with its grants.
    #[command(visible_alias = "rm")]
    Remove {
        /// The export's name.
        name: String,
    },
    /// List the exports with their paths, flags and grants.
    #[command(visible_alias = "ls")]
    List,
}

#[derive(Debug, clap::Args)]
pub struct GrantArgs {
    #[command(subcommand)]
    pub cmd: Option<GrantCmd>,
}

#[derive(Debug, Subcommand)]
pub enum GrantCmd {
    /// Grant a client access to an export. For every export or any path,
    /// see `irsync client set`.
    Add {
        /// The export's name.
        export: String,
        /// A client name, an EndpointId, a public key line or a .pub file.
        who: String,
        /// Read-only access (default: read-write).
        #[arg(long)]
        ro: bool,
    },
    /// Remove grants: of one client or of every client, on one export or on
    /// every export's own list. Server-wide rights go with
    /// `irsync client set`.
    #[command(visible_alias = "rm")]
    Remove {
        /// The export's name, or `all` for every export's own list.
        export: String,
        /// A client name, an EndpointId, a public key line or a .pub file;
        /// or `all` for every client.
        who: String,
    },
    /// List grants: all of them, one export's, or what one client may reach.
    #[command(visible_alias = "ls")]
    List {
        /// An export's name (`all_exports`, `all_paths`, `admin`: the
        /// clients with that server-wide right), or a client (its name or
        /// its EndpointId); nothing lists every grant.
        target: Option<String>,
    },
}

#[derive(Debug, clap::Args)]
pub struct ServerAddArgs {
    /// The name (no ':' or '/', not an EndpointId).
    pub name: String,
    /// The server's EndpointId: its daemon, the id dialled.
    pub id: String,
    /// This server's relay: `connect` (n0's relays set up the connection;
    /// a sync runs only over a direct path), `transfer` (n0's relays may
    /// carry the sync too), `disabled` (direct connections only; the
    /// lookups stay on) or the URL of a relay of your own, where the client
    /// also looks for the daemon: with the same relay on both sides, no
    /// lookup is needed (default: `[defaults]`'s, else `connect`).
    #[arg(long, value_name = "connect|transfer|disabled|URL")]
    pub relay: Option<irsync_engine::config::settings::Relay>,
    /// Dial the server at this `ip:port`, `[ipv6]:port` or `host:port`
    /// directly, with relay and lookups off (repeatable; replaces the
    /// stored list).
    #[arg(long, value_name = "ADDR")]
    pub address: Vec<HostPort>,
    /// Data streams a push to this server sends on at once (default:
    /// `[defaults]`'s, else 256).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub parallel: Option<u32>,
    /// How long a sync with this server keeps redialling after a dropped
    /// connection: `<N>[s|m|h|d]`, e.g. `1h`; 0 gives up at once.
    #[arg(long, value_name = "DUR", value_parser = validate_duration)]
    pub reconnect: Option<String>,
    /// How often a sync retries this server when it has not answered yet,
    /// before giving up; 0 gives up on the first failure (default:
    /// `[defaults]`'s, else 4).
    #[arg(long, value_name = "N")]
    pub dial_retries: Option<u32>,
    /// Look this server up in the mainline DHT (default:
    /// `[defaults]`'s, else yes).
    #[arg(long, value_name = "yes|no", value_parser = parse_yes_no)]
    pub dht: Option<bool>,
    /// Look this server up through n0's DNS service (default:
    /// `[defaults]`'s, else yes).
    #[arg(long, value_name = "yes|no", value_parser = parse_yes_no)]
    pub dns: Option<bool>,
    /// Look this server up with mDNS on the local network (default:
    /// `[defaults]`'s, else yes).
    #[arg(long, value_name = "yes|no", value_parser = parse_yes_no)]
    pub mdns: Option<bool>,
    /// `require`: refuse this server when it does not offer the
    /// post-quantum hybrid key exchange (X25519MLKEM768); `prefer`: use it
    /// when offered (default: `[defaults]`'s, else prefer).
    #[arg(long, value_name = "prefer|require")]
    pub pq_key_exchange: Option<PqKeyExchange>,
}

/// Accepts a duration the config files accept; keeps the user's text.
fn validate_duration(s: &str) -> Result<String, String> {
    duration::parse(s)
        .map(|_| s.to_string())
        .map_err(|e| e.to_string())
}

/// Whether an rsync `--info` list (`flist0,progress2`) turns progress on.
fn info_asks_progress(spec: &str) -> bool {
    spec.split(',')
        .filter_map(|f| f.strip_prefix("progress"))
        .any(|level| level != "0")
}

/// What `show` prints, and how much of it is hidden.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct ShowArgs {
    /// Print a report of the whole install (for bug reports).
    #[arg(
        long,
        hide = true,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "human",
        value_name = "FORMAT"
    )]
    pub debug: Option<DebugFormat>,
    /// Hide names, paths, ids, host and user, so the output can be pasted
    /// into an issue (default: yes).
    #[arg(
        long,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "yes",
        value_parser = parse_yes_no,
        value_name = "yes|no"
    )]
    pub redacted: Option<bool>,
}

impl ShowArgs {
    /// Whether private details are hidden. The default is yes.
    pub fn redacted(&self) -> bool {
        self.redacted.unwrap_or(true)
    }
}

/// The form of the `show --debug` report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum DebugFormat {
    Human,
    Json,
}

fn parse_yes_no(s: &str) -> Result<bool, String> {
    match s.to_ascii_lowercase().as_str() {
        "yes" | "true" => Ok(true),
        "no" | "false" => Ok(false),
        _ => Err(format!("expected yes or no, got {s:?}")),
    }
}

/// How much any command says. Global: accepted before or after the command.
#[derive(Debug, Clone, Copy, Default, clap::Args)]
pub struct LogArgs {
    /// More output. -v: the command's own extra output (a sync lists each
    /// file transferred and ends with a transfer summary). -vv adds info
    /// logging (and a sync's summary per session), -vvv debug, -vvvv trace,
    /// -vvvvv trace plus every protocol message.
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub verbose: u8,
    /// Print errors only, and no summary or progress. Wins over -v.
    #[arg(short, long, global = true)]
    pub quiet: bool,
}

impl LogArgs {
    /// Whether a command prints its own extra output: `-v`, unless `-q`.
    pub fn extra(self) -> bool {
        self.verbose >= 1 && !self.quiet
    }
}

/// The files every command reads. Global: accepted before or after the
/// command.
#[derive(Debug, Clone, clap::Args)]
pub struct FilesArgs {
    /// The config file (default: irsync.toml in the config directory).
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// Read an identity's passphrase from the first line of this file (else
    /// IRSYNC_PASSPHRASE, else a prompt on a terminal). id add encrypts
    /// the new key with it.
    #[arg(long, global = true, value_name = "PATH")]
    pub passphrase_file: Option<PathBuf>,
    /// The client's private key, for every command that uses it: a sync,
    /// a listing, pair, remote, id and show (default: `[defaults]
    /// identity`; else on Unix id_ed25519 in the config directory, on
    /// Windows %USERPROFILE%\.irsync\id_ed25519). id add writes the new
    /// client key here; nothing else makes one.
    #[arg(long, global = true, value_name = "FILE")]
    pub identity: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct PairArgs {
    /// A server name, or an ssh destination (`[user@]host`). With --code:
    /// the name to save the server under (default: its host name).
    #[arg(value_name = "HOST", required_unless_present = "code")]
    pub host: Option<String>,
    /// Pair with an invite's code instead of over ssh: the code an admin
    /// of the server made (`irsync remote SERVER invite add`, or the web
    /// admin panel). It works once. Needs a client key (`irsync setup
    /// --client=yes`).
    #[arg(
        long,
        value_name = "CODE",
        conflicts_with_all = ["rsh", "no_ssh_install", "yes", "server_no_dht", "no_service", "export", "all_exports", "admin"]
    )]
    pub code: Option<String>,
    /// The remote shell for pairing (default: IRSYNC_RSH, else `ssh`);
    /// split on whitespace like rsync's `-e`.
    #[arg(long, value_name = "CMD")]
    pub rsh: Option<String>,
    /// Never install or upgrade irsync on the server: pair with the irsync
    /// already at `~/.local/bin/irsync` there, and stop if it is missing or
    /// cannot pair with this one. Default: `[defaults] ssh_install` in the
    /// config file, else install.
    #[arg(long)]
    pub no_ssh_install: bool,
    /// Agree to what pair would ask first: upgrading the irsync on the
    /// server or on this machine when the two cannot pair, and setting up
    /// a daemon on a server that has none. Without a terminal, and without
    /// --yes, pair does none of these and stops.
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Turn the server's DHT publishing off (`[daemon] dht =
    /// false`). Without it the server's setting is left alone.
    #[arg(long)]
    pub server_no_dht: bool,
    /// When pair sets up the daemon on the server, do not make it a systemd
    /// or launchd user service: start it in the background, until the
    /// server reboots. For a daemon you run your own way.
    #[arg(long)]
    pub no_service: bool,
    /// Give this client only the export NAME on the server, read-write or
    /// read-only; repeat for more. With it, or --all-exports or --admin,
    /// the client gets no `all_paths`, and `admin` only with
    /// --admin=true. The export must exist on the server.
    #[arg(long, value_name = "NAME=rw|ro")]
    pub export: Vec<String>,
    /// Give this client every export on the server (`all_exports`),
    /// read-write or read-only, and no `all_paths`.
    #[arg(long, value_name = "rw|ro", value_parser = ["rw", "ro"])]
    pub all_exports: Option<String>,
    /// With --export or --all-exports: give this client `admin = "rw"`
    /// too (off unless given). --admin=true alone: admin and no paths.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    pub admin: Option<bool>,
    /// How the check at the end reaches the daemon, as for a sync.
    #[command(flatten)]
    pub conn: ConnArgs,
}

/// `irsync update`.
#[derive(Debug, clap::Args)]
pub struct UpdateArgs {
    /// The server to update: a server name, or an ssh destination
    /// (`[user@]host`). Without it, this machine.
    #[arg(value_name = "HOST")]
    pub host: Option<String>,
    /// The remote shell (default: IRSYNC_RSH, else `ssh`); split on
    /// whitespace like rsync's `-e`.
    #[arg(long, value_name = "CMD", requires = "host")]
    pub rsh: Option<String>,
    /// Take the newest beta or stable release. Default: the channel of
    /// this irsync, so a beta follows betas without it.
    #[arg(long)]
    pub beta: bool,
    /// Take the newest release of any kind, alphas included.
    #[arg(long, conflicts_with = "beta")]
    pub alpha: bool,
    /// Update without asking. Without a terminal, and without --yes,
    /// update stops and changes nothing.
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Install even when irsync is up to date there, or newer (a
    /// downgrade), or when this irsync did not come from the install
    /// script. Still asks.
    #[arg(long, short = 'f')]
    pub force: bool,
}

#[derive(Debug, clap::Args)]
pub struct ExportAddArgs {
    /// `NAME:PATH`, or a directory named by its final component.
    pub target: String,
    /// Refuse pushes into the export from every client (`read_only`).
    #[arg(long)]
    pub read_only: bool,
    /// Hash the export's files into its index whenever the daemon starts,
    /// so files irsync did not place are reused from the first session on.
    #[arg(long)]
    pub index_at_start: bool,
    /// Flush each file pushed into the export to disk before it is put in
    /// place, whatever the client asks (`fsync`).
    #[arg(long)]
    pub fsync: bool,
}

/// `remote SERVER export add`: the flags the admin service carries.
#[derive(Debug, clap::Args)]
pub struct RemoteExportAddArgs {
    /// `NAME:PATH`; PATH absolute or starting with `~`.
    pub target: String,
    /// Refuse pushes into the export from every client (`read_only`).
    #[arg(long)]
    pub read_only: bool,
    /// Hash the export's files into its index whenever the daemon starts,
    /// so files irsync did not place are reused from the first session on.
    #[arg(long)]
    pub index_at_start: bool,
}

#[derive(Debug, clap::Args)]
#[command(group(
    clap::ArgGroup::new("what")
        .args(["targets", "exports"])
        .required(true)
        .multiple(true)
))]
pub struct IndexArgs {
    /// Walk and count what would be hashed; read nothing.
    #[arg(short = 'n', long)]
    pub dry_run: bool,
    /// Local roots to index.
    #[arg(value_name = "ROOT")]
    pub targets: Vec<PathBuf>,
    /// An export of this machine's daemon to index, by name; `all` for
    /// every export (repeatable). Run it as the daemon's account, with its
    /// --config, so that the rows go where the daemon reads them.
    #[arg(long = "export", value_name = "NAME")]
    pub exports: Vec<String>,
}

#[derive(Debug, Clone, clap::Args)]
pub struct DaemonArgs {
    /// Bind this socket (`ip:port`, `[ipv6]:port` or `host:port`; port 0 =
    /// pick one) instead of the config's `listen` list. Repeatable, at most
    /// one IPv4 and one IPv6.
    #[arg(long, value_name = "ADDR")]
    pub listen: Vec<HostPort>,
    /// Run even as root. The daemon has not had a security audit, and as
    /// root any client with write access can create setuid files and
    /// device nodes. The config key `daemon.allow_root` does the same.
    #[arg(long = "run-as-root-i-know-what-i-am-doing")]
    pub run_as_root: bool,
    /// Write the log to FILE instead of stderr, and keep it small: at 10 MiB
    /// (--log-size) FILE moves to FILE.1, replacing the one there, and a
    /// new FILE begins. `irsync setup` runs the daemon with it, except
    /// under systemd, whose journal keeps the log.
    #[arg(long, value_name = "FILE")]
    pub log_file: Option<PathBuf>,
    /// The size at which --log-file moves to FILE.1, such as 50MiB; at
    /// least 64KiB. Overrides `log_size` in the config's [daemon].
    #[arg(long, value_name = "SIZE", value_parser = parse_log_size)]
    pub log_size: Option<u64>,
}

/// `irsync service-daemon`: the options of `daemon`, and the user's own
/// folders, which a service's account does not have (ADR-0074).
#[derive(Debug, Clone, clap::Args)]
pub struct ServiceDaemonArgs {
    #[command(flatten)]
    pub daemon: DaemonArgs,
    /// The user's APPDATA: where the daemon's key is by default.
    #[arg(long, value_name = "DIR")]
    pub appdata: Option<PathBuf>,
    /// The user's LOCALAPPDATA: where the daemon's state is by default.
    #[arg(long, value_name = "DIR")]
    pub local_appdata: Option<PathBuf>,
}

/// `irsync panel`.
#[derive(Debug, clap::Args)]
pub struct PanelArgs {
    /// Serve the page on this address (`ip:port`, or a port on every
    /// address; port 0 = pick one) instead of `[panel] listen`.
    #[arg(long, value_name = "ADDR", value_parser = irsync_engine::config::settings::parse_web_listen)]
    pub listen: Option<std::net::SocketAddr>,
}

/// `irsync serve`.
#[derive(Debug, clap::Args)]
pub struct ServeArgs {
    /// First set up the daemon and the panel where they are not yet,
    /// as `irsync setup --daemon=yes --panel=yes` does, but start
    /// neither: this command runs them. Makes their keys on the first
    /// run; does nothing on the next.
    #[arg(long)]
    pub setup: bool,
    /// Serve the panel on this address (`ip:port`, or a port on every
    /// address) instead of `[panel] listen`: `irsync panel --listen`.
    #[arg(long, value_name = "ADDR", value_parser = irsync_engine::config::settings::parse_web_listen)]
    pub panel_listen: Option<std::net::SocketAddr>,
}

/// `irsync setup`.
#[derive(Debug, clap::Args)]
pub struct SetupArgs {
    /// Set this machine up as a client: make its key. Asked when not given
    /// (default yes).
    #[arg(long, value_parser = parse_yes_no, value_name = "yes|no")]
    pub client: Option<bool>,
    /// Run a daemon here, so others can sync with this machine: make its
    /// key and run it as a user service. `no` stops it and removes the
    /// service irsync wrote; the keys stay. Asked when not given.
    #[arg(long, value_parser = parse_yes_no, value_name = "yes|no")]
    pub daemon: Option<bool>,
    /// Set up the panel of this machine's daemon: make its key and let
    /// it manage the daemon (`[clients.panel]`, `admin = "rw"`).
    /// Needs the daemon here. `no` removes that entry and the key. Never
    /// asked; a machine that has it keeps it.
    #[arg(long, value_parser = parse_yes_no, value_name = "yes|no")]
    pub panel: Option<bool>,
    /// Forget the panel's password: its next start prints a new
    /// one-time code, and the panel asks for a new password. A running
    /// panel is restarted.
    #[arg(long)]
    pub reset_panel_password: bool,
    /// Ask nothing: the defaults for what the flags leave (a client, no
    /// daemon).
    #[arg(long)]
    pub yes: bool,
    /// Start the daemon in the background, not as a user service.
    #[arg(long)]
    pub no_service: bool,
    /// Windows: who the daemon's service runs as. `virtual` (the default):
    /// an account of its own, which needs no password and reads only the
    /// folders setup grants it. `user`: your own account, which reads
    /// what you can; setup asks for your password and gives it to
    /// Windows. A service set up before keeps its account unless this is
    /// given.
    #[arg(
        long,
        value_enum,
        value_name = "virtual|user",
        conflicts_with = "no_service"
    )]
    pub service_account: Option<ServiceAccountChoice>,
}

/// `irsync setup --service-account`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ServiceAccountChoice {
    Virtual,
    User,
}

/// rsync's rate syntax: a number, decimals allowed (`1.5M`), then an optional
/// unit. No unit means KiB. `K`/`M`/`G`/`T`/`P` and the `iB` forms (`KiB`)
/// are powers of 1024; the `B` forms (`KB`) are powers of 1000; `b` alone is
/// bytes. Returns bytes per second; 0 means no limit.
fn parse_bwlimit(s: &str) -> Result<u64, String> {
    let bad = || format!("invalid rate {s:?}");
    let lower = s.to_ascii_lowercase();
    let split = lower
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(lower.len());
    let (num, unit) = lower.split_at(split);
    let (int, frac) = num.split_once('.').unwrap_or((num, ""));
    if (int.is_empty() && frac.is_empty()) || frac.contains('.') {
        return Err(bad());
    }
    let mult = match unit {
        "" => 1024.0,
        "b" => 1.0,
        _ => {
            let (letter, rest) = unit.split_at(1);
            let base = match rest {
                "" | "ib" => 1024.0_f64,
                "b" => 1000.0,
                _ => return Err(bad()),
            };
            let exp = match letter {
                "k" => 1,
                "m" => 2,
                "g" => 3,
                "t" => 4,
                "p" => 5,
                _ => return Err(bad()),
            };
            base.powi(exp)
        }
    };
    let n: f64 = format!("{}.{}0", if int.is_empty() { "0" } else { int }, frac)
        .parse()
        .map_err(|_| bad())?;
    let bytes = (n * mult).floor();
    if !bytes.is_finite() || bytes >= u64::MAX as f64 {
        return Err(bad());
    }
    Ok(bytes as u64)
}

#[derive(Debug, Default, clap::Args)]
#[command(group(
    clap::ArgGroup::new("delete_when")
        .args(["delete_before", "delete_during", "delete_after"])
        .multiple(false)
))]
pub struct SyncArgs {
    /// Local paths or `HOST:PATH` (HOST: a server name or an EndpointId;
    /// PATH may start with an export name, a directory the daemon shares).
    /// Exactly one side is remote; several sources only when pushing. A
    /// trailing `/` copies a directory's contents, none the directory
    /// itself. A source may be one file: it goes into DEST if that is a
    /// directory, becomes DEST if that does not exist, and updates DEST if
    /// that is a file (DEST ending in `/` is always a directory).
    #[arg(value_name = "SRC... DEST")]
    pub paths: Vec<String>,

    #[command(flatten)]
    pub conn: ConnArgs,
    #[command(flatten)]
    pub filter_args: FilterArgs,

    /// Archive mode: -rlptgoD (symlinks, permissions, times, group, owner,
    /// devices and specials).
    #[arg(short, long)]
    pub archive: bool,
    /// Recurse into directories (implied by -a). Without it only the
    /// top-level entries are transferred and directories are skipped.
    #[arg(short = 'r', long = "recursive")]
    pub recursive: bool,
    /// Turn the recursion implied by -a off.
    #[arg(long = "no-recursive", alias = "no-r", conflicts_with = "recursive")]
    pub no_recursive: bool,
    /// Transfer directories without their contents (rsync's -d), where
    /// recursion is off.
    #[arg(short = 'd', long = "dirs")]
    pub dirs: bool,
    /// Copy symlinks as symlinks (without it they are skipped).
    #[arg(short = 'l', long = "links")]
    pub links: bool,
    /// Preserve permissions.
    #[arg(short = 'p', long = "perms")]
    pub perms: bool,
    /// Preserve modification times.
    #[arg(short = 't', long = "times")]
    pub times: bool,
    /// Preserve the group, where the receiving user may set it.
    #[arg(short = 'g', long = "group")]
    pub group: bool,
    /// Preserve the owner (only when the receiving side runs as root).
    #[arg(short = 'o', long = "owner")]
    pub owner: bool,
    /// Same as --devices --specials.
    #[arg(short = 'D')]
    pub devices_and_specials: bool,
    /// Preserve character and block device nodes.
    #[arg(long)]
    pub devices: bool,
    /// Preserve special files, that is FIFOs (sockets are never copied).
    #[arg(long)]
    pub specials: bool,
    /// Preserve hard links: files linked together in the source are linked
    /// together in the destination.
    #[arg(short = 'H', long = "hard-links")]
    pub hard_links: bool,
    /// Leave chunks that are all zeros as holes; without it only files that
    /// are sparse in the source are written sparse.
    #[arg(short = 'S', long = "sparse")]
    pub sparse: bool,
    /// Change nothing on either side; with -v or -i, list what would be
    /// done.
    #[arg(short = 'n', long)]
    pub dry_run: bool,
    /// Compare by content, not by size and time: every file on both sides
    /// is read, no cached hash is trusted, and the index is refreshed from
    /// what was read.
    #[arg(short, long)]
    pub checksum: bool,
    /// Skip files that are newer on the destination.
    #[arg(short, long = "update")]
    pub update: bool,
    /// Take two times as the same when their whole seconds differ by no
    /// more than NUM (1 for FAT). 0, the default, compares them as finely
    /// as both sides keep them; a negative NUM is taken as 0.
    #[arg(
        short = '@',
        long = "modify-window",
        value_name = "NUM",
        allow_negative_numbers = true
    )]
    pub modify_window: Option<i64>,
    /// Delete destination files that are gone from the source, after the
    /// transfer (same as --delete-after). Nothing is deleted without one
    /// of the --delete flags.
    #[arg(long)]
    pub delete: bool,
    /// Delete before the transfer starts.
    #[arg(long)]
    pub delete_before: bool,
    /// Delete each directory's extraneous entries as the run leaves that directory
    #[arg(long)]
    pub delete_during: bool,
    /// Delete after the transfer (what --delete does).
    #[arg(long)]
    pub delete_after: bool,
    /// Also delete destination files the filters exclude (implies --delete).
    #[arg(long)]
    pub delete_excluded: bool,
    /// Also delete the ._NAME files macOS makes on FAT and exFAT volumes to
    /// keep extended attributes in, though NAME is still there (implies
    /// --delete). Without it they stay as long as NAME does.
    #[arg(long)]
    pub delete_system_files: bool,
    /// Stop deleting after N files; exit code 25 when the cap stops a run.
    #[arg(long, value_name = "N")]
    pub max_delete: Option<u64>,
    /// Rate limit on file data, push or pull: KiB/s by default; suffixes
    /// K, M, G are 1024-based (also KiB), KB, MB, GB 1000-based, `b` bytes;
    /// decimals allowed (1.5M); 0 = unlimited.
    #[arg(long, value_name = "RATE", value_parser = parse_bwlimit)]
    pub bwlimit: Option<u64>,
    /// Compress file data on the wire (zstd), push or pull. Saves time on
    /// slow links; on a fast LAN it can cost more CPU than it saves.
    #[arg(short = 'z', long)]
    pub compress: bool,
    /// Apply owner and group ids as sent, instead of mapping the sender's
    /// user and group names to this side's ids (rsync's default).
    #[arg(long)]
    pub numeric_ids: bool,
    /// Keep the partial files of interrupted transfers under DIR (relative
    /// to the destination root, or absolute) instead of beside their
    /// files. On a push the daemon keeps them there; only a relative DIR
    /// inside the destination is allowed then.
    #[arg(long, value_name = "DIR")]
    pub partial_dir: Option<PathBuf>,
    /// Run the deletion pass even when a listing was cut short by I/O
    /// errors (by default it is skipped then).
    #[arg(long)]
    pub ignore_errors: bool,
    /// Print a block of transfer statistics at the end.
    #[arg(long)]
    pub stats: bool,
    /// Draw a live progress block while stdout is a terminal.
    #[arg(short = 'P', long)]
    pub progress: bool,
    /// rsync's output selection; only `progress1` or `progress2` is read,
    /// as --progress.
    #[arg(long, value_name = "SPEC")]
    pub info: Option<String>,
    /// Print rsync's per-file change summary (the itemize codes).
    #[arg(short = 'i', long)]
    pub itemize_changes: bool,
    /// Data streams a push sends on at once (default: `parallel` from the
    /// server entry or `[defaults]`, else 256).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    pub parallel: Option<u32>,
    /// How long to keep redialling after a dropped connection:
    /// `<N>[s|m|h|d]`; 0 gives up at once like rsync (default: `reconnect`
    /// from the server entry or `[defaults]`, else 24h). A server that
    /// has never answered gets only `--dial-retries` retries.
    #[arg(long, value_name = "DUR", value_parser = duration::parse)]
    pub reconnect: Option<Duration>,
    /// Start a fresh plan instead of resuming a dormant session (partial
    /// files are still picked up).
    #[arg(long)]
    pub no_resume: bool,
    /// Do not fill files from other files on the receiving side that hold
    /// the same content or parts of it: a moved or copied file is
    /// transferred again (a changed file still reuses its own old version).
    #[arg(long)]
    pub no_rename_detection: bool,
    /// Write a changed file into the destination itself instead of a
    /// `.part` renamed over it: no second copy on disk, but readers see a
    /// torn file during the transfer and a crash leaves a mixture.
    #[arg(long)]
    pub inplace: bool,
    /// Flush each received file to disk before it is renamed into place
    /// (rsync's --fsync). Without it, as in rsync, a power loss or kernel
    /// crash in the seconds after a sync can leave a file at its name with
    /// the right size and time but not its content.
    #[arg(long)]
    pub fsync: bool,
    /// Send each file from a reflink clone where the filesystem can make
    /// one, else hash it again before the receiver places it; at the end,
    /// re-check every listed file. This is meant to catch writers that
    /// change a file without updating its times (memory-mapped databases);
    /// only ZFS 2.4 clones have been shown to include such writes, and the
    /// second hash has not been tested against them.
    #[arg(long)]
    pub paranoid: bool,
    /// Extend a destination file that is shorter than the source by the
    /// source's tail, trusting what is already there; a destination that
    /// is not shorter is skipped (rsync's rule).
    #[arg(long, conflicts_with = "append_verify")]
    pub append: bool,
    /// Like --append, but the existing prefix is verified too (a delta
    /// transfer with --append's skip rule).
    #[arg(long)]
    pub append_verify: bool,
    // The help is `DEBUG_ADDR_HELP`: what ends the wait differs by platform.
    #[arg(long, value_name = "ADDR", value_parser = parse_debug_addr, help = DEBUG_ADDR_HELP)]
    pub debug_addr: Option<SocketAddr>,
    /// Close the debug port when the sync ends instead of waiting.
    #[arg(long, requires = "debug_addr")]
    pub debug_port_no_wait: bool,

    /// Include/exclude rules in command-line order (filled after parsing).
    #[arg(skip)]
    pub filters: Vec<FilterRule>,
}

/// How to reach the server: the flags a sync and a listing share.
#[derive(Debug, Default, Clone, clap::Args)]
pub struct ConnArgs {
    /// Drop a connection that moves no data and no control message for
    /// this long, and reconnect: `<N>[s|m|h|d]`, a bare number is seconds;
    /// 0 = never (default: `idle_timeout` from `[defaults]`, else 0).
    #[arg(long, value_name = "DUR", value_parser = duration::parse)]
    pub idle_timeout: Option<Duration>,
    /// How long a sync waits for a direct path before it gives up, when
    /// the relay is n0's (connect) or your own; default: `direct_timeout`
    /// from the server entry, else `[defaults]`, else 15s.
    #[arg(long, value_name = "DUR", value_parser = duration::parse)]
    pub direct_timeout: Option<Duration>,
    /// How often to retry a server that has not answered yet, with growing
    /// waits (1s, 2s, 4s, ...), before giving up; 0 gives up on the first
    /// failure (default: `dial_retries` from the server entry or
    /// `[defaults]`, else 4; 0 for a server `irsync pair` saved).
    #[arg(long, value_name = "N")]
    pub dial_retries: Option<u32>,
    /// The relay for this run: `connect` (n0's relays set up the
    /// connection; the sync runs only over a direct path), `transfer` (n0's
    /// relays may carry the sync too), `disabled` (direct connections only;
    /// the lookups stay on) or the URL of a relay of your own, where the
    /// client also looks for the daemon: with the same relay on both sides,
    /// no lookup is needed. Default: `relay` from the server entry, else
    /// `[defaults]`, else `connect`.
    #[arg(long, value_name = "connect|transfer|disabled|URL")]
    pub relay: Option<irsync_engine::config::settings::Relay>,
    /// `require`: refuse a daemon that does not offer the post-quantum
    /// hybrid key exchange (X25519MLKEM768), such as an irsync built without it.
    /// `prefer`: use it when offered. Default: `pq_key_exchange` from the
    /// server entry or `[defaults]`, else prefer.
    #[arg(long, value_name = "prefer|require")]
    pub pq_key_exchange: Option<PqKeyExchange>,
    /// Do not look the daemon up in the mainline DHT for this run (the
    /// key `dht`).
    #[arg(long)]
    pub no_dht: bool,
    /// Do not look the daemon up through n0's DNS service for this run
    /// (the key `dns`).
    #[arg(long)]
    pub no_dns: bool,
    /// Do not look the daemon up with mDNS on the local network for this
    /// run (the key `mdns`).
    #[arg(long)]
    pub no_mdns: bool,
    /// Dial the daemon at this `ip:port`, `[ipv6]:port` or `host:port`
    /// directly (repeatable). Turns relay, DNS, DHT, mDNS and the port
    /// mapper off; the daemon's EndpointId is still required.
    #[arg(long, value_name = "ADDR", conflicts_with = "relay")]
    pub address: Vec<HostPort>,
}

/// The include and exclude rules: the flags a sync and a listing share.
/// [`Args::try_parse_from`] puts them in command-line order in
/// `filters` of the sync or the listing.
#[derive(Debug, Default, Clone, clap::Args)]
pub struct FilterArgs {
    /// Exclude paths matching this rsync pattern (`*`, `**`, `?`, `[..]`; a
    /// leading `/` anchors it to the root, a trailing `/` matches
    /// directories only). Rules apply in command-line order; the first
    /// match wins.
    #[arg(long, value_name = "PATTERN", action = ArgAction::Append)]
    pub exclude: Vec<String>,
    /// Include paths matching this pattern even if a later --exclude would
    /// hide them.
    #[arg(long, value_name = "PATTERN", action = ArgAction::Append)]
    pub include: Vec<String>,
    /// Read exclude patterns from FILE, one per line (blank lines and lines
    /// starting with `#` or `;` are skipped).
    #[arg(long, value_name = "FILE", action = ArgAction::Append)]
    pub exclude_from: Vec<String>,
    /// Read include patterns from FILE, one per line, as --exclude-from.
    #[arg(long, value_name = "FILE", action = ArgAction::Append)]
    pub include_from: Vec<String>,
}

/// `irsync list`, and `irsync HOST:[PATH]`.
#[derive(Debug, Default, Clone, clap::Args)]
pub struct ListArgs {
    /// A server name or an EndpointId, with or without `:`, lists the
    /// exports this client may use; HOST:PATH lists the files a pull of it
    /// would fetch.
    #[arg(value_name = "HOST[:PATH]")]
    pub operand: String,
    /// List the whole tree under HOST:PATH, not only its top level.
    #[arg(short = 'r', long = "recursive")]
    pub recursive: bool,
    #[command(flatten)]
    pub conn: ConnArgs,
    #[command(flatten)]
    pub filter_args: FilterArgs,
    /// Include/exclude rules in command-line order (filled after parsing).
    #[arg(skip)]
    pub filters: Vec<FilterRule>,
}

impl ListArgs {
    /// The listing as a sync's arguments with `paths`: what a file
    /// listing, a dry-run pull, runs with.
    pub fn as_sync(&self, paths: Vec<String>) -> SyncArgs {
        SyncArgs {
            paths,
            conn: self.conn.clone(),
            filter_args: self.filter_args.clone(),
            recursive: self.recursive,
            filters: self.filters.clone(),
            ..SyncArgs::default()
        }
    }
}

impl SyncArgs {
    /// The sources, the destination and which way the data flows. Panics
    /// on operands [`Args::try_parse_from`] would have refused.
    pub fn operands(&self) -> Operands {
        let mut all: Vec<Location> = self
            .paths
            .iter()
            .map(|p| Location::parse(p).expect("operands are checked while parsing"))
            .collect();
        let dest = all.pop().expect("a sync has a destination");
        let direction = validate(&all, &dest).expect("operands are checked while parsing");
        Operands {
            srcs: all,
            dest,
            direction,
            typed_srcs: self.src().to_vec(),
            typed_dest: self.dest().unwrap_or_default().to_string(),
        }
    }

    /// All positionals but the last.
    pub fn src(&self) -> &[String] {
        self.paths.split_last().map_or(&[], |(_, s)| s)
    }

    pub fn dest(&self) -> Option<&str> {
        self.paths.last().map(String::as_str)
    }
}

/// How the command line fills in a [`SyncOptions`]. A trait, because
/// `SyncOptions` belongs below the CLI and cannot name `Args`.
pub trait FromArgs {
    /// The options of a sync, or of a listing as the dry-run pull it is.
    fn from_args(args: &Args) -> Self;

    /// The options of a command that dials a server but syncs nothing
    /// (`remote`): the defaults, with the global flags.
    fn for_command(args: &Args) -> Self;

    /// The options of `irsync pair`'s connection check: the defaults, with
    /// the global flags and the connection flags `conn` of `pair`.
    fn for_pair(args: &Args, conn: &ConnArgs) -> Self;
}

impl FromArgs for SyncOptions {
    fn from_args(args: &Args) -> Self {
        match &args.cmd {
            Some(Command::List(l)) => with(args, &l.as_sync(vec![l.operand.clone()])),
            _ => with(args, args.sync_args()),
        }
    }

    fn for_command(args: &Args) -> Self {
        with(args, &args.sync)
    }

    fn for_pair(args: &Args, conn: &ConnArgs) -> Self {
        SyncOptions {
            idle_timeout: conn.idle_timeout,
            direct_timeout: conn.direct_timeout,
            dial_retries: conn.dial_retries,
            relay: conn.relay.clone(),
            pq_key_exchange: conn.pq_key_exchange,
            no_dht: conn.no_dht,
            no_dns: conn.no_dns,
            no_mdns: conn.no_mdns,
            addresses: conn.address.clone(),
            ..Self::for_command(args)
        }
    }
}

/// The options of `args` with the sync flags `a`.
fn with(args: &Args, a: &SyncArgs) -> SyncOptions {
    let preserve = Preserve {
        recursive: (a.archive || a.recursive) && !a.no_recursive,
        dirs: a.dirs,
        links: a.archive || a.links,
        perms: a.archive || a.perms,
        times: a.archive || a.times,
        group: a.archive || a.group,
        owner: a.archive || a.owner,
        devices: a.archive || a.devices_and_specials || a.devices,
        specials: a.archive || a.devices_and_specials || a.specials,
        hard_links: a.hard_links,
        sparse: a.sparse,
    };
    let delete = if a.delete_before {
        DeleteMode::Before
    } else if a.delete_during {
        DeleteMode::During
    } else if a.delete_after || a.delete || a.delete_excluded || a.delete_system_files {
        DeleteMode::After
    } else {
        DeleteMode::Off
    };
    SyncOptions {
        preserve,
        delete,
        delete_excluded: a.delete_excluded,
        delete_system_files: a.delete_system_files,
        max_delete: a.max_delete,
        dry_run: a.dry_run,
        checksum: a.checksum,
        update_only: a.update,
        // rsync's -1 asks for nanoseconds, which is what 0 already does here.
        modify_window: a
            .modify_window
            .map_or(0, |n| u32::try_from(n.max(0)).unwrap_or(u32::MAX)),
        filters: a.filters.clone(),
        bwlimit: a.bwlimit.filter(|&b| b != 0),
        compress: a.compress,
        numeric_ids: a.numeric_ids,
        partial_dir: a.partial_dir.clone(),
        ignore_errors: a.ignore_errors,
        stats: a.stats,
        progress: a.progress || a.info.as_deref().is_some_and(info_asks_progress),
        itemize: a.itemize_changes,
        idle_timeout: a.conn.idle_timeout,
        direct_timeout: a.conn.direct_timeout,
        parallel: a.parallel,
        reconnect: a.reconnect,
        dial_retries: a.conn.dial_retries,
        relay: a.conn.relay.clone(),
        pq_key_exchange: a.conn.pq_key_exchange,
        no_dht: a.conn.no_dht,
        no_dns: a.conn.no_dns,
        no_mdns: a.conn.no_mdns,
        addresses: a.conn.address.clone(),
        config: args.files.config.clone(),
        state_dir: None,
        identity: args.files.identity.clone(),
        passphrase_file: args.files.passphrase_file.clone(),
        no_resume: a.no_resume,
        no_rename_detection: a.no_rename_detection,
        inplace: a.inplace,
        fsync: a.fsync,
        paranoid: a.paranoid,
        append: if a.append {
            Append::Append
        } else if a.append_verify {
            Append::Verify
        } else {
            Append::Off
        },
        debug_addr: a.debug_addr,
        debug_no_wait: a.debug_port_no_wait,
        verbose: args.log.verbose,
        quiet: args.log.quiet,
    }
}

/// A shell that `irsync completions` writes a script for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    #[value(name = "powershell")]
    PowerShell,
}

impl CompletionShell {
    /// The completion script: it asks `irsync --tab-complete` on each Tab.
    pub fn script(self) -> &'static str {
        match self {
            CompletionShell::Bash => include_str!("completions/irsync.bash"),
            CompletionShell::Zsh => include_str!("completions/irsync.zsh"),
            CompletionShell::Fish => include_str!("completions/irsync.fish"),
            CompletionShell::PowerShell => include_str!("completions/irsync.ps1"),
        }
    }
}

/// A copy of `c` without its hidden commands and flags, at every level, for
/// the completion scripts: clap_complete offers hidden ones too. It keeps
/// what completing needs: the name, the help line, the visible aliases, the
/// arguments and their groups. No other argument names a hidden one.
fn without_hidden(c: &clap::Command) -> clap::Command {
    let args: Vec<clap::Arg> = c
        .get_arguments()
        .filter(|a| !a.is_hide_set())
        .cloned()
        .collect();
    let kept = |id: &&clap::Id| args.iter().any(|a| a.get_id() == *id);
    // The group clap derives for each struct of flags names every flag in
    // it, hidden ones too.
    let groups = c.get_groups().map(|g| {
        clap::ArgGroup::new(g.get_id().clone())
            .args(g.get_args().filter(kept).cloned())
            .multiple(g.clone().is_multiple())
    });
    let mut out = clap::Command::new(c.get_name().to_string())
        .visible_aliases(
            c.get_visible_aliases()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
        .args(args.clone())
        .groups(groups.collect::<Vec<_>>())
        .disable_help_subcommand(c.is_disable_help_subcommand_set())
        .disable_help_flag(true)
        .disable_version_flag(true);
    if let Some(about) = c.get_about() {
        out = out.about(about.clone());
    }
    for sub in c.get_subcommands().filter(|s| !s.is_hide_set()) {
        out = out.subcommand(without_hidden(sub));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `list` is also `ls` and every `remove` also `rm`, shown in the
    /// help, at every level (#786).
    #[test]
    fn every_list_has_ls_and_every_remove_has_rm() {
        fn walk(c: &clap::Command, path: &str, seen: &mut usize) {
            for s in c.get_subcommands() {
                let path = format!("{path} {}", s.get_name());
                for (verb, alias) in [("list", "ls"), ("remove", "rm")] {
                    if s.get_name() == verb {
                        *seen += 1;
                        assert!(
                            s.get_visible_aliases().any(|a| a == alias),
                            "{path} lacks {alias}"
                        );
                    }
                }
                walk(s, &path, seen);
            }
        }
        let mut seen = 0;
        walk(&Args::command_tree(), "irsync", &mut seen);
        assert_eq!(
            seen, 21,
            "12 list and 9 remove; update when a noun is added"
        );
    }

    /// After `irsync sync` every command name and alias is a path, with or
    /// without options between, so a new command takes no name away from it
    /// (#793).
    #[test]
    fn sync_reads_every_command_name_as_a_path() {
        fn names(c: &clap::Command, into: &mut std::collections::BTreeSet<String>) {
            for s in c.get_subcommands() {
                into.insert(s.get_name().to_string());
                into.extend(s.get_all_aliases().map(String::from));
                names(s, into);
            }
        }
        let mut tree = Args::command_tree();
        // Adds clap's own `help`.
        tree.build();
        let mut all = std::collections::BTreeSet::new();
        names(&tree, &mut all);
        for known in ["sync", "list", "ls", "server", "ssh-setup", "unset"] {
            assert!(all.contains(known), "{known} is missing from {all:?}");
        }
        for name in &all {
            for (line, paths) in [
                (vec!["sync", name, "h:m/"], [name, "h:m/"]),
                (vec!["sync", "-a", name, "h:m/"], [name, "h:m/"]),
                (vec!["sync", "-a", "h:m/", name], ["h:m/", name]),
            ] {
                let args = Args::try_parse_from(["irsync"].iter().chain(&line))
                    .unwrap_or_else(|e| panic!("{line:?}: {e}"));
                match &args.cmd {
                    Some(Command::Sync(s)) => assert_eq!(s.paths, paths, "{line:?}"),
                    c => panic!("{line:?} is not a sync: {c:?}"),
                }
            }
        }
    }
}
