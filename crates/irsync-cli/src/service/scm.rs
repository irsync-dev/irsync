//! The daemon as a Windows service (ADR-0071, ADR-0074): installed through
//! Windows' service manager, run by its own virtual account
//! `NT SERVICE\\irsync-USER`, from a copy of this program in
//! `%ProgramFiles%\\irsync`. The service reads the user's own config and
//! state, which setup grants its account, and every export folder.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context};

use irsync_daemon::daemon_lock::LockInfo;
use irsync_engine::build_info::LONG_VERSION;
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::Paths;
use irsync_engine::platform::service::{
    current_user_sid, service_account_name, service_command_line, service_status, ServiceRunState,
};

use crate::cli::ServiceAccountChoice;

pub mod admin;

use super::daemon::DaemonOutcome;
use super::{ServiceOutcome, MARKER};

/// How long a service gets to start or to stop.
const WAIT: Duration = Duration::from_secs(60);

/// The service's name: `irsync-` and this user's name, with what Windows
/// does not take in a service name (`/`, `\\`, spaces and the like)
/// replaced by `-`.
pub fn service_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    name_for(&user)
}

fn name_for(user: &str) -> String {
    let clean: String = user
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if clean.is_empty() {
        "irsync".to_string()
    } else {
        format!("irsync-{clean}")
    }
}

/// Its virtual account, as Windows names it in a grant.
fn virtual_name(name: &str) -> String {
    format!(r"NT SERVICE\{name}")
}

/// Where the service's program lives: `%ProgramFiles%\\irsync\\irsync.exe`.
pub fn program_path() -> anyhow::Result<PathBuf> {
    let base = std::env::var_os("ProgramFiles")
        .filter(|p| !p.is_empty())
        .context("the ProgramFiles variable is not set")?;
    Ok(Path::new(&base).join("irsync").join("irsync.exe"))
}

/// Whether the command line `line` of a service is one irsync set up: it
/// runs `service-daemon` from `program`.
fn is_ours(line: &std::ffi::OsStr, program: &Path) -> bool {
    let line = line.to_string_lossy().to_lowercase();
    let program = program.to_string_lossy().to_lowercase();
    line.contains(&program) && line.contains(" service-daemon ")
}

/// The service irsync set up for this user, if there is one: its name.
pub fn installed() -> bool {
    if !allowed() {
        return false;
    }
    let (name, Ok(program)) = (service_name(), program_path()) else {
        return false;
    };
    matches!(service_command_line(&name), Ok(Some(line)) if is_ours(&line, &program))
}

/// What setup says the service is, in `irsync show`: its name, whether it
/// is irsync's, whether it runs, the program it runs.
pub struct Found {
    pub name: String,
    pub command_line: Option<OsString>,
    pub ours: bool,
    pub state: Option<ServiceRunState>,
    pub exit_code: Option<u32>,
}

/// Looks the service up, changing nothing.
pub fn find() -> anyhow::Result<Found> {
    if !allowed() {
        bail!("Windows' service manager is off in this test build");
    }
    let name = service_name();
    let program = program_path()?;
    let command_line = service_command_line(&name)?;
    let status = service_status(&name)?;
    Ok(Found {
        ours: command_line
            .as_deref()
            .is_some_and(|l| is_ours(l, &program)),
        command_line,
        state: status.map(|s| s.state),
        exit_code: status.map(|s| s.exit_code),
        name,
    })
}

/// Makes sure `program` is this executable, copying it there when it is
/// not, and says whether it did.
fn copy_program(program: &Path) -> anyhow::Result<bool> {
    let exe = std::env::current_exe().context("finding this executable")?;
    let new = std::fs::read(&exe).with_context(|| format!("reading {}", exe.display()))?;
    if std::fs::read(program).is_ok_and(|old| old == new) {
        return Ok(false);
    }
    replace_program(program, &new)?;
    Ok(true)
}

