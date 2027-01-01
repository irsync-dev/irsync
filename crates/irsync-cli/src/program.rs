//! The `irsync` command: reads the command line and runs it. The
//! binary's `main.rs` only calls [`main`], so one binary that holds
//! several programs (#361) can call it too.

use crate::cli::FromArgs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::cli::progress::render::Geometry;
use crate::cli::progress::screen::{LogWriter, Screen, WriterTerm};
use crate::cli::progress::Reporter;
use crate::cli::{
    Args, ClientArgs, ClientCmd, Command, CompletionShell, ConfigArgs, ConfigCmd, DaemonArgs,
    ExportArgs, ExportCmd, FilesArgs, GrantArgs, GrantCmd, IdArgs, IdCmd, IdName, IndexArgs,
    LogArgs, PairArgs, RemoteArgs, ServerAddArgs, ServerArgs, ServerCmd,
};
use crate::ssh::onboard::SetupFlags;
use anyhow::{bail, Context};
use irsync_daemon::manage;
use irsync_engine::build_info::BuildInfo;
use irsync_engine::config::clients::Clients;
use irsync_engine::config::dial::{Dial, DialFlags};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::Paths;
use irsync_engine::config::settings::Settings;
use irsync_engine::fs::paths::{escape_os_path, escape_path, escape_text};
use irsync_engine::identity::{load_existing, parse_endpoint_id, IdentityError, PassphraseSource};
use irsync_engine::index::Index;
use irsync_engine::location::Location;
use irsync_engine::options::{Direction, SyncOptions};
use irsync_engine::platform::Platform;
use irsync_engine::session::{EventBus, Outcome, Party, HASH_WORKERS};
use irsync_engine::side::Side;
use irsync_proto::v1::export_entry;
use irsync_telemetry_sinks::init::trace_files_from_env;
use irsync_telemetry_sinks::{self as telemetry, LogStyle, OtlpConfig, Telemetry, TelemetryConfig};

mod health;
mod remote;
mod show;

/// A line on stderr that says what a command did; nothing with `-q`.
/// Errors do not go through here: they print anyway.
macro_rules! say {
    ($log:expr, $($arg:tt)*) => {
        if !$log.quiet {
            eprintln!($($arg)*);
        }
    };
}

/// A confirmation on stdout, such as `server add`'s `NAME: ID`; nothing
/// with `-q`. What a command is run for (a list, an id) is not one.
macro_rules! say_out {
    ($log:expr, $($arg:tt)*) => {
        if !$log.quiet {
            println!($($arg)*);
        }
    };
}

// After the macros above, which it uses.
mod serve;
mod setup;
mod update;

pub fn main() {
    // A Tab in the user's shell, before anything is parsed or set up.
    let mut words = std::env::args_os().skip(1);
    if words.next().is_some_and(|w| w == crate::complete::FLAG) {
        std::process::exit(crate::complete::run(words.collect()));
    }
    let mut args = Args::parse();
    args.local_paths();
    // The receiver holds a descriptor per file in flight; see
    // `platform::raise_handle_limit`.
    let _ = irsync_engine::platform::raise_handle_limit();
    // Short sleeps for the QUIC pacer; see `platform::raise_timer_resolution`.
    irsync_engine::platform::raise_timer_resolution();
    // Read the umask now, while this is the only thread.
    let _ = irsync_engine::fs::meta::default_file_mode();
    let (log, files) = (args.log, &args.files);
    if !matches!(
        args.cmd,
        Some(Command::Sync(_) | Command::List(_) | Command::Daemon(_) | Command::ServiceDaemon(_))
    ) {
        init_command_logging(log);
    }
    match &args.cmd {
        Some(Command::Sync(_)) => {
            let opts = SyncOptions::from_args(&args);
            exit_after_capture(run_sync(&args, &opts));
        }
        Some(Command::List(_)) => {
            let opts = SyncOptions::from_args(&args);
            exit_after_capture(run_list(args, &opts));
        }
        Some(Command::Daemon(d)) => exit_after_capture(run_daemon(d, log, files)),
        Some(Command::ServiceDaemon(d)) => {
            // The service manager keeps this thread; the daemon, with its
            // runtime, runs on the thread it calls back on.
            // The user's folders, not the service account's (ADR-0074): set
            // while this is the only thread.
            if let Some(dir) = &d.appdata {
                std::env::set_var("APPDATA", dir);
            }
            if let Some(dir) = &d.local_appdata {
                std::env::set_var("LOCALAPPDATA", dir);
            }
            let (d, files) = (d.daemon.clone(), files.clone());
            let run = move || run_daemon(&d, log, &files);
            match irsync_engine::platform::service::run_service(run) {
                Ok(code) => exit_after_capture(code),
                Err(e) => {
                    eprintln!("irsync service-daemon: {e:#}");
                    std::process::exit(2)
                }
            }
        }
        Some(Command::ServiceAdmin { plan, result }) => {
            std::process::exit(crate::service::scm::admin::run_files(plan, result))
        }
        Some(Command::Panel(w)) => std::process::exit(run_panel(w, files)),
        Some(Command::Serve(s)) => std::process::exit(serve::run(s, log, files)),
        Some(Command::Health) => std::process::exit(health::run(log, files)),
        Some(Command::Gc { dry_run }) => std::process::exit(run_gc(*dry_run, log, files)),
        Some(Command::Index(ix)) => std::process::exit(run_index(ix, log, files)),
        Some(Command::Server(s)) => std::process::exit(run_server(s, log, files)),
        Some(Command::Client(c)) => std::process::exit(run_client(c, log, files)),
        Some(Command::Export(e)) => std::process::exit(run_export(e, log, files)),
        Some(Command::Grant(g)) => std::process::exit(run_grant(g, log, files)),
        Some(Command::Id(i)) => std::process::exit(run_id(i, log, files)),
        Some(Command::Config(c)) => std::process::exit(run_config(c, log, files)),
        Some(Command::Pair(a)) => {
            let opts = SyncOptions::for_pair(&args, &a.conn);
            if let Some(code) = &a.code {
                std::process::exit(run_pair_code(a, code, &opts, log, files))
            }
            refuse_unless(Platform::CURRENT.onboards_over_ssh(), "ssh onboarding");
            std::process::exit(run_pair(a, &opts, log, files))
        }
        Some(Command::Show(s)) => std::process::exit(show::run(s, log, files)),
        Some(Command::Setup(a)) => std::process::exit(setup::run(a, log, files)),
        Some(Command::Update(a)) => {
            if a.host.is_some() {
                refuse_unless(
                    Platform::CURRENT.onboards_over_ssh(),
                    "updating a server over ssh",
                );
            }
            std::process::exit(update::run(a, log, files))
        }
        Some(Command::Man(m)) => {
            std::process::exit(irsync_man::run(m, irsync_man::Page::Irsync, "irsync"))
        }
        Some(Command::Remote(r)) => {
            let opts = SyncOptions::for_command(&args);
            exit_after_capture(run_remote(r, &opts));
        }
        Some(Command::Completions { shell }) => std::process::exit(run_completions(*shell)),
        Some(Command::SshInfo) => std::process::exit(setup::run_ssh_info(files)),
        Some(Command::SshSetup {
            client,
            client_name_hex,
            recheck,
            no_dht,
            export_hex,
            all_exports,
            admin,
        }) => {
            refuse_unless(Platform::CURRENT.onboards_over_ssh(), "ssh setup");
            std::process::exit(run_ssh_setup(
                client,
                client_name_hex,
                *recheck,
                *no_dht,
                (export_hex, all_exports.as_deref(), *admin),
                files,
            ))
        }
        Some(Command::VerifySignature {
            signature,
            public_key,
            trusted_comment,
            file,
        }) => std::process::exit(run_verify_signature(
            file,
            signature.as_deref(),
            public_key,
            trusted_comment.as_deref(),
        )),
        None => unreachable!("try_parse_from always sets a command"),
    }
}

/// Exits 2 (a usage error), before anything is read or written, saying
/// that `what` is not on this platform yet, unless `available`.
fn refuse_unless(available: bool, what: &str) {
    if !available {
        eprintln!("irsync: {}", not_available(Platform::CURRENT, what));
        std::process::exit(2);
    }
}

/// The refusal for a feature `what` that `platform` does not have yet,
/// naming the platform the check was made for.
fn not_available(platform: Platform, what: &str) -> String {
    format!("{what} is not available on {} yet", platform.name())
}

/// Exits with `code` once the protocol capture, if one is open, is on disk.
/// The daemon gets here after SIGTERM or SIGINT too.
fn exit_after_capture(code: i32) -> ! {
    irsync_engine::net::tap::drain_capture(std::time::Duration::from_secs(2));
    std::process::exit(code)
}

/// Logging for every command but a sync and the daemon, which set up
/// their own: `-v` alone is still warnings, as for a sync.
fn init_command_logging(log: LogArgs) {
    init_logging(log.verbose.saturating_sub(1), log.quiet, LogWriter::new());
}

/// The log filter for `-q` and `-v` on both sides, unless `RUST_LOG` is set.
/// Callers pass the `-v` count minus one: `-v` alone is still warnings.
fn log_default(verbose: u8, quiet: bool) -> &'static str {
    match (quiet, verbose) {
        (true, _) => "error",
        (false, 0) => "warn",
        (false, 1) => "warn,irsync=info",
        (false, 2) => "info,irsync=debug",
        (false, 3) => "debug,irsync=trace,irsync::wire=off",
        // `-vvvvv`: every protocol message too.
        _ => "debug,irsync=trace",
    }
}

/// How the client's log lines look, for the same arguments as
/// [`log_default`]: while they are warnings and errors alone, like irsync's
/// own `irsync: warning:` lines, whichever library logs them (#385).
fn log_style(verbose: u8, quiet: bool) -> LogStyle {
    if quiet || verbose == 0 {
        LogStyle::Plain
    } else {
        LogStyle::Full
    }
}

