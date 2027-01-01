//! The steps of the Windows service that need an admin (ADR-0071, 5):
//! copying the program, installing or removing the service, granting its
//! account the user's folders, and its firewall rule. Setup writes them
//! down as a [`Plan`]; run without admin rights, it asks Windows for an
//! elevated copy of itself (`irsync service-admin`), which shows the usual
//! prompt, carries the plan out and writes back what happened.
//!
//! The elevated copy may run as another account, an admin's, so the plan
//! holds everything that depends on the user: names, paths, folders.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail, Context};
use serde::{Deserialize, Serialize};

use irsync_engine::platform::service::{
    check_password, install_service, list_services, remove_service, run_as_admin,
    service_command_line, service_status, start_service, stop_service, wait_for_service,
    ServiceAccount, ServiceRunState, ServiceSpec, PROMPT_REFUSED,
};

use super::{copy_program, grant, is_ours, revoke, WAIT};

/// What the elevated copy is to do.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Plan {
    /// Install the service, replacing one of that name (`replace`), and
    /// start it.
    Install {
        name: String,
        display_name: String,
        description: String,
        program: OsString,
        args: Vec<OsString>,
        /// The virtual account, which `folders` are granted to.
        account: String,
        /// The user's account (`COMPUTER\\NAME`) to run as instead; its password
        /// is asked for by whoever carries the plan out, never written down.
        user: Option<String>,
        /// The SID of the user who sets the service up, who may then start
        /// and stop it without an admin.
        controller: String,
        folders: Vec<OsString>,
        replace: bool,
        log: OsString,
    },
    /// Stop and remove the service, and take its account's grants away.
    Remove {
        name: String,
        account: String,
        folders: Vec<OsString>,
    },
}

/// What happened: an error, or the services restarted on the new
/// program and the lines of what was left undone.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Done {
    pub error: Option<String>,
    pub restarted: Vec<String>,
    pub left: Vec<String>,
}

/// `ERROR_LOGON_FAILURE`: a wrong name or password.
const WRONG_PASSWORD: i32 = 1326;

/// Asks for the password of `account` (`COMPUTER\\NAME`) without showing it, and
/// checks it with Windows: three tries.
fn ask_password(account: &str) -> anyhow::Result<String> {
    // LogonUserW takes the name alone, on this machine.
    let bare = account.rsplit('\\').next().unwrap_or(account);
    let check = |p: &str| check_password(bare, p);
    #[cfg(feature = "test-hooks")]
    if let Ok(p) = std::env::var("IRSYNC_TEST_SERVICE_PASSWORD") {
        check(&p).with_context(|| format!("checking {bare}'s password"))?;
        return Ok(p);
    }
    for _ in 0..3 {
        let p = rpassword::prompt_password(format!(
            "The password of {bare}, which the irsync daemon's service runs as: "
        ))
        .context("asking for the password, which needs a terminal")?;
        match check(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.raw_os_error() == Some(WRONG_PASSWORD) => {
                eprintln!("That password is wrong.");
            }
            Err(e) => return Err(anyhow!(e).context(format!("checking {bare}'s password"))),
        }
    }
    bail!("the password of {bare} was wrong three times; nothing changed")
}

/// Restarts every other irsync service that runs `program`, which was
/// just replaced, so it runs the new build (ADR-0071, 7). Returns their
/// names; what failed goes to `left`.
fn restart_others(me: &str, program: &Path, left: &mut Vec<String>) -> Vec<String> {
    let names = match list_services() {
        Ok(n) => n,
        Err(e) => {
            left.push(format!(
                "could not look for other irsync services to restart: {e:#}"
            ));
            return Vec::new();
        }
    };
    let mut restarted = Vec::new();
    for n in names
        .into_iter()
        .filter(|n| n != me && n.to_ascii_lowercase().starts_with("irsync"))
    {
        let ours = service_command_line(&n)
            .ok()
            .flatten()
            .is_some_and(|l| is_ours(&l, program));
        let running = matches!(
            service_status(&n),
            Ok(Some(s)) if s.state == ServiceRunState::Running
        );
        if !ours || !running {
            continue;
        }
        match stop_service(&n, WAIT).and_then(|_| start_service(&n)) {
            Ok(()) => restarted.push(n),
            Err(e) => left.push(format!(
                "could not restart the service {n} on the new program: {e:#}; it runs \
                 the old one until it restarts"
            )),
        }
    }
    restarted
}