/// Writes `new` as `program`. A program in use by a running service
/// cannot be replaced, but it can be renamed: the old one goes aside first,
/// to `irsync.exe.old`. An old one from an earlier upgrade is deleted,
/// unless a service still runs it (one that could not be restarted, say):
/// Windows keeps that file, and this one gets a number, `irsync.exe.old.1`.
fn replace_program(program: &Path, new: &[u8]) -> anyhow::Result<()> {
    let dir = program.parent().context("the program has no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    if program.exists() {
        let old = program.with_extension("exe.old");
        let numbered = |n: u32| {
            let mut name = old.clone().into_os_string();
            name.push(format!(".{n}"));
            PathBuf::from(name)
        };
        // Delete the old ones that nothing runs any more.
        let prefix = old
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let ours = name.strip_prefix(&prefix).is_some_and(|rest| {
                rest.is_empty()
                    || rest
                        .strip_prefix('.')
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            });
            if ours {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        // Far more numbers than there are services that could each hold one.
        let aside = std::iter::once(old.clone())
            .chain((1..1000).map(numbered))
            .find(|n| n.symlink_metadata().is_err())
            .with_context(|| format!("finding a free name beside {}", old.display()))?;
        std::fs::rename(program, &aside)
            .with_context(|| format!("moving {} aside", program.display()))?;
    }
    std::fs::write(program, new).with_context(|| format!("writing {}", program.display()))?;
    Ok(())
}

/// Gives `who` the right to change `dir` and what is in it, now and
/// later, with `icacls`.
fn grant(dir: &Path, who: &str) -> anyhow::Result<()> {
    icacls(dir, &["/grant", &format!("{who}:(OI)(CI)M"), "/Q"])
}

/// Takes the grants of `who` on `dir` away again.
fn revoke(dir: &Path, who: &str) -> anyhow::Result<()> {
    icacls(dir, &["/remove:g", who, "/Q"])
}

fn icacls(dir: &Path, args: &[&str]) -> anyhow::Result<()> {
    let out = Command::new("icacls")
        .arg(dir)
        .args(args)
        .output()
        .context("running icacls")?;
    if !out.status.success() {
        bail!(
            "icacls {} {}: {}",
            dir.display(),
            args.join(" "),
            String::from_utf8_lossy(&out.stdout).trim()
        );
    }
    Ok(())
}

/// The folders the service needs: the config's, the state, and each
/// export's that exists.
fn folders(paths: &Paths, state: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(dir) = paths.config.parent().filter(|d| !d.as_os_str().is_empty()) {
        v.push(dir.to_path_buf());
    }
    v.push(state.to_path_buf());
    if let Ok(c) = Config::load(paths) {
        // The daemon's key, which need not be beside the config.
        if let Some(dir) = c.settings.daemon.identity.parent() {
            v.push(dir.to_path_buf());
        }
        v.extend(
            c.exports
                .exports
                .values()
                .map(|e| e.path.clone())
                .filter(|p| p.is_dir()),
        );
    }
    v.sort();
    v.dedup();
    v
}

/// Whether to use Windows' service manager at all. Always in a real
/// build; in a test build only where `IRSYNC_TEST_SERVICE=1` allows it,
/// so a test never touches the machine's real services, as on Unix
/// (`IRSYNC_TEST_SERVICE_BIN_DIR`).
pub fn allowed() -> bool {
    if !irsync_engine::platform::service::SERVICES {
        return false;
    }
    #[cfg(feature = "test-hooks")]
    {
        std::env::var_os("IRSYNC_TEST_SERVICE").is_some_and(|v| v == "1")
    }
    #[cfg(not(feature = "test-hooks"))]
    {
        true
    }
}

/// Whether `account`, as the service manager names it, is a service's
/// own virtual account (`NT SERVICE\\NAME`).
fn is_virtual(account: &str) -> bool {
    account.to_ascii_lowercase().starts_with("nt service\\")
}

/// This user's account as the service manager takes it, `COMPUTER\\NAME`
/// (Windows' account lookup does not take `.\\NAME`), for
/// `--service-account=user`: this computer's own accounts and Microsoft
/// accounts only, whose domain is the computer.
fn user_account() -> anyhow::Result<String> {
    let computer = std::env::var("COMPUTERNAME").context("finding this computer's name")?;
    #[cfg(feature = "test-hooks")]
    if let Ok(u) = std::env::var("IRSYNC_TEST_SERVICE_USER") {
        return Ok(format!("{computer}\\{u}"));
    }
    let user = std::env::var("USERNAME").context("finding your user name")?;
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    if !domain.eq_ignore_ascii_case(&computer) {
        bail!(
            "--service-account=user works with this computer's own accounts and Microsoft \
             accounts, and {domain}\\{user} is a domain account: leave the flag out, and \
             the daemon runs as an account of its own"
        );
    }
    Ok(format!("{computer}\\{user}"))
}

/// The SID of the user who sets the service up, and may then start and
/// stop it without an admin (ADR-0071, 2): the elevated copy may run as
/// another account, so it is told.
fn controller() -> anyhow::Result<String> {
    #[cfg(feature = "test-hooks")]
    if let Ok(u) = std::env::var("IRSYNC_TEST_SERVICE_USER") {
        let computer = std::env::var("COMPUTERNAME").context("finding this computer's name")?;
        return irsync_engine::platform::service::account_sid(&format!("{computer}\\{u}"));
    }
    current_user_sid()
}

/// The name of a service this user's would have, when one is there that
/// irsync did not set up.
pub fn foreign() -> anyhow::Result<Option<String>> {
    let name = service_name();
    let program = program_path()?;
    Ok(service_command_line(&name)?
        .filter(|l| !is_ours(l, &program))
        .map(|_| name))
}

/// Gets this user's daemon running as the Windows service, for the config
/// `config` (in full) and the state `state`. A service that runs this
/// build is left alone, or restarted when `reload` (Windows has no other
/// way to re-read the settings). A daemon running outside the service is
/// left alone. A service of that name irsync did not set up must have
/// been ruled out ([`foreign`]).
pub fn run(
    paths: &Paths,
    config: &Path,
    state: &Path,
    log: &Path,
    choice: Option<ServiceAccountChoice>,
    reload: bool,
    lock: Option<LockInfo>,
) -> anyhow::Result<(DaemonOutcome, ServiceOutcome)> {
    let name = service_name();
    let program = program_path()?;
    let line = service_command_line(&name)?;
    let running = matches!(
        service_status(&name)?,
        Some(s) if s.state == ServiceRunState::Running
    );
    if let Some(i) = lock.as_ref() {
        if !running || i.exe != program {
            // A daemon started some other way holds the lock: the service
            // could not take it.
            return Ok((
                DaemonOutcome::Foreign {
                    exe: i.exe.clone(),
                    version: i.version.clone(),
                },
                ServiceOutcome::NotTouched,
            ));
        }
    }
    let exe = std::env::current_exe().context("finding this executable")?;
    let same_program = std::fs::read(&exe)
        .ok()
        .zip(std::fs::read(&program).ok())
        .is_some_and(|(a, b)| a == b);
    let current = lock
        .as_ref()
        .is_some_and(|i| i.version == *LONG_VERSION && same_program);
    // Who it runs as: as asked, else as before, else its virtual account.
    let existing = service_account_name(&name)?;
    let as_user = match choice {
        Some(ServiceAccountChoice::User) => true,
        Some(ServiceAccountChoice::Virtual) => false,
        None => existing.as_deref().is_some_and(|a| !is_virtual(a)),
    };
    let same_account = existing
        .as_deref()
        .is_some_and(|a| is_virtual(a) != as_user);
    if running && current && !reload && same_account {
        // An export added since needs its grant (ADR-0074). The user owns
        // these folders, so this needs no admin; icacls keeps a grant
        // that is there already.
        if !as_user {
            let who = virtual_name(&name);
            for dir in folders(paths, state) {
                if let Err(e) = grant(&dir, &who) {
                    eprintln!(
                        "irsync: warning: could not let {who} use {}: {e:#}",
                        dir.display()
                    );
                }
            }
        }
        return Ok((DaemonOutcome::Running, ServiceOutcome::WindowsService(name)));
    }
    let user = if as_user { Some(user_account()?) } else { None };
    let mut args: Vec<OsString> = vec![
        "service-daemon".into(),
        "-vv".into(),
        "--config".into(),
        config.into(),
        "--log-file".into(),
        log.into(),
    ];
    // The service's account has folders of its own; the daemon's key and
    // state are in this user's (ADR-0074).
    for (flag, var) in [
        ("--appdata", "APPDATA"),
        ("--local-appdata", "LOCALAPPDATA"),
    ] {
        if let Some(dir) = std::env::var_os(var).filter(|d| !d.is_empty()) {
            args.push(flag.into());
            args.push(dir);
        }
    }
    irsync_engine::fs::private::create_dir_all(state)
        .with_context(|| format!("creating {}", state.display()))?;
    // The user's own account reads the user's folders already.
    let grants = if user.is_some() {
        Vec::new()
    } else {
        folders(paths, state).into_iter().map(Into::into).collect()
    };
    let done = admin::carry_out(&admin::Plan::Install {
        display_name: format!(
            "irsync daemon ({})",
            std::env::var("USERNAME").unwrap_or_default()
        ),
        description: format!(
            "{MARKER} setup. Serves this user's irsync exports to the clients they are granted to."
        ),
        program: program.into(),
        args,
        account: virtual_name(&name),
        user,
        controller: controller()?,
        folders: grants,
        replace: line.is_some(),
        log: log.into(),
        name: name.clone(),
    })?;
    for n in done.restarted {
        eprintln!("irsync: restarted the service {n}, which ran the old program");
    }
    for l in done.left {
        eprintln!("irsync: warning: {l}");
    }
    let outcome = match lock {
        Some(i) => DaemonOutcome::Restarted {
            old_version: i.version,
        },
        None => DaemonOutcome::Started,
    };
    Ok((outcome, ServiceOutcome::WindowsService(name)))
}

/// What [`remove`] did.
#[derive(Default)]
pub struct Removed {
    /// The service ran, and was stopped.
    pub stopped: bool,
    /// The service irsync set up, now removed.
    pub service: Option<String>,
    /// What was left alone, one line each.
    pub left: Vec<String>,
}

/// Stops and removes this user's service, and takes its account's grants
/// away. One irsync did not set up is left alone. The program in Program
/// Files stays: another user's service may run it.
pub fn remove(paths: &Paths, state: &Path) -> anyhow::Result<Removed> {
    let mut r = Removed::default();
    let name = service_name();
    let program = program_path()?;
    let Some(line) = service_command_line(&name)? else {
        return Ok(r);
    };
    if !is_ours(&line, &program) {
        r.left.push(format!(
            "the Windows service {name} was not set up by irsync; left it alone"
        ));
        return Ok(r);
    }
    r.stopped = matches!(
        service_status(&name)?,
        Some(s) if s.state != ServiceRunState::Stopped
    );
    // Only its virtual account was granted folders.
    let virtual_account = service_account_name(&name)?.is_some_and(|a| is_virtual(&a));
    let grants = if virtual_account {
        folders(paths, state).into_iter().map(Into::into).collect()
    } else {
        Vec::new()
    };
    r.left.extend(
        admin::carry_out(&admin::Plan::Remove {
            name: name.clone(),
            account: virtual_name(&name),
            folders: grants,
        })?
        .left,
    );
    r.service = Some(name);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder stands in for an old program that still runs: like it, it
    /// cannot be deleted as a file, and nothing can be moved onto it.
    #[test]
    fn an_old_program_still_in_use_does_not_stop_the_next_one() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("irsync.exe");
        std::fs::write(&program, b"second").unwrap();
        let in_use = dir.path().join("irsync.exe.old");
        std::fs::create_dir(&in_use).unwrap();

        replace_program(&program, b"third").unwrap();
        assert_eq!(std::fs::read(&program).unwrap(), b"third");
        assert!(in_use.is_dir());
        assert_eq!(
            std::fs::read(dir.path().join("irsync.exe.old.1")).unwrap(),
            b"second"
        );

        // The next one clears what it can and takes the first free name.
        replace_program(&program, b"fourth").unwrap();
        assert_eq!(std::fs::read(&program).unwrap(), b"fourth");
        assert_eq!(
            std::fs::read(dir.path().join("irsync.exe.old.1")).unwrap(),
            b"third"
        );
        assert!(!dir.path().join("irsync.exe.old.2").exists());
    }

    #[test]
    fn old_programs_nothing_runs_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("irsync.exe");
        std::fs::write(&program, b"second").unwrap();
        std::fs::write(dir.path().join("irsync.exe.old"), b"first").unwrap();
        std::fs::write(dir.path().join("irsync.exe.old.3"), b"zeroth").unwrap();
        std::fs::write(dir.path().join("irsync.exe.older"), b"not ours").unwrap();

        replace_program(&program, b"third").unwrap();
        assert_eq!(std::fs::read(&program).unwrap(), b"third");
        assert_eq!(
            std::fs::read(dir.path().join("irsync.exe.old")).unwrap(),
            b"second"
        );
        assert!(!dir.path().join("irsync.exe.old.3").exists());
        assert!(dir.path().join("irsync.exe.older").exists());
    }

    #[test]
    fn the_first_program_needs_nothing_moved() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("sub").join("irsync.exe");
        replace_program(&program, b"first").unwrap();
        assert_eq!(std::fs::read(&program).unwrap(), b"first");
        assert!(!dir.path().join("sub").join("irsync.exe.old").exists());
    }

    #[test]
    fn service_names_keep_what_windows_takes() {
        assert_eq!(name_for("mike"), "irsync-mike");
        assert_eq!(name_for("Jo Ann"), "irsync-Jo-Ann");
        assert_eq!(name_for(r"a\b/c"), "irsync-a-b-c");
        assert_eq!(name_for(""), "irsync");
    }

    #[test]
    fn virtual_accounts_are_told_from_users() {
        assert!(is_virtual("NT SERVICE\\irsync-mike"));
        assert!(is_virtual("nt service\\irsync"));
        assert!(!is_virtual(".\\mike"));
        assert!(!is_virtual("LocalSystem"));
    }

    #[test]
    fn ours_runs_service_daemon_from_the_program() {
        let program = Path::new(r"C:\Program Files\irsync\irsync.exe");
        let line = r#""C:\Program Files\irsync\irsync.exe" service-daemon -vv --config x"#;
        assert!(is_ours(line.as_ref(), program));
        let other = r#""C:\Tools\irsync.exe" service-daemon -vv"#;
        assert!(!is_ours(other.as_ref(), program));
        let daemon = r#""C:\Program Files\irsync\irsync.exe" daemon"#;
        assert!(!is_ours(daemon.as_ref(), program));
    }
}