/// Logging alone, for the commands without telemetry.
fn init_logging(verbose: u8, quiet: bool, writer: LogWriter) {
    let cfg = TelemetryConfig::logs_only(
        Side::Client,
        log_default(verbose, quiet),
        log_style(verbose, quiet),
    );
    init_telemetry(cfg, writer);
}

/// Installs the subscriber and recorder for `cfg` (see [`telemetry::init`]).
fn init_telemetry<W>(cfg: TelemetryConfig, writer: W) -> Telemetry
where
    W: for<'a> tracing_subscriber::fmt::MakeWriter<'a> + Send + Sync + 'static,
{
    let t = telemetry::init(cfg, writer);
    BuildInfo::current().log_startup();
    t
}

/// The settings for telemetry, read before anything else: a broken config
/// gives the defaults here and fails later where it is used. A config file
/// that is open to other users is the one error returned: nothing may
/// happen before it is refused.
fn early_settings(
    config: Option<&std::path::Path>,
) -> Result<Settings, irsync_engine::config::ConfigError> {
    match Config::load(&Paths::resolve(config)) {
        Ok(c) => Ok(c.settings),
        Err(e @ irsync_engine::config::ConfigError::TooOpen { .. }) => Err(e),
        Err(_) => Ok(Settings::default()),
    }
}

/// Exit codes: 0 ok, 1 configuration or connection errors, 23 partial
/// transfer, 24 some source files vanished (`--paranoid`), 25 deletions
/// stopped at `--max-delete` (23, 24 and 25 as in rsync; a bad command
/// line, operands included, has already exited 2).
fn run_sync(args: &Args, opts: &SyncOptions) -> i32 {
    run_sync_or_listing(args, opts, false)
}

/// A sync, or with `listing` a file listing: the dry-run pull of
/// [`run_list`], which prints each entry once, a directory with a
/// trailing `/`, and no trailer.
fn run_sync_or_listing(args: &Args, opts: &SyncOptions, listing: bool) -> i32 {
    let settings = match early_settings(opts.config.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("irsync: {e}");
            return 1;
        }
    };
    irsync_engine::fs::opens::set_concurrent_opens(settings.concurrent_opens);
    let log = LogWriter::new();
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("irsync: {e}");
            return 1;
        }
    };
    let mut telemetry = {
        let _rt = rt.enter();
        init_telemetry(
            TelemetryConfig {
                side: Side::Client,
                // `-v` lists files; logging starts at `-vv`.
                log_default: log_default(opts.verbose.saturating_sub(1), opts.quiet).to_string(),
                log_style: log_style(opts.verbose.saturating_sub(1), opts.quiet),
                summary: opts.verbose >= 2 && !opts.quiet,
                debug_addr: opts.debug_addr,
                otlp: OtlpConfig::resolve(&settings.telemetry),
                trace_files: trace_files_from_env(),
            },
            log.clone(),
        )
    };
    let mut debug_port = None;
    let (result, reporter, elapsed) = rt.block_on(async {
        match telemetry.start().await {
            Ok(bound) => debug_port = bound,
            Err(e) => {
                if let Some(a) = opts.debug_addr {
                    eprintln!("irsync: debug port {a}: {e}");
                }
            }
        }
        let bus = EventBus::default();
        // The live block only with `--progress`, on a terminal (`TERM=dumb`
        // is not one), and never with `-q`. Without it the reporter still
        // runs: it prints failures on stderr as they happen.
        let tty = opts.progress
            && !opts.quiet
            && std::io::stdout().is_terminal()
            && std::env::var("TERM").map_or(true, |t| t != "dumb");
        let task = {
            let screen = if tty {
                Screen::tty(
                    Box::new(WriterTerm::new(Box::new(std::io::stdout()), || {
                        console::Term::stdout().size()
                    })),
                    Geometry::detect,
                )
            } else {
                Screen::plain(Box::new(std::io::stdout()))
            };
            // With a block, log lines print above it.
            log.attach(screen.multi());
            let ops = args.sync_args().operands();
            let source = match ops.direction {
                Direction::DaemonSends => Party::Peer,
                Direction::ClientSends => Party::Local,
            };
            let remote = match ops.direction {
                Direction::ClientSends => Some(&ops.dest),
                Direction::DaemonSends => ops.srcs.first(),
            };
            let server = match remote {
                Some(Location::Remote { host, .. }) => host.clone(),
                _ => "the server".to_string(),
            };
            let r =
                Reporter::with_screen(screen, opts.verbose, opts.stats, opts.itemize, opts.dry_run)
                    .with_quiet(opts.quiet)
                    .with_delete_mode(opts.delete)
                    .with_source(source)
                    .with_server_name(server)
                    .with_listing(listing);
            tokio::spawn(r.run(bus.subscribe(), None))
        };
        let start = Instant::now();
        // The sync runs as a task of its own, on the runtime's workers. Run
        // here, inside `block_on`, every wake-up of it would wake the main
        // thread and hand its work over to a worker: on a push of many
        // small files, a fifth of the client's thread switches (#384).
        let sync = {
            let operands = args.sync_args().operands();
            let (opts, bus, log) = (opts.clone(), bus.clone(), log.clone());
            tokio::spawn(async move {
                irsync_client::sync(&operands, &opts, &bus, &|line| log.eprintln(line)).await
            })
        };
        let result = match sync.await {
            Ok(r) => r,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        };
        // Every session has dropped its sender clone: the reporter drains and stops.
        drop(bus);
        let reporter = task.await.ok();
        let elapsed = start.elapsed();
        (result, reporter, elapsed)
    });
    // The block goes before anything is printed on stderr: indicatif leaves
    // the cursor at the end of its last line, so a line printed under a live
    // block lands on it and the next repaint (or the final clear) erases it.
    let mut reporter = reporter;
    if let Some(r) = &mut reporter {
        r.clear();
    }
    let code = match result {
        Ok(irsync_client::Totals {
            outcome,
            sessions,
            failed,
        }) => {
            irsync_engine::file_report::record_outcome(&outcome);
            for path in &outcome.vanished {
                eprintln!(
                    "irsync: {}: vanished during the sync",
                    escape_path(path.as_bytes())
                );
            }
            if outcome.vanished_omitted > 0 {
                eprintln!(
                    "irsync: and {} more files vanished during the sync",
                    outcome.vanished_omitted
                );
            }
            // What a session warned about without failing it, from either
            // side; a warning, so `-q` leaves it out.
            if !opts.quiet {
                for w in &outcome.warnings {
                    eprintln!("irsync: warning: {}", escape_text(w));
                }
            }
            // Those the reporter printed as they happened are not repeated.
            for (path, msg) in &outcome.errors {
                if !reporter.as_mut().is_some_and(|r| r.take_shown(path, msg)) {
                    eprintln!("{}", crate::cli::progress::error_line(path, msg));
                }
            }
            if outcome.max_delete_reached {
                eprintln!("irsync: deletions stopped due to the --max-delete limit");
            }
            if let Some(mut r) = reporter {
                r.finish(&outcome, elapsed);
            }
            combine_exit_codes(&[outcome], failed, sessions)
        }
        Err(e) => {
            // A refusal or a close reason is the daemon's own text.
            eprintln!("irsync: {}", escape_text(&format!("{e:#}")));
            1
        }
    };
    rt.block_on(async {
        telemetry.flush();
        if let (Some(addr), false) = (debug_port, opts.debug_no_wait) {
            // Listen before saying so: a signal sent on seeing the line ends the wait.
            let signals = irsync_engine::platform::exit_signals();
            eprintln!("irsync: debug port open at {addr}; Ctrl-C to exit");
            irsync_engine::platform::wait_for_exit_signal(signals).await;
        }
        telemetry.shutdown().await;
    });
    code
}

/// The process exit code for `total` sessions of which `failed` errored:
/// all failed = 1 (nothing got through); otherwise 25 (deletions stopped at
/// `--max-delete`) outranks 23 (partial transfer, per-file errors or some
/// sources failed) outranks 24 (source files vanished, `--paranoid`)
/// outranks 0.
fn combine_exit_codes(outcomes: &[Outcome], failed: usize, total: usize) -> i32 {
    if failed > 0 && failed >= total {
        1
    } else if outcomes.iter().any(|o| o.max_delete_reached) {
        25
    } else if failed > 0 || outcomes.iter().any(|o| !o.errors.is_empty()) {
        23
    } else if outcomes.iter().any(|o| o.vanished_count() > 0) {
        24
    } else {
        0
    }
}

/// Prints the completion script; a reader that stops early (`| head`) is
/// not an error.
fn run_completions(shell: CompletionShell) -> i32 {
    use std::io::Write;
    match std::io::stdout()
        .lock()
        .write_all(shell.script().as_bytes())
    {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
            eprintln!("irsync: completions: {e}");
            1
        }
        _ => 0,
    }
}