/// The firewall rule's name: the service's.
fn rule(name: &str) -> String {
    format!("name={name}")
}

/// Runs `netsh advfirewall firewall` with `args`.
fn netsh(args: &[&str]) -> anyhow::Result<()> {
    let out = Command::new("netsh")
        .args(["advfirewall", "firewall"])
        .args(args)
        .output()
        .context("running netsh")?;
    if !out.status.success() {
        bail!(
            "netsh {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout).trim()
        );
    }
    Ok(())
}

/// Lets the service `name`, and nothing else, receive UDP on every kind of
/// network, public ones too: a service has no desktop, so Windows never
/// asks (ADR-0071, 6).
fn open_firewall(name: &str) -> anyhow::Result<()> {
    let _ = netsh(&["delete", "rule", &rule(name)]);
    netsh(&[
        "add",
        "rule",
        &rule(name),
        "dir=in",
        "action=allow",
        "protocol=UDP",
        &format!("service={name}"),
        "profile=any",
        "description=Set up by irsync setup: lets this irsync daemon receive connections.",
    ])
}

/// Whether the service `name` has its firewall rule.
pub fn has_firewall_rule(name: &str) -> bool {
    netsh(&["show", "rule", &rule(name)]).is_ok()
}

/// Carries `plan` out, with this process's rights.
pub fn apply(plan: &Plan) -> anyhow::Result<Done> {
    let mut done = Done::default();
    let left = &mut done.left;
    match plan {
        Plan::Install {
            name,
            display_name,
            description,
            program,
            args,
            account,
            user,
            controller,
            folders,
            replace,
            log,
        } => {
            let program = Path::new(program);
            // Asked first, so a wrong one changes nothing.
            let run_as = match user {
                Some(u) => ServiceAccount::User {
                    name: u.clone(),
                    password: ask_password(u)?,
                },
                None => ServiceAccount::Virtual,
            };
            // Before the service goes, so a copy that fails changes nothing:
            // the old program is only renamed, which a running one allows.
            let replaced = copy_program(program)?;
            if *replace {
                remove_service(name, WAIT)?;
            }
            install_service(&ServiceSpec {
                name,
                display_name,
                description,
                program,
                args: args.clone(),
                account: run_as,
                controller: Some(controller),
            })?;
            for dir in folders.iter().map(Path::new) {
                grant(dir, account)
                    .with_context(|| format!("letting {account} use {}", dir.display()))?;
            }
            if let Err(e) = open_firewall(name) {
                left.push(format!(
                    "could not add the firewall rule {name}: {e:#}; clients on other \
                     machines may not reach the daemon"
                ));
            }
            start_service(name)?;
            if let Err(e) = wait_for_service(name, ServiceRunState::Running, WAIT) {
                bail!(
                    "{e:#}; see {} and the System event log",
                    Path::new(log).display()
                );
            }
            if replaced {
                done.restarted = restart_others(name, program, left);
            }
        }
        Plan::Remove {
            name,
            account,
            folders,
        } => {
            remove_service(name, WAIT)?;
            for dir in folders.iter().map(Path::new) {
                if let Err(e) = revoke(dir, account) {
                    left.push(format!(
                        "could not take {account}'s access to {} away: {e:#}",
                        dir.display()
                    ));
                }
            }
            let _ = netsh(&["delete", "rule", &rule(name)]);
        }
    }
    Ok(done)
}

/// `irsync service-admin`: reads the plan in `plan`, carries it out and
/// writes what happened to `result`. The exit code says only whether the
/// result was written.
pub fn run_files(plan: &Path, result: &Path) -> i32 {
    let done = match std::fs::read(plan)
        .map_err(anyhow::Error::from)
        .and_then(|b| Ok(serde_json::from_slice::<Plan>(&b)?))
    {
        Ok(p) => apply(&p).unwrap_or_else(|e| Done {
            error: Some(format!("{e:#}")),
            ..Done::default()
        }),
        Err(e) => Done {
            error: Some(format!("reading {}: {e:#}", plan.display())),
            ..Done::default()
        },
    };
    match serde_json::to_vec(&done).map(|b| std::fs::write(result, b)) {
        Ok(Ok(())) => 0,
        _ => 1,
    }
}

