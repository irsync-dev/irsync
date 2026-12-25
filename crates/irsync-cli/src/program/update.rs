//! `irsync update [HOST]`: installs a newer irsync on this machine, or on a
//! server over ssh (ADR-0046 decision 5).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use irsync_engine::build_info::{build_id, BuildInfo, LONG_VERSION};
use irsync_engine::config::file::Config;
use irsync_engine::config::paths::{home_dir, state_dir};
use irsync_engine::identity::parse_endpoint_id;
use irsync_engine::platform::Platform;

use super::{file_paths, finish, offer};
use crate::cli::{FilesArgs, LogArgs, UpdateArgs};
use crate::ssh::{client, onboard, pair, release};
use crate::update::{judge, newest_stable, pick, Verdict, Version};

pub fn run(a: &UpdateArgs, log: LogArgs, files: &FilesArgs) -> i32 {
    finish(
        "update",
        match &a.host {
            Some(host) => server(a, host, log, files),
            None => here(a, log),
        },
    )
}

/// This irsync's version, and the version to install.
fn versions() -> anyhow::Result<(Version, Version)> {
    let mine = BuildInfo::current().version;
    let mine = Version::parse(&mine).with_context(|| format!("{mine} is not a version"))?;
    let stable = newest_stable(&release::list()?)
        .map_err(|e| anyhow!("GitHub's list of releases cannot be read: {e}"))?;
    let target = pick(&mine, stable);
    Ok((mine, target))
}

/// Asks before anything changes; an error unless the answer is yes.
fn confirm(what: &str, target: &Version, yes: bool) -> anyhow::Result<()> {
    match offer(&format!("{what}. Install irsync {target} there?"), yes) {
        Some(true) => Ok(()),
        Some(false) => bail!("{what}. Nothing was changed."),
        None => bail!(
            "{what}. There is no terminal to ask on whether to install irsync {target}: run it \
             again with --yes. Nothing was changed."
        ),
    }
}

/// Where the install script puts irsync on this machine.
fn installed_path() -> Option<PathBuf> {
    match Platform::CURRENT {
        Platform::Unix => Some(home_dir()?.join(".local/bin/irsync")),
        // Beside the state directory, in %LOCALAPPDATA%.
        Platform::Windows => Some(state_dir().parent()?.join(r"Programs\irsync\irsync.exe")),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn here(a: &UpdateArgs, log: LogArgs) -> anyhow::Result<()> {
    let me = std::env::current_exe().context("cannot find this irsync binary")?;
    let place = installed_path().context("this account has no home directory")?;
    let from_script = same_file(&me, &place);
    if !from_script && !a.force {
        bail!(
            "this irsync is {}, which the install script did not put there. Update it the way \
             you installed it (Homebrew, apt, dnf, winget, cargo). --force installs a second \
             irsync, {}. Nothing was changed.",
            me.display(),
            place.display()
        );
    }
    let (mine, target) = versions()?;
    if judge(Some(&mine), &target, true, a.force) == Verdict::UpToDate {
        say!(
            log,
            "irsync: this machine is up to date: it runs irsync {}, and no stable release is newer",
            *LONG_VERSION
        );
        return Ok(());
    }
    if target == mine && client::release_tag().is_none() {
        bail!(
            "this irsync ({}) is a development build: there is no release of it to install. \
             Nothing was changed.",
            *LONG_VERSION
        );
    }
    confirm(
        &format!("this machine runs irsync {}", *LONG_VERSION),
        &target,
        a.yes,
    )?;
    client::upgrade_this_machine(&target.to_string(), a.yes)?;
    say!(log, "irsync: updated irsync here to {target}");
    if !from_script {
        say!(
            log,
            "irsync: the irsync you ran is {}, not {}: make sure the new one comes first on your PATH",
            me.display(),
            place.display()
        );
    }
    Ok(())
}

fn server(a: &UpdateArgs, host: &str, log: LogArgs, files: &FilesArgs) -> anyhow::Result<()> {
    let config = Config::load(&file_paths(files))?;
    if config.servers.get(host).is_none() && parse_endpoint_id(host).is_ok() {
        bail!("update needs a server name or an ssh destination, not an EndpointId");
    }
    let t = pair::target(&config.servers, &config.clients, host)?;
    match &t.name {
        Some(name) => onboard::check(name, &t.dest)?,
        None => onboard::check_dest(&t.dest)?,
    }
    let (host, dest) = (&t.host, &t.dest);
    let (mine, target) = versions()?;
    let rsh = client::Rsh::from_opts(a.rsh.as_deref());
    let p = client::probe(&rsh, dest)?;
    let Some(there) = &p.installed else {
        bail!(
            "{host} has no irsync at ~/.local/bin/irsync to update. `irsync pair {host}` \
             installs it and sets the server up. Nothing was changed."
        );
    };
    let same_build = build_id(there) == build_id(&format!("irsync {}", *LONG_VERSION));
    match judge(
        Version::of_program(there).as_ref(),
        &target,
        same_build,
        a.force,
    ) {
        Verdict::Install => {}
        Verdict::UpToDate => {
            say!(log, "irsync: {host} is up to date: it runs {there}");
            return Ok(());
        }
        Verdict::Newer => bail!(
            "{host} runs {there}, newer than {target}, the version to install. --force installs \
             the older one. Nothing was changed."
        ),
    }
    // Its `irsync setup` would refuse the daemon after the files are in place.
    if p.root && p.info.as_ref().is_some_and(|i| i.daemon) {
        bail!(
            "the ssh account on {host} is root, and {}. Nothing was changed.",
            onboard::ROOT_ACCOUNT
        );
    }
    confirm(&format!("{host} runs {there}"), &target, a.yes)?;
    client::install_version(&rsh, dest, &p, &target.to_string())?;
    say!(log, "irsync: updated {host} from {there} to {target}");
    if target > mine {
        say!(
            log,
            "irsync: {host} is now newer than this irsync ({mine}): run `irsync update` here too, \
             or the two may not be able to talk"
        );
    }
    Ok(())
}