fn run_gc(dry_run: bool, log: LogArgs, files: &FilesArgs) -> i32 {
    let result = (|| -> anyhow::Result<usize> {
        let dir = Config::load(&file_paths(files))?.settings.state_dir;
        irsync_engine::config::paths::require_state_dir(&dir)?;
        let rt = tokio::runtime::Runtime::new()?;
        rt.block_on(async {
            let (mut parts, mut sessions, mut entries) = (0usize, 0u32, 0usize);
            // What could not be read or removed: the exit code is 23 then.
            let mut errors = 0usize;
            let Ok(rd) = std::fs::read_dir(dir.join("index")) else {
                if !log.quiet {
                    println!(
                        "0 part file(s), 0 session(s), 0 index entries {}",
                        verb(dry_run)
                    );
                }
                return Ok(0);
            };
            let mut files: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "sqlite"))
                .collect();
            files.sort();
            let mut roots = Vec::new();
            let mut old = 0usize;
            for file in files {
                // An older build's index: this one never reads it. Removed
                // unless a process (that build's daemon) still has it open.
                if !Index::is_current_file(&file) {
                    let gone = if dry_run {
                        Ok(true)
                    } else {
                        Index::remove_unused(&file)
                    };
                    match gone {
                        Ok(true) => {
                            old += 1;
                            if !log.quiet {
                                println!("{}", file.display());
                            }
                        }
                        Ok(false) => eprintln!("irsync: {}: in use, kept", file.display()),
                        Err(e) => {
                            errors += 1;
                            eprintln!("irsync: {}: {e}", file.display());
                        }
                    }
                    continue;
                }
                match Index::root_of_file(&file) {
                    Ok(Some(r)) => roots.push(r),
                    Ok(None) => {}
                    Err(e) => {
                        errors += 1;
                        eprintln!("irsync: {}: {e}", file.display());
                    }
                }
            }
            for root in &roots {
                // A root inside this one has its own index: leave it to that.
                let skip =
                    irsync_engine::gc::nested_roots(root, roots.iter().map(PathBuf::as_path));
                let root = root.clone();
                let index = match Index::open(&dir, &root) {
                    Ok(i) => i.into_handle(),
                    Err(e) => {
                        errors += 1;
                        eprintln!("irsync: {}: {e}", root.display());
                        continue;
                    }
                };
                match irsync_engine::gc::gc_skipping(
                    index,
                    &root,
                    irsync_client::CLIENT_GC_AGE,
                    dry_run,
                    &skip,
                )
                .await
                {
                    Ok(r) => {
                        for p in &r.parts_removed {
                            if !log.quiet {
                                println!("{}", root.join(p.to_os()).display());
                            }
                        }
                        for (p, msg) in &r.errors {
                            eprintln!("irsync: {}: {msg}", root.join(p.to_os()).display());
                        }
                        errors += r.errors.len();
                        parts += r.parts_removed.len();
                        sessions += r.sessions_removed;
                        entries += r.entries_removed;
                    }
                    Err(e) => {
                        errors += 1;
                        eprintln!("irsync: {}: {e}", root.display());
                    }
                }
            }
            if !log.quiet {
                let old = if old > 0 {
                    format!(", {old} old index file(s)")
                } else {
                    String::new()
                };
                println!(
                    "{parts} part file(s), {sessions} session(s), {entries} index entr{}{old} {}",
                    if entries == 1 { "y" } else { "ies" },
                    verb(dry_run)
                );
            }
            Ok(errors)
        })
    })();
    match result {
        Ok(0) => 0,
        // Some of it could not be done, as `index` says for its files.
        Ok(_) => 23,
        Err(e) => {
            eprintln!("irsync gc: {e:#}");
            1
        }
    }
}

fn verb(dry_run: bool) -> &'static str {
    if dry_run {
        "would be removed"
    } else {
        "removed"
    }
}

/// What setting a host up over ssh did.
fn report_onboarded(log: &LogWriter, o: &crate::ssh::onboard::Onboarded) {
    for line in crate::ssh::onboard::summary(o) {
        log.eprintln(&format!("irsync: {line}"));
    }
}

/// `irsync pair --code CODE [NAME]`: pairs with an invite (ADR-0059) and
/// saves the server as NAME, else by the name its daemon gives.
fn run_pair_code(
    a: &PairArgs,
    code: &str,
    opts: &SyncOptions,
    quiet: LogArgs,
    files: &FilesArgs,
) -> i32 {
    let log = LogWriter::new();
    let say = |line: &str| {
        if !quiet.quiet {
            log.eprintln(line);
        }
    };
    finish(
        "pair",
        (|| {
            let code = irsync_engine::invite_code::Code::decode(code)?;
            let paths = file_paths(files);
            let config = Config::load(&paths)?;
            // A name given must be free for this server before the invite
            // is used up.
            let saved_as = config
                .servers
                .entries
                .iter()
                .find(|(_, s)| s.endpoint_id == code.daemon)
                .map(|(n, _)| n.clone());
            if let Some(name) = &a.host {
                if !irsync_engine::config::names::valid_name(name) {
                    bail!(manage::ManageError::BadName(name.clone()));
                }
                if config
                    .servers
                    .get(name)
                    .is_some_and(|s| s.endpoint_id != code.daemon)
                {
                    bail!(
                        "a server named {name} is saved already, with another id; \
                         give this one another name: irsync pair --code CODE NAME"
                    );
                }
            }
            let key = &config.settings.identity;
            if files.identity.is_none() && key.symlink_metadata().is_err() {
                bail!(
                    "this machine has no client key at {} yet; make it with: \
                     irsync setup --client=yes",
                    key.display()
                );
            }
            let client_name = crate::ssh::client::client_host_name()
                .unwrap_or_else(|_| irsync_daemon::manage::pairing::DEFAULT_NAME.to_string());
            say(&format!(
                "irsync: pairing with {} by invite code",
                code.daemon.fmt_short()
            ));
            let rt = tokio::runtime::Runtime::new()?;
            let paired = rt.block_on(irsync_client::pair_with_code(
                &code,
                &client_name,
                opts,
                &|line| log.eprintln(line),
            ))?;
            let name = match (&a.host, saved_as) {
                (Some(name), _) => name.clone(),
                (None, Some(saved)) => saved,
                (None, None) => {
                    let base = irsync_engine::config::names::short_host_name(&paired.server_name)
                        .unwrap_or_else(|| "server".to_string());
                    std::iter::once(base.clone())
                        .chain((2..).map(|i| format!("{base}-{i}")))
                        .find(|n| {
                            config.servers.get(n).is_none() && config.clients.get(n).is_none()
                        })
                        .expect("a free name")
                }
            };
            let address = (!code.addresses.is_empty())
                .then(|| {
                    code.addresses
                        .iter()
                        .map(|a| a.parse())
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()
                .map_err(|e| anyhow::anyhow!("an address in the invite code: {e}"))?;
            let flags = manage::servers::ServerFlags {
                address,
                ..Default::default()
            };
            manage::edit(&paths.config, |msg| {
                manage::servers::server_add(msg, &name, code.daemon, &flags)
            })?;
            say(&format!(
                "irsync: paired with {name}, which knows this machine as {}",
                escape_text(&paired.client_name)
            ));
            if paired.exports.is_empty() {
                say("irsync: no export is granted to this machine yet");
            }
            for e in &paired.exports {
                let access = if e.access == irsync_proto::v1::export_entry::Access::Rw as i32 {
                    "rw"
                } else {
                    "ro"
                };
                say(&format!(
                    "irsync:   {name}:{} ({access})",
                    escape_text(&e.name)
                ));
            }
            Ok(())
        })(),
    )
}

/// Asks `question` on the terminal; `yes` (`--yes`) agrees to it unasked.
/// `None`: there is no terminal to ask on.
fn offer(question: &str, yes: bool) -> Option<bool> {
    if yes {
        return Some(true);
    }
    let terminal = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    terminal.then(|| setup::ask_yes_no(&format!("{question} [y/n] "), None))
}

/// `irsync pair HOST`: sets the server up over ssh and saves it.
fn run_pair(a: &PairArgs, opts: &SyncOptions, quiet: LogArgs, files: &FilesArgs) -> i32 {
    let log = LogWriter::new();
    // What pair did, line by line; nothing with `-q`.
    let say = |line: &str| {
        if !quiet.quiet {
            log.eprintln(line);
        }
    };
    finish(
        "pair",
        (|| {
            let paths = file_paths(files);
            let config = Config::load(&paths)?;
            let pass = PassphraseSource::from_env(
                files.passphrase_file.clone(),
                config.settings.unsafe_config_allowed,
            );
            let host = a.host.as_deref().context("pair needs a HOST")?;
            let t = crate::ssh::pair::target(&config.servers, &config.clients, host)?;
            if let Some(typed) = &t.found_as {
                say(&format!("irsync: {typed} is saved as {}", t.host));
            }
            // No ssh call yet: these errors need no "over ssh failed" context.
            match &t.name {
                Some(name) => crate::ssh::onboard::check(name, &t.dest)?,
                None => crate::ssh::onboard::check_dest(&t.dest)?,
            }
            let secret = pair_client_key(files.identity.as_deref(), &config.settings, &pass, say)?;
            let rsh = crate::ssh::client::Rsh::from_opts(a.rsh.as_deref());
            say(&format!("irsync: pairing with {} over ssh", t.host));
            let flags = SetupFlags {
                recheck: t.kind == crate::ssh::pair::PairKind::Saved,
                no_dht: a.server_no_dht,
                no_install: a.no_ssh_install
                    || !Dial::resolve(&DialFlags::default(), None, &config.settings.defaults)
                        .map_err(anyhow::Error::msg)?
                        .ssh_install,
                no_service: a.no_service,
                limited: crate::ssh::setup::Limited::from_flags(
                    &a.export,
                    a.all_exports.as_deref(),
                    a.admin,
                )?,
            };
            let host = &t.host;
            let mut ask = |q: &str| offer(q, a.yes);
            let o = crate::ssh::onboard::onboard(
                &paths,
                &rsh,
                t.name.as_deref(),
                &t.dest,
                secret.public(),
                flags,
                &mut ask,
            )
            .map_err(|e| {
                // Not a failure: this machine was upgraded, and says so.
                if e.is::<crate::ssh::client::ClientUpgraded>() {
                    return e;
                }
                let context = match t.kind {
                    crate::ssh::pair::PairKind::ClientOnly => format!(
                        "{host} is saved in {} as a client only; setting its daemon \
                         up over ssh failed",
                        paths.config.display()
                    ),
                    crate::ssh::pair::PairKind::First => {
                        format!("pairing with {host} over ssh failed")
                    }
                    crate::ssh::pair::PairKind::Saved => {
                        format!("checking {host} over ssh failed")
                    }
                };
                e.context(context)
            })?;
            if !quiet.quiet {
                report_onboarded(&log, &o);
            }
            if o.report.grant == crate::ssh::setup::GrantOutcome::Missing {
                bail!(irsync_engine::session::reconnect::no_access_hint(
                    &format!("{}:", o.name),
                    &secret.public()
                ));
            }
            // Last, the daemon is dialled as a sync will dial it (#312).
            let name = &o.name;
            say(&format!("irsync: checking that {name} answers over iroh"));
            let limit = irsync_client::pair_check_limit();
            let rt = tokio::runtime::Runtime::new()?;
            let checked = rt.block_on(irsync_client::check_paired(name, opts, limit, &|line| {
                log.eprintln(line)
            }));
            match checked {
                Ok(()) => say(&format!("irsync: {name} answers over iroh")),
                Err(e)
                    if e.downcast_ref::<irsync_engine::session::reconnect::NeverReached>()
                        .is_some() =>
                {
                    tracing::info!(error = %format!("{e:#}"), "pair check gave up");
                    bail!(crate::ssh::onboard::not_found(&o, limit));
                }
                // Reached, but no answer: not the daemon's refusal (#1423).
                Err(e) if irsync_client::lost_before_answer(&e) => {
                    bail!(crate::ssh::onboard::lost(&o, limit, &format!("{e:#}")));
                }
                Err(e) => {
                    return Err(e.context(format!(
                        "{name} is set up, but its daemon refused this client"
                    )))
                }
            }
            say(&format!(
                "irsync: {}",
                crate::ssh::pair::paired_line(&o.name)
            ));
            Ok(())
        })(),
    )
}

/// `irsync HOST:` lists the exports this client may reach; `irsync
/// HOST:PATH` lists a directory: a dry-run pull into a temporary directory
/// that also holds the run's index, so nothing is written or kept.
fn run_list(mut args: Args, opts: &SyncOptions) -> i32 {
    let Some(Command::List(list)) = &args.cmd else {
        unreachable!("run_list takes a list command")
    };
    let operand = list.operand.clone();
    let dir_listing = match Location::parse_listed(&operand) {
        Ok(Location::Remote { path, .. }) => !path.is_empty(),
        _ => false,
    };
    if dir_listing {
        let tmp = match tempfile::tempdir() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("irsync: creating a temporary directory: {e}");
                return 1;
            }
        };
        irsync_client::use_state_dir(tmp.path().join("state"));
        // With the slash a listed file keeps its own name.
        let dest = format!("{}/", tmp.path().join("list").display());
        // The listing is a dry-run pull into the temporary directory.
        let Some(Command::List(list)) = args.cmd.take() else {
            unreachable!("run_list takes a list command")
        };
        args.cmd = Some(Command::Sync(list.as_sync(vec![operand, dest])));
        let mut opts = opts.clone();
        opts.dry_run = true;
        opts.verbose = opts.verbose.max(1);
        // As rsync lists: the top level, directories included (-d), and
        // the whole tree only with -r.
        opts.preserve.dirs = true;
        // Symlinks are listed too, as `link -> target`, and not followed.
        opts.preserve.links = true;
        // A listing is a question: with the daemon unreachable it fails
        // now rather than waiting out a sync's reconnect window.
        opts.reconnect = Some(std::time::Duration::ZERO);
        return run_sync_or_listing(&args, &opts, true);
    }
    let log = LogWriter::new();
    // Counts -v as a sync does: logging starts at -vv.
    init_logging(opts.verbose.saturating_sub(1), opts.quiet, log.clone());
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("irsync: {e}");
            return 1;
        }
    };
    let say = |line: &str| log.eprintln(line);
    match rt.block_on(irsync_client::list_exports(&operand, opts, &say)) {
        Ok(entries) => {
            // An empty list would print nothing at all, which looks like
            // nothing happened (#353).
            if entries.is_empty() && !opts.quiet {
                let host = match Location::parse(&operand) {
                    Ok(Location::Remote { host, .. }) => host,
                    _ => operand.trim_end_matches(':').to_string(),
                };
                say(&format!(
                    "irsync: connected to {}; it shares no exports with this client",
                    escape_text(&host)
                ));
            }
            for e in entries {
                let access = if e.access == export_entry::Access::Rw as i32 {
                    "rw"
                } else {
                    "ro"
                };
                println!(
                    "{} {} {access}",
                    escape_text(&e.name),
                    escape_os_path(&e.path)
                );
            }
            0
        }
        Err(e) => {
            eprintln!("irsync: {}", escape_text(&format!("{e:#}")));
            1
        }
    }
}