/// Without a desktop, as over ssh, Windows cannot show its prompt.
fn has_desktop() -> bool {
    std::env::var_os("SSH_CONNECTION").is_none() && std::env::var_os("SSH_CLIENT").is_none()
}

/// The message for when this needs an admin and cannot ask for one.
fn need_admin() -> anyhow::Error {
    anyhow!(
        "setting up the daemon as a Windows service needs an admin, and Windows cannot \
         ask for one without a desktop: run irsync setup again from a terminal opened \
         with \"Run as administrator\" (or as an admin over ssh), or add --no-service to \
         run it in the background until you sign out"
    )
}

/// In a test build, `IRSYNC_TEST_ELEVATE=spawn` runs the elevated copy as
/// a plain child, so a test goes through the plan file without a prompt.
fn spawn_instead() -> bool {
    #[cfg(feature = "test-hooks")]
    {
        std::env::var_os("IRSYNC_TEST_ELEVATE").is_some_and(|v| v == "spawn")
    }
    #[cfg(not(feature = "test-hooks"))]
    {
        false
    }
}

/// Carries `plan` out: here when this process is an admin's, else in an
/// elevated copy of this program, which Windows asks the user for.
pub fn carry_out(plan: &Plan) -> anyhow::Result<Done> {
    let spawn = spawn_instead();
    if !spawn && irsync_engine::platform::service::is_elevated() {
        return apply(plan);
    }
    if !spawn && !has_desktop() {
        return Err(need_admin());
    }
    let exe = std::env::current_exe().context("finding this executable")?;
    let dir = tempfile::Builder::new()
        .prefix("irsync-admin-")
        .tempdir()
        .context("making a folder for the elevated copy")?;
    let (plan_file, result_file): (PathBuf, PathBuf) =
        (dir.path().join("plan.json"), dir.path().join("result.json"));
    std::fs::write(&plan_file, serde_json::to_vec(plan)?)
        .with_context(|| format!("writing {}", plan_file.display()))?;
    let args: Vec<OsString> = vec![
        "service-admin".into(),
        "--plan".into(),
        plan_file.clone().into(),
        "--result".into(),
        result_file.clone().into(),
    ];
    let code = if spawn {
        Command::new(&exe)
            .args(&args)
            .status()
            .context("running the elevated copy")?
            .code()
            .unwrap_or(-1) as u32
    } else {
        // A copy that asks for a password needs its window.
        let asks = matches!(plan, Plan::Install { user: Some(_), .. });
        if asks {
            eprintln!(
                "Windows asks for an admin's rights; then a window asks for your password, \
                 for the daemon's service."
            );
        }
        match run_as_admin(&exe, &args, asks) {
            Ok(c) => c,
            Err(e) if e.raw_os_error() == Some(PROMPT_REFUSED) => {
                bail!("Windows' admin prompt was turned down; the daemon was not set up as a service, nothing changed")
            }
            Err(e) => return Err(anyhow!(e).context("asking Windows for an admin's rights")),
        }
    };
    let mut done: Done = match std::fs::read(&result_file) {
        Ok(b) => serde_json::from_slice(&b).context("reading what the elevated copy did")?,
        Err(_) => bail!("the elevated copy of irsync exited with {code} and said nothing"),
    };
    match done.error.take() {
        Some(e) => Err(anyhow!(e)),
        None => Ok(done),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_survives_the_file() {
        let plan = Plan::Remove {
            name: "irsync-a b".into(),
            account: "NT SERVICE\\irsync-a b".into(),
            folders: vec![OsString::from("C:\\x y\\z")],
        };
        let back: Plan = serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
        assert_eq!(format!("{back:?}"), format!("{plan:?}"));
    }
}