/// `irsync remote SERVER COMMAND`: one change or one read of the
/// server's config, printed as the same command prints it locally.
fn run_remote(r: &RemoteArgs, opts: &SyncOptions) -> i32 {
    let Some(cmd) = &r.cmd else {
        return run_shell(r, opts);
    };
    let plan = match remote::plan(
        &r.server,
        cmd,
        irsync_engine::config::paths::home_dir().as_deref(),
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("irsync remote: {}", escape_text(&format!("{e:#}")));
            return 1;
        }
    };
    let log = LogWriter::new();
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("irsync remote: {e}");
            return 1;
        }
    };
    let done = rt.block_on(async {
        let c = irsync_client::connect(&r.server, opts, &|line| log.eprintln(line)).await?;
        let work = remote::run_remote(&c, plan.request);
        // Ctrl-C ends the wait for an indexing run, not the run.
        let done = if matches!(plan.shape, remote::Shape::Indexed) {
            tokio::select! {
                d = work => d,
                _ = tokio::signal::ctrl_c() => Err(remote::Interrupted.into()),
            }
        } else {
            work.await
        };
        // Closed on every way out (#256).
        c.endpoint.close().await;
        done
    });
    match done.and_then(|outcome| {
        remote::print(
            &plan.shape,
            &r.server,
            outcome,
            opts.quiet,
            &mut std::io::stdout().lock(),
            &mut std::io::stderr().lock(),
        )
    }) {
        Ok(code) => code,
        Err(e) if e.is::<remote::Interrupted>() => {
            let server = escape_text(&r.server);
            eprintln!("irsync: indexing goes on on {server}; see irsync remote {server} index");
            130
        }
        Err(e) => {
            eprintln!("irsync remote: {}", escape_text(&format!("{e:#}")));
            1
        }
    }
}

/// `irsync remote SERVER`: the prompt (ADR-0060), on the main thread, with
/// one endpoint for every command. Exit code 0 when every line went well,
/// 1 when one failed or piped input ended inside a group, 130 when Ctrl-C
/// ended piped input.
fn run_shell(r: &RemoteArgs, opts: &SyncOptions) -> i32 {
    use remote::shell::{self, Cancel, Parts, Session};
    use std::sync::{Arc, Mutex, PoisonError};

    /// The interrupted line, the first time either side asks for it.
    fn tell(session: &Mutex<Session>, server: &str) -> Option<String> {
        session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .tell_interrupted(server)
    }

    let log = LogWriter::new();
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("irsync remote: {e}");
            return 1;
        }
    };
    let c = match rt.block_on(irsync_client::connect(&r.server, opts, &|line| {
        log.eprintln(line)
    })) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("irsync remote: {}", escape_text(&format!("{e:#}")));
            return 1;
        }
    };
    let interactive = std::io::stdin().is_terminal();
    let cancel = Cancel::default();
    let (sh, session) = shell::build(Parts {
        server: r.server.clone(),
        quiet: opts.quiet,
        interactive,
        handle: rt.handle().clone(),
        remote: c.clone(),
        cancel: cancel.clone(),
    });
    // Ctrl-C stops the command that runs. At a terminal, with none
    // running, the prompt has it (rustyline reads it as a key). Piped
    // input stops: a command that runs ends it, and one about to start
    // sends nothing; between commands it ends here.
    let listener = {
        let (session, endpoint) = (session.clone(), c.endpoint.clone());
        let server = r.server.clone();
        rt.spawn(async move {
            while tokio::signal::ctrl_c().await.is_ok() {
                if interactive {
                    cancel.cancel();
                    continue;
                }
                if cancel.stop() {
                    continue;
                }
                // esh's shell can't be sent to this task; stderr is where it
                // would write.
                if let Some(text) = tell(&session, &server) {
                    eprintln!("{text}");
                }
                endpoint.close().await;
                std::process::exit(130);
            }
        })
    };
    let ran = sh.run_prompt();
    listener.abort();
    // Closed on every way out (#256).
    rt.block_on(c.endpoint.close());
    let say = |text: &str| {
        // Nowhere left to say it; the exit code still tells.
        let _ = sh.write_output(esh::OutputKind::Error, format!("{text}\n").as_bytes());
    };
    let mut s = session.lock().unwrap_or_else(PoisonError::into_inner);
    if s.interrupted {
        // The listener may have said it already.
        if let Some(text) = s.tell_interrupted(&r.server) {
            say(&text);
        }
        return 130;
    }
    match ran {
        Err(e) => {
            say(&format!("irsync remote: {}", escape_text(&e.to_string())));
            1
        }
        Ok(_) if s.unfinished.is_some() => 1,
        Ok(code) if code == std::process::ExitCode::SUCCESS => 0,
        Ok(_) => 1,
    }
}

/// `irsync index`: hashes every regular file under each target into its
/// index (see `irsync_engine::warm`). Exit code 23 when something could not be
/// read or listed, 1 when a target could not be resolved at all.
fn run_index(a: &IndexArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    let result = (|| -> anyhow::Result<i32> {
        let config = Config::load(&file_paths(files))?;
        let state = config.settings.state_dir;
        irsync_engine::config::paths::require_state_dir(&state)?;
        let mut targets: Vec<(PathBuf, PathBuf)> = a
            .targets
            .iter()
            .map(|t| (state.clone(), t.clone()))
            .collect();
        for root in export_roots(&config.exports, &a.exports)? {
            targets.push((state.clone(), root));
        }
        index_roots(targets, a.dry_run, log.quiet)
    })();
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("irsync index: {e:#}");
            1
        }
    }
}

/// The paths of the exports `names` gives (`all`: every export), each
/// once, in the order given.
fn export_roots(
    exports: &irsync_engine::config::exports::Exports,
    names: &[String],
) -> anyhow::Result<Vec<PathBuf>> {
    let names: Vec<&str> = if names.iter().any(|n| n == "all") {
        anyhow::ensure!(
            names.len() == 1,
            "--export all names every export; give it alone"
        );
        exports.exports.keys().map(String::as_str).collect()
    } else {
        names.iter().map(String::as_str).collect()
    };
    let mut roots = Vec::new();
    for n in names {
        let e = exports
            .exports
            .get(n)
            .with_context(|| format!("no export {n:?} in {}", exports.path.display()))?;
        if !roots.contains(&e.path) {
            roots.push(e.path.clone());
        }
    }
    Ok(roots)
}

/// Hashes each `(state directory, root)` into the root's index and prints
/// a summary line per root. Exit code 23 when a root had errors or was
/// left incomplete.
fn index_roots(
    targets: Vec<(PathBuf, PathBuf)>,
    dry_run: bool,
    quiet: bool,
) -> anyhow::Result<i32> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let mut code = 0;
        for (state, root) in targets {
            let index = Index::open(&state, &root)
                .with_context(|| format!("open index for {}", root.display()))?
                .into_handle();
            let r = irsync_engine::warm::index_root(index, &root, HASH_WORKERS, dry_run)
                .await
                .with_context(|| format!("indexing {}", root.display()))?;
            for (p, msg) in &r.errors {
                eprintln!("irsync: {}: {msg}", root.join(p.to_os()).display());
            }
            let what = if dry_run { "to hash" } else { "hashed" };
            if !quiet {
                println!(
                    "{}: {} file(s), {} {what} ({} bytes)",
                    root.display(),
                    r.examined,
                    r.hashed,
                    r.bytes
                );
            }
            if !r.errors.is_empty() || r.incomplete {
                code = 23;
            }
        }
        Ok(code)
    })
}

/// What `irsync daemon` says when it will not run as root.
const ROOT_REFUSAL: &str = "refusing to run as root: the daemon has not had a security audit,
  and as root any client with write access can create setuid files and device nodes.
  Run it as an unprivileged account. To run as root anyway, pass
  --run-as-root-i-know-what-i-am-doing or set `allow_root = true` under [daemon].";

/// Whether this process runs as root (effective user id 0). A test-hooks
/// build also says yes when `IRSYNC_TEST_EUID_ROOT` is `1`.
fn running_as_root() -> bool {
    #[cfg(feature = "test-hooks")]
    if std::env::var("IRSYNC_TEST_EUID_ROOT").as_deref() == Ok("1") {
        return true;
    }
    irsync_engine::platform::is_root()
}

/// The daemon's `--log-file`, its folder made for the owner only when
/// missing; it moves to `FILE.1` at `limit` bytes (see
/// [`telemetry::rotating`]).
fn open_daemon_log(path: &Path, limit: u64) -> anyhow::Result<telemetry::rotating::RotatingFile> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        irsync_engine::fs::private::create_dir_all(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
    }
    telemetry::rotating::RotatingFile::with_limit(path, limit)
        .with_context(|| format!("opening {}", path.display()))
}

/// `irsync panel`: the panel of this machine's daemon (ADR-0059).
fn run_panel(w: &crate::cli::PanelArgs, files: &FilesArgs) -> i32 {
    if !Platform::CURRENT.sets_up_a_daemon() {
        eprintln!(
            "irsync panel: not on this system yet: the panel manages a daemon \
             on its own machine, and irsync cannot set one up here"
        );
        return 1;
    }
    if running_as_root() {
        eprintln!("irsync panel: refusing to run as root: run it as the daemon's account");
        return 1;
    }
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("irsync panel: {e:#}");
            return 1;
        }
    };
    let opts = irsync_web::Options {
        config: files.config.clone(),
        listen: w.listen,
    };
    match rt.block_on(irsync_web::run(opts)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("irsync panel: {e:#}");
            1
        }
    }
}

fn run_daemon(d: &DaemonArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("irsync daemon: {e:#}");
            return 1;
        }
    };
    // Before any key, socket, lock or state file is touched: not as root,
    // unless the server's owner said so.
    let as_root = running_as_root();
    if as_root && !d.run_as_root {
        match Config::load(&Paths::resolve(files.config.as_deref())) {
            // The key may be in a file that does not load: say that.
            Err(e) => {
                eprintln!("irsync daemon: {e:#}");
                return 1;
            }
            Ok(c) if !c.settings.daemon.allow_root => {
                eprintln!("irsync daemon: {ROOT_REFUSAL}");
                return 1;
            }
            Ok(_) => {}
        }
    }
    let settings = match early_settings(files.config.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("irsync daemon: {e}");
            return 1;
        }
    };
    let debug_addr = settings.daemon.debug_addr;
    // `--log-file`: opened before anything is logged, so no line is lost.
    // `--log-size` wins over the config's `log_size`.
    let log_size = d.log_size.unwrap_or(settings.daemon.log_size);
    let log_file = match d
        .log_file
        .as_deref()
        .map(|p| open_daemon_log(p, log_size))
        .transpose()
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!("irsync daemon: {e:#}");
            return 1;
        }
    };
    let mut telemetry = {
        let _rt = rt.enter();
        let cfg = TelemetryConfig {
            side: Side::Daemon,
            log_default: log_default(log.verbose.saturating_sub(1), log.quiet).to_string(),
            // A daemon's log is read later: each line keeps its time.
            log_style: LogStyle::Full,
            summary: false,
            debug_addr,
            otlp: OtlpConfig::resolve(&settings.telemetry),
            trace_files: trace_files_from_env(),
        };
        match log_file {
            Some(f) => init_telemetry(cfg, f),
            None => init_telemetry(cfg, std::io::stderr),
        }
    };

    // Printed, not logged: -q and RUST_LOG must not hide it.
    if as_root {
        eprintln!(
            "irsync daemon: warning: running as root: any client with write access can \
             create setuid files and device nodes"
        );
    }

    let result = {
        let paths = Paths::resolve(files.config.as_deref());
        // The daemon sets `allow_open` from the config each time it reads it.
        let pass = PassphraseSource::from_env(files.passphrase_file.clone(), false);
        rt.block_on(async {
            let debug = match telemetry.start().await {
                Ok(bound) => bound,
                Err(e) => {
                    if let Some(a) = debug_addr {
                        tracing::warn!("debug port {a}: {e}");
                    }
                    None
                }
            };
            let shutdown = tokio_util::sync::CancellationToken::new();
            let token = shutdown.clone();
            // Listening from here on, before the daemon says it is ready.
            let stop = irsync_engine::platform::stop_signal();
            tokio::spawn(async move {
                stop.await;
                token.cancel();
            });
            // SIGHUP: re-read irsync.toml and apply the [daemon] settings.
            let reload = std::sync::Arc::new(tokio::sync::Notify::new());
            let hup = reload.clone();
            tokio::spawn(async move {
                irsync_engine::platform::on_each_reload_signal(|| hup.notify_one()).await;
            });
            let res = irsync_daemon::daemon::run_from_settings(
                &paths,
                &pass,
                d.listen.clone(),
                shutdown,
                reload,
                debug,
            )
            .await;
            telemetry.shutdown().await;
            res
        })
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("irsync daemon: {e:#}");
            1
        }
    }
}

fn run_config(c: &ConfigArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    use irsync_daemon::manage::config as cfg;
    let paths = file_paths(files);
    // A noun alone lists.
    let list = ConfigCmd::List;
    match c.cmd.as_ref().unwrap_or(&list) {
        ConfigCmd::Get { key } => {
            let r = (|| -> anyhow::Result<bool> {
                let path = cfg::key_path(key)?;
                // Load first: a file that would not load is an error.
                Config::load(&paths)?;
                let msg = manage::load_message(&paths.config)?;
                let Some(lines) = cfg::get_or_default(&msg, &path)? else {
                    return Ok(false);
                };
                for line in lines {
                    println!("{line}");
                }
                Ok(true)
            })();
            match r {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(e) => {
                    eprintln!("irsync config get: {e:#}");
                    1
                }
            }
        }
        ConfigCmd::List => finish(
            "config list",
            (|| {
                Config::load(&paths)?;
                for line in cfg::list(&manage::load_message(&paths.config)?) {
                    println!("{line}");
                }
                Ok(())
            })(),
        ),
        ConfigCmd::Set { key, values } => {
            saying("config set", log, cfg::set_in_file(&paths, key, values))
        }
        ConfigCmd::Remove { key } => saying("config remove", log, cfg::unset_in_file(&paths, key)),
    }
}

/// [`finish`] for a command that says what it did: each line `r` gives
/// goes to stderr (nothing with `-q`).
fn saying(cmd: &str, log: LogArgs, r: anyhow::Result<impl Said>) -> i32 {
    finish(
        cmd,
        r.map(|said| {
            for line in said.lines() {
                say!(log, "{line}");
            }
        }),
    )
}

/// What a management command gives to say: a line, maybe one, or several.
trait Said {
    fn lines(self) -> Vec<String>;
}

impl Said for String {
    fn lines(self) -> Vec<String> {
        vec![self]
    }
}

impl Said for Option<String> {
    fn lines(self) -> Vec<String> {
        self.into_iter().collect()
    }
}

impl Said for Vec<String> {
    fn lines(self) -> Vec<String> {
        self
    }
}

/// Report a management command's result: `irsync <cmd>: error` and exit 1.
fn finish(cmd: &str, r: anyhow::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("irsync {cmd}: {e:#}");
            1
        }
    }
}

/// `irsync verify-signature`: 0 good, 1 bad, missing or untrusted, 2 usage.
fn run_verify_signature(
    file: &std::path::Path,
    signature: Option<&std::path::Path>,
    public_keys: &[String],
    trusted_comment: Option<&str>,
) -> i32 {
    if public_keys.iter().any(|k| k.trim().is_empty()) {
        eprintln!("irsync: --public-key: no key given");
        return 2;
    }
    let keys = if public_keys.is_empty() {
        irsync_engine::signature::release_keys()
    } else {
        match public_keys
            .iter()
            .map(|k| irsync_engine::signature::parse_keys(k))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(v) => v.into_iter().flatten().collect(),
            Err(e) => {
                eprintln!("irsync: --public-key: {e}");
                return 2;
            }
        }
    };
    let sig = signature.map(std::path::PathBuf::from).unwrap_or_else(|| {
        let mut name = file.as_os_str().to_owned();
        name.push(".minisig");
        name.into()
    });
    match irsync_engine::signature::verify_file(file, &sig, &keys, trusted_comment) {
        Ok(v) => {
            println!(
                "good signature: {}, key {}, trusted comment: {}",
                file.display(),
                v.key_id,
                v.trusted_comment
            );
            0
        }
        Err(irsync_engine::signature::SignatureError::Io { path, source }) if path == file => {
            eprintln!("irsync: cannot read {}: {source}", file.display());
            1
        }
        Err(e) => {
            eprintln!("irsync: bad signature for {}: {e}", file.display());
            1
        }
    }
}

fn file_paths(f: &FilesArgs) -> Paths {
    Paths::resolve(f.config.as_deref())
}

/// `irsync ssh-setup`: the report between its marker lines on stdout.
fn run_ssh_setup(
    client: &str,
    client_name_hex: &str,
    recheck: bool,
    no_dht: bool,
    (export_hex, all_exports, admin): (&[String], Option<&str>, bool),
    files: &FilesArgs,
) -> i32 {
    // The client stops when its probe sees root; this holds when it did not.
    if running_as_root() {
        eprintln!(
            "irsync: this account is root, and {}",
            crate::ssh::onboard::ROOT_ACCOUNT
        );
        return 1;
    }
    let result = parse_endpoint_id(client)
        .with_context(|| format!("--client {client:?}"))
        .and_then(|id| {
            let name =
                crate::ssh::client::decode_name(client_name_hex).context("--client-name-hex")?;
            let limited = crate::ssh::client::decode_limited(export_hex, all_exports, admin)?;
            crate::ssh::setup::run(
                &file_paths(files),
                id,
                &name,
                recheck,
                no_dht,
                limited.as_ref(),
            )
        });
    match result {
        Ok(report) => {
            print!("{}", report.to_lines());
            0
        }
        Err(e) => {
            eprintln!("irsync: {e:#}");
            1
        }
    }
}

fn run_export(e: &ExportArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    use manage::exports;
    let paths = file_paths(files);
    // A noun alone lists.
    let list = ExportCmd::List;
    match e.cmd.as_ref().unwrap_or(&list) {
        ExportCmd::Add(a) => finish(
            "export add",
            (|| {
                let (name, path) =
                    manage::exports::parse_add_target(&a.target, &std::env::current_dir()?)?;
                let settings = Config::load(&paths)?.settings;
                let pass = PassphraseSource::from_env(
                    files.passphrase_file.clone(),
                    settings.unsafe_config_allowed,
                );
                let daemon_key = &settings.daemon.identity;
                let flags = manage::exports::ExportFlags {
                    read_only: a.read_only,
                    index_at_start: a.index_at_start,
                    fsync: a.fsync,
                };
                // An existing daemon key that cannot be read stops the
                // export; a missing one is no reason to refuse it.
                let ((old, secret), _) = manage::edit_as_is(&paths.config, |msg| {
                    let secret = match daemon_key.symlink_metadata() {
                        Ok(_) => Some(existing_identity(daemon_key, IdRole::Daemon, &pass)?),
                        Err(_) => None,
                    };
                    let old = manage::exports::add_export(msg, &name, &path, flags)?;
                    Ok((old, secret))
                })?;
                say!(
                    log,
                    "{}",
                    manage::exports::added_line(&name, &path, old.as_deref(), &paths.config)
                );
                match secret {
                    Some(secret) => println!("{}", secret.public()),
                    None => say!(
                        log,
                        "irsync: no daemon identity at {} yet; {} makes one",
                        daemon_key.display(),
                        IdRole::Daemon.key_role().add_command()
                    ),
                }
                Ok(())
            })(),
        ),
        ExportCmd::Remove { name } => saying("export remove", log, exports::remove(&paths, name)),
        ExportCmd::Set { name, settings } => {
            saying("export set", log, exports::set(&paths, name, settings))
        }
        ExportCmd::Rename { old, new } => {
            saying("export rename", log, exports::rename(&paths, old, new))
        }
        ExportCmd::List => finish(
            "export list",
            (|| {
                let Config {
                    clients, exports, ..
                } = Config::load(&paths)?;
                print!("{}", manage::show::export_blocks(&exports, &clients));
                Ok(())
            })(),
        ),
    }
}

fn run_grant(g: &GrantArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    let paths = file_paths(files);
    // A noun alone lists.
    let list = GrantCmd::List { target: None };
    match g.cmd.as_ref().unwrap_or(&list) {
        GrantCmd::Add { export, who, ro } => saying(
            "grant add",
            log,
            manage::grants::add(&paths, export, who, *ro),
        ),
        GrantCmd::Remove { export, who } => {
            let r = match manage::grants::remove(&paths, export, who) {
                Ok(lines) => Ok(lines),
                Err(f) => {
                    for line in &f.held {
                        eprintln!("{line}");
                    }
                    Err(f.error)
                }
            };
            saying("grant remove", log, r)
        }
        GrantCmd::List { target } => finish(
            "grant list",
            (|| {
                let Config {
                    clients,
                    exports,
                    settings,
                    ..
                } = Config::load(&paths)?;
                print!(
                    "{}",
                    grant_list_text(
                        &exports,
                        &clients,
                        settings.daemon.allow_all_paths,
                        target.as_deref(),
                        &paths.config.display().to_string(),
                    )?
                );
                Ok(())
            })(),
        ),
    }
}

/// What `grant list [TARGET]` prints: every grant, one export's, or what
/// one peer may reach. `place` names where the clients are kept, for the
/// error of a target that is none of those.
fn grant_list_text(
    exports: &irsync_engine::config::exports::Exports,
    clients: &Clients,
    allow_all_paths: bool,
    target: Option<&str>,
    place: &str,
) -> anyhow::Result<String> {
    let Some(t) = target else {
        return Ok(manage::grants::list_all(exports, clients));
    };
    if let Some(block) = manage::grants::list_export(exports, clients, t) {
        return Ok(block);
    }
    let Ok(id) = clients.resolve_client(t) else {
        bail!("{t:?} is not an export, a client in {place} or an EndpointId");
    };
    let label = if clients.get(t).is_some() {
        format!("{t} ({id})")
    } else {
        id.to_string()
    };
    Ok(manage::grants::list_client(
        exports,
        clients,
        allow_all_paths,
        &label,
        &id,
    ))
}

fn run_server(s: &ServerArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    use manage::servers;
    let paths = file_paths(files);
    // A noun alone lists.
    let list = ServerCmd::List;
    match s.cmd.as_ref().unwrap_or(&list) {
        ServerCmd::Add(a) => finish("server add", server_add(a, log, &paths)),
        ServerCmd::Remove { name } => saying("server remove", log, servers::remove(&paths, name)),
        ServerCmd::Rename { old, new } => {
            saying("server rename", log, servers::rename(&paths, old, new))
        }
        ServerCmd::List => finish(
            "server list",
            (|| {
                // Load first: a file that does not load is an error, not an
                // empty list.
                manage::load_first(&paths)?;
                let msg = manage::load_message(&paths.config)?;
                for line in servers::server_list(&msg, log.extra()) {
                    println!("{line}");
                }
                Ok(())
            })(),
        ),
    }
}

fn run_client(c: &ClientArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    use manage::clients;
    let paths = file_paths(files);
    // A noun alone lists.
    let list = ClientCmd::List;
    match c.cmd.as_ref().unwrap_or(&list) {
        ClientCmd::Add { name, id } => finish(
            "client add",
            clients::add(&paths, name, id).map(|(line, notes)| {
                say_out!(log, "{line}");
                // The id the grants are for may have changed: say so.
                for note in notes {
                    say!(log, "{note}");
                }
            }),
        ),
        ClientCmd::Remove { name, force } => {
            saying("client remove", log, clients::remove(&paths, name, *force))
        }
        ClientCmd::Rename { old, new } => {
            saying("client rename", log, clients::rename(&paths, old, new))
        }
        ClientCmd::Set { name, settings } => {
            saying("client set", log, clients::set(&paths, name, settings))
        }
        ClientCmd::List => finish(
            "client list",
            (|| {
                manage::load_first(&paths)?;
                for line in manage::clients::client_list(&manage::load_message(&paths.config)?) {
                    println!("{line}");
                }
                Ok(())
            })(),
        ),
    }
}

/// The client key for `pair`. `pair` sets a pairing up on purpose, so
/// it makes the default key when there is none and says so, as
/// `ssh-setup` makes the daemon's, until `irsync setup` does both
/// (ADR-0046). A key named with `--identity` or in the config must exist.
fn pair_client_key(
    explicit: Option<&Path>,
    settings: &Settings,
    pass: &PassphraseSource,
    say: impl Fn(&str),
) -> anyhow::Result<iroh::SecretKey> {
    let path = &settings.identity;
    if explicit.is_none() && path.symlink_metadata().is_err() {
        irsync_engine::identity::refuse_to_generate_with_passphrase_file(path, pass)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            irsync_engine::fs::private::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        match irsync_engine::identity::generate_openssh(path, IdRole::Client.comment()) {
            Ok(_) => say(&format!(
                "irsync: made the client identity {}",
                path.display()
            )),
            // Another process made it first: load that one below.
            Err(IdentityError::AlreadyExists(_)) => {}
            Err(e) => return Err(e).with_context(|| format!("identity {}", path.display())),
        }
    }
    irsync_client::client_key(explicit, settings, pass)
}

/// Loads the identity of `role` at `path`. A missing key is an error
/// that says how to make one; none is made here.
fn existing_identity(
    path: &std::path::Path,
    role: IdRole,
    pass: &PassphraseSource,
) -> anyhow::Result<iroh::SecretKey> {
    match load_existing(path, pass, role.key_role()) {
        // The error names the path already.
        Err(e @ (IdentityError::NoKey { .. } | IdentityError::NoKeyWithPassphraseFile(_))) => {
            Err(e.into())
        }
        r => r.with_context(|| format!("identity {}", path.display())),
    }
}

fn run_id(i: &IdArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    // Parsing turns a bare `id` into its help.
    match i.cmd.as_ref().unwrap_or(&IdCmd::List) {
        IdCmd::List => id_list(files, log),
        IdCmd::Add { name, force } => id_add(files, log, (*name).into(), *force),
        IdCmd::Set { name, key } => id_set(files, log, (*name).into(), key),
        IdCmd::Remove { name, force } => id_remove(files, log, (*name).into(), *force),
        IdCmd::Show { daemon, all } => id_show(files, log, *daemon, *all),
        IdCmd::Generate { daemon, out, force } => {
            id_generate(files, log, *daemon, out.as_deref(), *force)
        }
    }
}

/// The key file of `role`.
fn id_path(f: &FilesArgs, settings: &Settings, role: IdRole) -> PathBuf {
    match role {
        // `--identity` names the client's key for every command.
        IdRole::Client => f
            .identity
            .clone()
            .unwrap_or_else(|| settings.identity.clone()),
        IdRole::Daemon => settings.daemon.identity.clone(),
        IdRole::Panel => settings.panel.identity.clone(),
    }
}

/// Writes a new key pair at `path`, encrypted with `--passphrase-file`
/// when given; replaces an existing file only with `force`.
fn write_key(
    f: &FilesArgs,
    log: LogArgs,
    settings: &Settings,
    path: &Path,
    comment: &str,
    force: bool,
) -> anyhow::Result<iroh::SecretKey> {
    let allow_open = settings.unsafe_config_allowed;
    // Read the passphrase before touching any file: a bad file must
    // leave nothing written and nothing removed.
    let passphrase = match &f.passphrase_file {
        None => None,
        Some(p) => {
            // `File` already names the path; say it once.
            let pass = irsync_engine::identity::read_passphrase_file(p, allow_open).map_err(
                |e| match e {
                    irsync_engine::identity::IdentityError::File { path, source } => {
                        anyhow::anyhow!("reading passphrase file: {}: {source}", path.display())
                    }
                    e => e.into(),
                },
            )?;
            if pass.is_empty() {
                return Err(
                    irsync_engine::identity::IdentityError::EmptyPassphraseFile(p.clone()).into(),
                );
            }
            Some(pass)
        }
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let pub_path = pub_path_of(path);
    if force {
        for p in [path, &pub_path] {
            if p.symlink_metadata().is_ok() {
                std::fs::remove_file(p).with_context(|| format!("removing {}", p.display()))?;
            }
        }
    }
    let secret =
        irsync_engine::identity::generate_openssh_with(path, comment, passphrase.as_deref())?;
    say!(log, "wrote {} and {}", path.display(), pub_path.display());
    Ok(secret)
}

/// `KEY.pub` beside `KEY`.
fn pub_path_of(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".pub");
    PathBuf::from(p)
}

/// `irsync id add`: a new identity, printed as `id list` prints it.
/// Replaces one only with `force`.
fn id_add(f: &FilesArgs, log: LogArgs, role: IdRole, force: bool) -> i32 {
    finish(
        "id add",
        (|| {
            let settings = Config::load(&file_paths(f))?.settings;
            let path = id_path(f, &settings, role);
            if !force && path.symlink_metadata().is_ok() {
                let r = role.label();
                anyhow::bail!(
                    "the {r} identity exists already: {}; `irsync id add --force {r}` \
                     replaces it, and every grant made for it stops working",
                    path.display()
                );
            }
            let secret = write_key(f, log, &settings, &path, role.comment(), force)?;
            println!("{} {}", role.label(), secret.public());
            Ok(())
        })(),
    )
}

/// `irsync id set`: copies a key into place as the identity.
fn id_set(f: &FilesArgs, log: LogArgs, role: IdRole, key: &Path) -> i32 {
    finish(
        "id set",
        (|| {
            let settings = Config::load(&file_paths(f))?.settings;
            let pass = PassphraseSource::from_env(
                f.passphrase_file.clone(),
                settings.unsafe_config_allowed,
            );
            let path = id_path(f, &settings, role);
            let secret = irsync_engine::identity::install_key(key, &path, role.comment(), &pass)
                .with_context(|| format!("key {}", key.display()))?;
            say!(log, "copied {} to {}", key.display(), path.display());
            println!("{} {}", role.label(), secret.public());
            Ok(())
        })(),
    )
}

/// `irsync id remove`: deletes an identity's key and `.pub`, only with
/// `force`.
fn id_remove(f: &FilesArgs, log: LogArgs, role: IdRole, force: bool) -> i32 {
    finish(
        "id remove",
        (|| {
            let settings = Config::load(&file_paths(f))?.settings;
            let path = id_path(f, &settings, role);
            let r = role.label();
            if path.symlink_metadata().is_err() {
                anyhow::bail!("no {r} identity at {}", path.display());
            }
            if !force {
                anyhow::bail!(
                    "this deletes the {r} key {} for good, and every grant made for it \
                     stops working; `irsync id remove --force {r}` deletes it",
                    path.display()
                );
            }
            std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
            let pub_path = pub_path_of(&path);
            if pub_path.symlink_metadata().is_ok() {
                std::fs::remove_file(&pub_path)
                    .with_context(|| format!("removing {}", pub_path.display()))?;
            }
            say!(log, "removed {}", path.display());
            Ok(())
        })(),
    )
}

/// `irsync id generate`: writes the key pair, prints the public key line
/// and the EndpointId. Replaces an existing file only with `force`.
fn id_generate(
    f: &FilesArgs,
    log: LogArgs,
    daemon: bool,
    out: Option<&std::path::Path>,
    force: bool,
) -> i32 {
    finish(
        "id generate",
        (|| {
            // The config is read first, also when --out names the key: it
            // says whether an open passphrase file may be used.
            let settings = Config::load(&file_paths(f))?.settings;
            let role = if daemon {
                IdRole::Daemon
            } else {
                IdRole::Client
            };
            let path = match out {
                Some(p) => p.to_path_buf(),
                None => id_path(f, &settings, role),
            };
            let secret = write_key(f, log, &settings, &path, role.comment(), force)?;
            println!(
                "{}",
                irsync_engine::identity::public_key_line(&secret, role.comment())
            );
            println!("{}", secret.public());
            Ok(())
        })(),
    )
}

/// Which of a machine's two identities `irsync id show` prints.
#[derive(Clone, Copy)]
enum IdRole {
    Client,
    Daemon,
    Panel,
}

impl From<IdName> for IdRole {
    fn from(n: IdName) -> IdRole {
        match n {
            IdName::Client => IdRole::Client,
            IdName::Daemon => IdRole::Daemon,
            IdName::Panel => IdRole::Panel,
        }
    }
}

impl IdRole {
    /// The line printed above the identity.
    fn label(self) -> &'static str {
        match self {
            IdRole::Client => "client",
            IdRole::Daemon => "daemon",
            IdRole::Panel => "panel",
        }
    }

    /// The same role as the identity code names it.
    fn key_role(self) -> irsync_engine::identity::KeyRole {
        match self {
            IdRole::Client => irsync_engine::identity::KeyRole::Client,
            IdRole::Daemon => irsync_engine::identity::KeyRole::Daemon,
            IdRole::Panel => irsync_engine::identity::KeyRole::Panel,
        }
    }

    /// The comment on the public key line.
    fn comment(self) -> &'static str {
        match self {
            IdRole::Client => "irsync",
            IdRole::Daemon => "irsync-daemon",
            IdRole::Panel => "irsync-panel",
        }
    }
}

/// One identity under its role's label, so a server's client ID is not
/// mistaken for its daemon's.
fn print_identity(secret: &iroh::SecretKey, role: IdRole) {
    println!("{}:", role.label());
    println!(
        "{}",
        irsync_engine::identity::public_key_line(secret, role.comment())
    );
    println!("{}", secret.public());
}

/// The client's identity (`--identity` when given). Never made here.
fn print_client_identity(
    explicit: Option<&Path>,
    settings: &Settings,
    pass: &PassphraseSource,
) -> anyhow::Result<()> {
    let secret = irsync_client::client_identity(explicit, settings, pass)?;
    print_identity(&secret, IdRole::Client);
    Ok(())
}

/// Whether this machine has a daemon identity (the file, readable or not).
fn has_daemon_identity(settings: &Settings) -> bool {
    settings.daemon.identity.symlink_metadata().is_ok()
}

/// The daemon's identity. Showing is read-only: it is never created.
fn print_daemon_identity(settings: &Settings, pass: &PassphraseSource) -> anyhow::Result<()> {
    let secret = existing_identity(&settings.daemon.identity, IdRole::Daemon, pass)?;
    print_identity(&secret, IdRole::Daemon);
    Ok(())
}

fn id_show(f: &FilesArgs, log: LogArgs, daemon: bool, all: bool) -> i32 {
    finish(
        "id show",
        (|| {
            let settings = Config::load(&file_paths(f))?.settings;
            let pass = PassphraseSource::from_env(
                f.passphrase_file.clone(),
                settings.unsafe_config_allowed,
            );
            if all {
                print_client_identity(f.identity.as_deref(), &settings, &pass)?;
                print_daemon_identity(&settings, &pass)?;
            } else if daemon {
                print_daemon_identity(&settings, &pass)?;
            } else {
                print_client_identity(f.identity.as_deref(), &settings, &pass)?;
                if has_daemon_identity(&settings) {
                    say!(
                        log,
                        "irsync: this machine also has a daemon identity; clients connect \
                         to the daemon, whose id irsync id list prints on its daemon line"
                    );
                }
            }
            Ok(())
        })(),
    )
}

/// `irsync id list`: one `ROLE ENDPOINTID` line per identity this
/// machine has, the client's first; `-v` adds the id in z-base-32. Makes none. A key that cannot be
/// looked at is an error, not an identity left out.
fn id_list(f: &FilesArgs, log: LogArgs) -> i32 {
    finish(
        "id list",
        (|| {
            let settings = Config::load(&file_paths(f))?.settings;
            let pass = PassphraseSource::from_env(
                f.passphrase_file.clone(),
                settings.unsafe_config_allowed,
            );
            let mut any = false;
            for role in [IdRole::Client, IdRole::Daemon, IdRole::Panel] {
                let key = id_path(f, &settings, role);
                let what = || format!("{} identity {}", role.label(), key.display());
                match key.symlink_metadata() {
                    Ok(_) => {
                        let secret =
                            irsync_engine::identity::load_identity_interactive(&key, &pass)
                                .with_context(what)?;
                        let id = irsync_engine::identity::id_text(&secret.public(), log.extra());
                        println!("{} {id}", role.label());
                        any = true;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e).with_context(what),
                }
            }
            if !any {
                eprintln!(
                    "irsync: no identity yet; `irsync id add` makes the client's, \
                     `irsync id add daemon` the daemon's"
                );
            }
            Ok(())
        })(),
    )
}

/// `server add`: the server `NAME`, set to dial `ID`.
fn server_add(a: &ServerAddArgs, log: LogArgs, paths: &Paths) -> anyhow::Result<()> {
    let id = parse_endpoint_id(&a.id).with_context(|| format!("ID {:?}", a.id))?;
    let flags = manage::servers::ServerFlags {
        relay: a.relay.clone(),
        address: (!a.address.is_empty()).then(|| a.address.clone()),
        parallel: a.parallel,
        reconnect: a
            .reconnect
            .as_deref()
            .map(|r| {
                irsync_engine::config::duration::parse(r)
                    .with_context(|| format!("--reconnect {r:?}"))
            })
            .transpose()?,
        dial_retries: a.dial_retries,
        dht: a.dht,
        dns: a.dns,
        mdns: a.mdns,
        pq_key_exchange: a.pq_key_exchange,
        ssh: None,
    };
    let line = manage::servers::add(paths, &a.name, id, &flags)?;
    say_out!(log, "{line}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The refusal names the platform it was checked for, so it stays right
    /// whichever platform lacks the feature; on Windows the text is the one
    /// `tests/windows.rs` and the port's design fix.
    #[test]
    fn a_refusal_names_the_platform_checked() {
        assert_eq!(
            not_available(Platform::Windows, "ssh onboarding"),
            "ssh onboarding is not available on Windows yet"
        );
        assert_eq!(
            not_available(Platform::Windows, "ssh setup"),
            "ssh setup is not available on Windows yet"
        );
        assert_eq!(
            not_available(Platform::Unix, "ssh setup"),
            "ssh setup is not available on Unix yet"
        );
    }

    /// Whether the filter `spec` lets `target` log at TRACE.
    fn filter_enables(spec: &str, target: &str) -> bool {
        use tracing_subscriber::layer::SubscriberExt;
        let sub = tracing_subscriber::registry().with(tracing_subscriber::EnvFilter::new(spec));
        tracing::subscriber::with_default(sub, || match target {
            "irsync::wire" => tracing::enabled!(target: "irsync::wire", tracing::Level::TRACE),
            "irsync_engine::session" => {
                tracing::enabled!(target: "irsync_engine::session", tracing::Level::TRACE)
            }
            "irsync_client::connect" => {
                tracing::enabled!(target: "irsync_client::connect", tracing::Level::TRACE)
            }
            "irsync_daemon::daemon" => {
                tracing::enabled!(target: "irsync_daemon::daemon", tracing::Level::TRACE)
            }
            "irsync_telemetry_sinks::init" => {
                tracing::enabled!(target: "irsync_telemetry_sinks::init", tracing::Level::TRACE)
            }
            "irsync_cli::program" => {
                tracing::enabled!(target: "irsync_cli::program", tracing::Level::TRACE)
            }
            _ => tracing::enabled!(target: "irsync::session", tracing::Level::TRACE),
        })
    }

    /// The log targets of the crates split out of `irsync`.
    const SPLIT_TARGETS: [&str; 5] = [
        "irsync_engine::session",
        "irsync_client::connect",
        "irsync_daemon::daemon",
        "irsync_telemetry_sinks::init",
        "irsync_cli::program",
    ];

    #[test]
    fn irsync_filters_cover_the_split_crates() {
        for spec in [
            "warn,irsync=info",
            "info,irsync=debug",
            "debug,irsync=trace,irsync::wire=off",
            "debug,irsync=trace",
        ] {
            let level_ok = spec.contains("irsync=trace");
            for target in SPLIT_TARGETS {
                assert_eq!(filter_enables(spec, target), level_ok, "{spec} {target}");
            }
        }
        for target in SPLIT_TARGETS {
            assert!(filter_enables("irsync=trace", target), "{target}");
        }
    }

    fn filter_enables_wire(spec: &str) -> bool {
        filter_enables(spec, "irsync::wire")
    }

    fn filter_enables_irsync_trace(spec: &str) -> bool {
        filter_enables(spec, "irsync::session")
    }

    #[test]
    fn wire_trace_only_at_five_v() {
        // log_default gets the sync's -v count minus one (run_sync).
        for v in 0..=3 {
            assert!(
                !filter_enables_wire(log_default(v, false)),
                "sync -v x{}",
                v + 1
            );
        }
        assert!(filter_enables_wire(log_default(4, false)));
        assert!(filter_enables_wire(log_default(9, false)));
        assert!(filter_enables_irsync_trace(log_default(3, false)));
    }

    #[test]
    fn plain_log_lines_while_only_warnings_show() {
        // Both take the sync's -v count minus one: plain up to -v, full
        // from -vv, where irsync's info lines start.
        for quiet in [false, true] {
            for v in 0..=5 {
                let warnings_alone = matches!(log_default(v, quiet), "warn" | "error");
                let plain = log_style(v, quiet) == LogStyle::Plain;
                assert_eq!(plain, warnings_alone, "v={v} quiet={quiet}");
            }
        }
    }

    #[test]
    fn daemon_counts_v_like_the_client() {
        let d = |v: u8| log_default(v.saturating_sub(1), false);
        assert_eq!(d(0), "warn");
        assert_eq!(d(2), "warn,irsync=info");
        assert!(!filter_enables_wire(d(4)));
        assert!(filter_enables_wire(d(5)));
    }

    fn out(max_delete: bool, errors: usize) -> Outcome {
        Outcome {
            max_delete_reached: max_delete,
            errors: (0..errors)
                .map(|_| (irsync_engine::fs::paths::RelPath::root(), "e".to_string()))
                .collect(),
            ..Outcome::default()
        }
    }

    /// `out`, with a source file that vanished during the sync.
    fn vanished(max_delete: bool, errors: usize) -> Outcome {
        Outcome {
            vanished: vec![irsync_engine::fs::paths::RelPath::new(b"v").unwrap()],
            ..out(max_delete, errors)
        }
    }

    #[test]
    fn exit_codes_rank_1_over_25_over_23_over_24_over_0() {
        assert_eq!(combine_exit_codes(&[out(false, 0)], 0, 1), 0);
        assert_eq!(combine_exit_codes(&[vanished(false, 0)], 0, 1), 24);
        assert_eq!(combine_exit_codes(&[out(false, 2)], 0, 1), 23);
        assert_eq!(combine_exit_codes(&[vanished(false, 2)], 0, 1), 23);
        assert_eq!(combine_exit_codes(&[out(true, 2)], 0, 1), 25);
        assert_eq!(combine_exit_codes(&[vanished(true, 0)], 0, 1), 25);
        // Several sources: one vanished a file, another synced cleanly.
        assert_eq!(
            combine_exit_codes(&[vanished(false, 0), out(false, 0)], 0, 2),
            24
        );
        assert_eq!(combine_exit_codes(&[vanished(false, 0)], 1, 3), 23);
        // Only counted: a daemon left the paths out of `vanished`.
        let omitted = Outcome {
            vanished_omitted: 3,
            ..out(false, 0)
        };
        assert_eq!(omitted.exit_code(), 24);
        assert_eq!(combine_exit_codes(&[omitted], 0, 1), 24);
        // Several sources: one failed, the rest synced.
        assert_eq!(combine_exit_codes(&[out(false, 0)], 1, 3), 23);
        assert_eq!(combine_exit_codes(&[out(true, 0)], 1, 3), 25);
        assert_eq!(combine_exit_codes(&[out(true, 1), out(false, 3)], 0, 2), 25);
        // Nothing got through.
        assert_eq!(combine_exit_codes(&[out(false, 0)], 2, 2), 1);
    }
}
