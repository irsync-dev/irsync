//! The client side of SSH onboarding: drive the server through the system
//! `ssh` (or `--rsh` / `IRSYNC_RSH`). irsync has no SSH code of its own.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use iroh::EndpointId;

use super::compat::Info;
use super::onboard::SetupFlags;
use super::payload::{Contents, Packed, Staged};
use super::release;
use super::setup::Limited;
use super::setup::SetupReport;
use irsync_engine::build_info::{build_id, BuildInfo, BUILD_ID_SED, LONG_VERSION};
use irsync_engine::config::names::short_host_name;
use irsync_engine::platform::Platform;

/// irsync on the server, relative to the remote home: where the release
/// installer puts it.
pub const REMOTE_BIN: &str = ".local/bin/irsync";

/// Where the book explains the setup without ssh.
const BY_HAND_URL: &str = "https://irsync.org/book/tutorial/first-sync#set-the-server-up-by-hand";

/// Printed first by the probe so a login banner before it can be ignored.
const PROBE_MARKER: &str = "irsync-probe";

/// Marks each line of `ssh-info` in the probe's reply.
const INFO_PREFIX: &str = "i.";

#[cfg(feature = "test-hooks")]
static EXE_OVERRIDE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Copy this binary instead of `current_exe()` (tests run as another binary).
#[cfg(feature = "test-hooks")]
pub fn set_exe_override(path: PathBuf) {
    *EXE_OVERRIDE.lock().unwrap() = Some(path);
}

fn exe_path() -> Result<PathBuf> {
    #[cfg(feature = "test-hooks")]
    if let Some(p) = EXE_OVERRIDE.lock().unwrap().clone() {
        return Ok(p);
    }
    std::env::current_exe().context("cannot find this irsync binary")
}

/// The remote shell command line, split like rsync's `-e`.
#[derive(Debug, Clone)]
pub struct Rsh {
    argv: Vec<String>,
}

impl Rsh {
    /// The flag, else `IRSYNC_RSH`, else `ssh`.
    pub fn from_opts(flag: Option<&str>) -> Rsh {
        let env = std::env::var("IRSYNC_RSH").ok();
        let text = flag
            .map(str::to_owned)
            .or(env)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "ssh".to_owned());
        Rsh {
            argv: text.split_ascii_whitespace().map(str::to_owned).collect(),
        }
    }

    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    /// `argv… dest remote_cmd`. The child inherits stdin, stdout and stderr
    /// unless the caller overrides them: `probe` and `ensure_installed` leave
    /// stderr on the terminal so password and host-key prompts and ssh's own
    /// errors show live; `probe` and `run_setup` capture stdout; `run_setup`
    /// also captures stderr; `ensure_installed` feeds the packed files on stdin.
    /// `remote_cmd` is fixed text built by irsync, plus
    /// an EndpointId and a hex-encoded name; it never contains user input. It is sh syntax, and
    /// the login shell may be fish or tcsh, so it is handed to `/bin/sh`
    /// whole: `exec /bin/sh -c '…'` reads the same in all of them.
    fn command(&self, dest: &str, remote_cmd: &str) -> Command {
        let mut c = Command::new(&self.argv[0]);
        c.args(&self.argv[1..])
            .arg(dest)
            .arg(format!("exec /bin/sh -c {}", sh_quote(remote_cmd)));
        c
    }
}

/// `s` in single quotes for sh. fish and tcsh read it the same as long as
/// it holds no `\` or `'` (fish treats `\\` and `\'` specially inside
/// quotes, and irsync's remote commands use neither).
fn sh_quote(s: &str) -> String {
    debug_assert!(!s.contains(['\\', '\'']), "{s}");
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub os: Option<&'static str>,
    pub arch: Option<&'static str>,
    /// First line of `~/REMOTE_BIN --version`, if any.
    pub installed: Option<String>,
    /// The ssh user is root (`id -u` is 0).
    pub root: bool,
    /// The server's short host name (`uname -n`), when it can be a server name.
    pub hostname: Option<String>,
    /// What `~/REMOTE_BIN ssh-info` says it speaks; `None` when there is no
    /// irsync there, or one too old to say (it counts as older).
    pub info: Option<Info>,
}

/// Map `uname -sm` output to the names `std::env::consts` uses.
pub fn parse_uname(line: &str) -> (Option<&'static str>, Option<&'static str>) {
    let mut it = line.split_ascii_whitespace();
    let os = match it.next() {
        Some("Linux") => Some("linux"),
        Some("Darwin") => Some("macos"),
        Some("FreeBSD") => Some("freebsd"),
        _ => None,
    };
    let arch = match it.next() {
        Some("x86_64" | "amd64") => Some("x86_64"),
        Some("aarch64" | "arm64") => Some("aarch64"),
        _ => None,
    };
    (os, arch)
}

/// One SSH call: the server's platform and the installed version.
pub fn probe(rsh: &Rsh, dest: &str) -> Result<Probe> {
    // The marker lets us skip any banner a noisy login shell prints first.
    // Each answer has its own label, so one that comes back empty (a
    // missing or silent command) cannot be taken for the next.
    let cmd = format!(
        "echo {PROBE_MARKER}; echo \"u=$(id -u 2>/dev/null)\"; \
         echo \"s=$(uname -sm 2>/dev/null)\"; echo \"n=$(uname -n 2>/dev/null)\"; \
         echo \"v=$(\"$HOME/{REMOTE_BIN}\" --version 2>/dev/null)\"; \
         \"$HOME/{REMOTE_BIN}\" ssh-info 2>/dev/null | sed \"s/^/{INFO_PREFIX}/\"; :"
    );
    let out = rsh
        .command(dest, &cmd)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| format!("cannot run {}", rsh.argv[0]))?;
    if !out.status.success() {
        bail!("cannot reach {dest} over {} ({})", rsh.argv[0], out.status);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let all: Vec<&str> = text.lines().collect();
    let Some(at) = all.iter().rposition(|l| l.trim() == PROBE_MARKER) else {
        bail!(
            "unexpected reply from {dest} (no probe marker): {}",
            text.trim()
        );
    };
    // The first line with each label; a multi-line answer only counts
    // for its first line.
    let reply = &all[at + 1..];
    let answer = |label: &str| {
        reply
            .iter()
            .find_map(|l| l.strip_prefix(label))
            .map(str::trim)
            .unwrap_or("")
    };
    let root = answer("u=") == "0";
    let (os, arch) = parse_uname(answer("s="));
    let hostname = short_host_name(answer("n="));
    let installed = Some(answer("v="))
        .filter(|l| !l.is_empty())
        .map(str::to_owned);
    // An answer that cannot be read is taken as no answer: an older irsync.
    let info_text: String = reply
        .iter()
        .filter_map(|l| l.strip_prefix(INFO_PREFIX))
        .map(|l| format!("{l}\n"))
        .collect();
    let info = Info::parse(&info_text).ok();
    Ok(Probe {
        os,
        arch,
        installed,
        root,
        hostname,
        info,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    /// Nothing was installed: the irsync there was kept.
    Current,
    /// This machine's own files, copied over.
    Copied {
        replaced: Option<String>,
        contents: Contents,
    },
    /// The release, downloaded and installed by the server itself with the
    /// release's own installer.
    Fetched { replaced: Option<String> },
    /// The release files for `platform` ("linux aarch64"), downloaded
    /// here and copied over.
    Downloaded {
        replaced: Option<String>,
        platform: String,
        contents: Contents,
    },
}

/// Install this build on the server, into `~/.local`, with the release
/// installer, which then runs `irsync setup` there ([`installer_flags`]:
/// the daemon role, no client key). A release build first lets the server
/// download its release itself ([`install_on_server`]); when that fails it
/// sends the release files for the server's platform, and on the same OS
/// and CPU falls back to this machine's own files when there are no
/// release files for this build. A development build sends its own files,
/// and only to the same platform. Whether to install at all is
/// [`super::compat::plan`]'s call.
pub fn install(rsh: &Rsh, dest: &str, probe: &Probe, no_service: bool) -> Result<Install> {
    install_this(rsh, dest, probe, installer_flags(no_service))
}

/// What the installer passes to `irsync setup` under `irsync update`: the
/// server keeps the roles it has, and its daemon restarts on the new
/// build; one with no role gets none, so no key is made.
const UPDATE_FLAGS: &str = "--client=no --yes";

/// Install irsync `version` on the server for `irsync update`, whatever
/// version is there: the server downloads that release itself, or gets its
/// files from here. This build's own version goes the way `pair` sends
/// it, so a development build works too.
pub fn install_version(rsh: &Rsh, dest: &str, probe: &Probe, version: &str) -> Result<Install> {
    if version == BuildInfo::current().version {
        return install_this(rsh, dest, probe, UPDATE_FLAGS);
    }
    let Some(target) = release::target_for(probe.os, probe.arch) else {
        bail!(
            "{dest} runs {} {}, and there is no release binary for that platform. Nothing was \
             changed there.",
            probe.os.unwrap_or("an unknown OS"),
            probe.arch.unwrap_or("an unknown CPU")
        );
    };
    let tag = format!("v{version}");
    let want = Want::Version(version.to_owned());
    match install_on_server(rsh, dest, &tag, &want, UPDATE_FLAGS)? {
        Ok(()) => {
            return Ok(Install::Fetched {
                replaced: probe.installed.clone(),
            })
        }
        Err(reason) => eprintln!("irsync: {reason}; sending the files from here"),
    }
    install_release(rsh, dest, probe, target, &tag, false, &want, UPDATE_FLAGS)?
        .map_err(|reason| anyhow!(reason))
}

/// The irsync an install puts on the server, as the check there knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Want {
    /// Exactly this build.
    ThisBuild,
    /// The release of this version, whose commit is not known here.
    Version(String),
}

impl Want {
    /// What the checked part of its `--version` line reads.
    fn text(&self) -> String {
        let text = match self {
            // Compared without the commit date (`build_id`).
            Want::ThisBuild => build_id(&format!("irsync {}", *LONG_VERSION)),
            Want::Version(v) => format!("irsync {v}"),
        };
        // It sits in double quotes in the remote sh command.
        debug_assert!(!text.contains(['"', '$', '`']), "{text}");
        text
    }

    /// The remote command that cuts a `--version` line down to that part.
    fn filter(&self) -> String {
        match self {
            Want::ThisBuild => format!("sed \"{BUILD_ID_SED}\""),
            Want::Version(_) => "cut -d \" \" -f 1,2".to_owned(),
        }
    }
}

/// [`install`], with `setup` as the installer's flags for `irsync setup`.
fn install_this(rsh: &Rsh, dest: &str, probe: &Probe, setup: &str) -> Result<Install> {
    let (my_os, my_arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let same = probe.os == Some(my_os) && probe.arch == Some(my_arch);
    let target = release::target_for(probe.os, probe.arch);
    if let (Some(_), Some(tag)) = (target, release_tag()) {
        match install_on_server(rsh, dest, &tag, &Want::ThisBuild, setup)? {
            Ok(()) => {
                return Ok(Install::Fetched {
                    replaced: probe.installed.clone(),
                })
            }
            Err(reason) => eprintln!("irsync: {reason}; sending the files from here"),
        }
    }
    if let (Some(target), Some(tag)) = (target, release_tag()) {
        match install_release(
            rsh,
            dest,
            probe,
            target,
            &tag,
            same,
            &Want::ThisBuild,
            setup,
        )? {
            Ok(install) => return Ok(install),
            Err(reason) => eprintln!(
                "irsync: no release files for this build ({reason}); \
                 installing this machine's own files"
            ),
        }
    }
    if same {
        return install_local(rsh, dest, probe, setup);
    }
    let os = probe.os.unwrap_or("an unknown OS");
    let arch = probe.arch.unwrap_or("an unknown CPU");
    let by_hand =
        format!("Install irsync on both machines and set the server up by hand: {BY_HAND_URL}");
    if target.is_none() {
        bail!(
            "{dest} runs {os} {arch}, this irsync is {my_os} {my_arch}, and there is no \
             release binary for that platform. {by_hand}"
        );
    }
    bail!(
        "{dest} runs {os} {arch}, this irsync is {my_os} {my_arch} and a development \
         build ({}). Only release builds install on another OS or CPU. {by_hand}",
        *LONG_VERSION
    )
}

/// Let the server download the release `tag` and install it with the
/// release's own installer, which checks the download against the
/// checksums inside it. The installer is downloaded here and its signature
/// checked first; only then is it sent. The inner `Err` says why the
/// server did not install it, when sending the files may still work: no
/// installer to be had here, or a server that could not download or check
/// the release. A server that installed the files and then failed in
/// `irsync setup` is an error: sending them again would fail the same way.
fn install_on_server(
    rsh: &Rsh,
    dest: &str,
    tag: &str,
    want: &Want,
    setup: &str,
) -> Result<std::result::Result<(), String>> {
    let installer = match release::fetch_installer(tag) {
        Ok(i) => i,
        Err(e) => return Ok(Err(format!("no installer of release {tag}: {e:#}"))),
    };
    let file = std::fs::File::open(installer.path()).context("cannot read the installer")?;
    let (want, filter) = (want.text(), want.filter());
    // Exit 6: the installer failed with the wanted irsync in place (its setup
    // failed); 7: no work directory; 8: it failed before that, in the
    // download or its check.
    let cmd = format!(
        "w=; clean() {{ [ -z \"$w\" ] || rm -rf \"$w\"; }}; \
         trap clean EXIT; trap \"exit 129\" HUP; trap \"exit 130\" INT; trap \"exit 143\" TERM; \
         w=$(mktemp -d \"$HOME/.irsync-install.XXXXXX\") || exit 7; \
         cat > \"$w/installer.sh\" || exit 7; \
         sh \"$w/installer.sh\" {setup} </dev/null && exit 0; \
         v=$(\"$HOME/{REMOTE_BIN}\" --version 2>/dev/null | head -n 1 | {filter}); \
         [ \"$v\" = \"{want}\" ] && exit 6; exit 8"
    );
    let status = rsh
        .command(dest, &cmd)
        .stdin(Stdio::from(file))
        .status()
        .with_context(|| format!("cannot run {}", rsh.argv[0]))?;
    match status.code() {
        Some(0) => Ok(Ok(())),
        Some(6) => bail!("{}", Upload::InstallerFailed.failure(dest)),
        Some(7) => Ok(Err(format!(
            "{dest} has no room for the installer in its home directory"
        ))),
        _ => Ok(Err(format!(
            "{dest} could not download release {tag} itself ({status})"
        ))),
    }
}

/// `pair` stopped after it upgraded this machine: the message says to run
/// it again, with the new irsync.
#[derive(Debug)]
pub struct ClientUpgraded(pub String);

impl std::fmt::Display for ClientUpgraded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ClientUpgraded {}

/// Runs the installer from `IRSYNC_UPDATE_INSTALLER` in PowerShell, as
/// `install.ps1` does: as a script block, which no execution policy stops.
const RUN_PS1: &str =
    "& ([scriptblock]::Create([IO.File]::ReadAllText($env:IRSYNC_UPDATE_INSTALLER)))";

/// The command that runs the checked installer `script` on `platform`;
/// `yes` has its `irsync setup` ask nothing.
fn installer_command(platform: Platform, script: &std::path::Path, yes: bool) -> Command {
    let mut cmd;
    match platform {
        Platform::Unix => {
            cmd = Command::new("sh");
            cmd.arg(script);
            if yes {
                cmd.arg("--yes");
            }
        }
        Platform::Windows => {
            cmd = Command::new("powershell");
            let flag = if yes { " -Yes" } else { "" };
            cmd.args(["-NoProfile", "-Command", &format!("{RUN_PS1}{flag}")])
                .env("IRSYNC_UPDATE_INSTALLER", script);
        }
    }
    cmd
}

/// Upgrade this machine to irsync `version` (as `ssh-info` reports it:
/// the version, then maybe the build in brackets), with the installer of
/// that release for this system, its signature checked here first. The
/// installer runs on this terminal, then runs `irsync setup`, which keeps
/// the roles this machine has and, with `yes`, asks nothing.
pub fn upgrade_this_machine(version: &str, yes: bool) -> Result<()> {
    let v = version.split_whitespace().next().unwrap_or(version);
    let tag = format!("v{v}");
    let installer = release::fetch_installer_here(&tag).with_context(|| {
        format!("cannot upgrade this machine to irsync {v}; install that version by hand")
    })?;
    let status = installer_command(Platform::CURRENT, installer.path(), yes)
        .status()
        .context("cannot start the installer")?;
    if !status.success() {
        bail!(
            "the installer of irsync {v} failed on this machine ({status}); see its message above"
        );
    }
    Ok(())
}

/// This machine's own files, for a server of the same OS and CPU.
fn install_local(rsh: &Rsh, dest: &str, probe: &Probe, setup: &str) -> Result<Install> {
    let staged = Staged::from_local(&exe_path()?)?;
    let contents = staged.contents();
    match install_remote(rsh, dest, &staged.pack()?, &Want::ThisBuild, setup)? {
        Upload::Done => {}
        Upload::NotThisVersion | Upload::DoesNotRun => bail!(
            "the copied irsync does not run on {dest}. Nothing was changed there. \
             Install irsync on the server and set it up by hand: {BY_HAND_URL}"
        ),
        other => bail!("{}", other.failure(dest)),
    }
    Ok(Install::Copied {
        replaced: probe.installed.clone(),
        contents,
    })
}

/// Download the release files of `tag` for `target` and install them.
/// `same`: the server has this machine's OS and CPU, so a missing download
/// or a release of another build is no error; the inner `Err` says why,
/// and the caller sends this machine's own files instead.
#[allow(clippy::too_many_arguments)]
fn install_release(
    rsh: &Rsh,
    dest: &str,
    probe: &Probe,
    target: &str,
    tag: &str,
    same: bool,
    want: &Want,
    setup: &str,
) -> Result<std::result::Result<Install, String>> {
    let os = probe.os.unwrap_or("an unknown OS");
    let arch = probe.arch.unwrap_or("an unknown CPU");
    let by_hand =
        format!("Install irsync on both machines and set the server up by hand: {BY_HAND_URL}");
    eprintln!("irsync: downloading irsync {tag} for {os} {arch}");
    let fetched = match release::fetch(tag, target) {
        Ok(fetched) => fetched,
        Err(e) if same => {
            return Ok(Err(format!(
                "could not download release {tag}: {}",
                e.root_cause()
            )))
        }
        Err(e) => return Err(e),
    };
    let staged = Staged::from_release(fetched)?;
    let contents = staged.contents();
    let packed = match want {
        Want::ThisBuild => staged.pack()?,
        // Another version comes with its own installer.
        Want::Version(_) => {
            let installer = release::fetch_installer(tag)?;
            let script =
                std::fs::read_to_string(installer.path()).context("cannot read the installer")?;
            staged.pack_with(&script)?
        }
    };
    match install_remote(rsh, dest, &packed, want, setup)? {
        Upload::Done => {}
        Upload::NotThisVersion if matches!(want, Want::Version(_)) => bail!(
            "the irsync in release {tag} reports another version. Nothing was changed on {dest}."
        ),
        Upload::NotThisVersion if same => {
            return Ok(Err(format!("release {tag} is another build")))
        }
        Upload::NotThisVersion => bail!(
            "release {tag} is not this build ({}): this irsync is a development build, or \
             was built from another commit than that release, so it cannot install on \
             {dest}. Nothing was changed there.",
            *LONG_VERSION
        ),
        Upload::DoesNotRun => bail!(
            "the release binary for {os} {arch} does not run on {dest} (is the home \
             directory there mounted noexec?). Nothing was changed there. {by_hand}"
        ),
        other => bail!("{}", other.failure(dest)),
    }
    Ok(Ok(Install::Downloaded {
        replaced: probe.installed.clone(),
        platform: format!("{os} {arch}"),
        contents,
    }))
}

/// The release tag of this build, or `None` for a development build. A
/// test build is a release build only when a test points the download at
/// its own files, so no test ever downloads from GitHub.
pub fn release_tag() -> Option<String> {
    let info = BuildInfo::current();
    #[cfg(feature = "test-hooks")]
    let tag = release::test_url().map(|_| format!("v{}", info.version));
    #[cfg(not(feature = "test-hooks"))]
    let tag = release::release_tag(&info);
    tag
}

/// What the install command reported.
#[derive(Debug, PartialEq, Eq)]
enum Upload {
    Done,
    /// Fewer bytes arrived than were sent.
    Short,
    /// The files arrived whole and irsync runs on the server, but reports
    /// another version than the one sent.
    NotThisVersion,
    /// The files arrived whole, but on the server irsync prints no
    /// version: it does not run there (wrong libc, a `noexec` home).
    DoesNotRun,
    /// The installer script failed; it said why on stderr.
    InstallerFailed,
    /// No work directory, or the files could not be stored or unpacked.
    CannotUnpack,
}

impl Upload {
    /// The message for the outcomes every caller treats alike.
    fn failure(&self, dest: &str) -> String {
        match self {
            Upload::Short => {
                format!(
                    "the copy of irsync on {dest} was cut short; nothing was changed, try again"
                )
            }
            Upload::InstallerFailed => {
                format!("the installer failed on {dest}; see its message above")
            }
            Upload::CannotUnpack => format!(
                "could not unpack irsync on {dest} (it needs tar and a writable home \
                 directory). Nothing was changed there."
            ),
            other => format!("installing irsync on {dest} failed ({other:?})"),
        }
    }
}

/// What the installer passes to `irsync setup` under `pair`: the daemon
/// role, which `pair` needs, and no client key on the server (a client
/// key already there stays). An upgrade restarts the daemon on the new
/// build.
pub fn installer_flags(no_service: bool) -> &'static str {
    if no_service {
        "--client=no --daemon=yes --yes --no-service"
    } else {
        "--client=no --daemon=yes --yes"
    }
}

/// Run `irsync setup --daemon=yes` with the irsync on the server, keeping
/// its client role as `client` says. What it says on stderr goes to this
/// terminal; its key lines on stdout, for scripts, are dropped: `pair`
/// names the daemon's ID in its own words (#798).
pub fn add_daemon_role(rsh: &Rsh, dest: &str, client: bool, no_service: bool) -> Result<()> {
    let client = if client { "yes" } else { "no" };
    let service = if no_service { " --no-service" } else { "" };
    let cmd = format!(
        "\"$HOME/{REMOTE_BIN}\" setup --client={client} --daemon=yes{service} </dev/null >/dev/null"
    );
    let status = rsh
        .command(dest, &cmd)
        .stdin(Stdio::null())
        .status()
        .with_context(|| format!("cannot run {}", rsh.argv[0]))?;
    if !status.success() {
        bail!("irsync setup --daemon=yes failed on {dest} ({status}); see its message above");
    }
    Ok(())
}

/// Send `packed` to the server and run its installer there. Nothing is
/// installed unless every byte arrived and the unpacked irsync's
/// `--version` is the one in `want`. The work directory in the home is removed on
/// every exit, a signal included.
fn install_remote(
    rsh: &Rsh,
    dest: &str,
    packed: &Packed,
    want: &Want,
    setup: &str,
) -> Result<Upload> {
    let file = std::fs::File::open(packed.path()).context("cannot read the packed files")?;
    let len = packed.len();
    // `--version` prints the program name, then LONG_VERSION.
    let (want, filter) = (want.text(), want.filter());
    // Exit 3 marks a short upload, 4 an irsync that reports another
    // version, 5 one that prints no version at all (it does not run), 6 a
    // failed installer, 7 files that could not be stored or unpacked.
    // `sh_quote` takes no `'`, so the EXIT trap calls a function.
    let cmd = format!(
        "w=; clean() {{ [ -z \"$w\" ] || rm -rf \"$w\"; }}; \
         trap clean EXIT; trap \"exit 129\" HUP; trap \"exit 130\" INT; trap \"exit 143\" TERM; \
         w=$(mktemp -d \"$HOME/.irsync-install.XXXXXX\") || exit 7; \
         cat > \"$w/in.tar\" || exit 7; \
         [ \"$(wc -c < \"$w/in.tar\")\" -eq {len} ] || exit 3; \
         tar -xf \"$w/in.tar\" -C \"$w\" || exit 7; \
         v=$(\"$w/files/irsync\" --version 2>/dev/null | head -n 1 | {filter}); \
         [ -n \"$v\" ] || exit 5; \
         [ \"$v\" = \"{want}\" ] || exit 4; \
         sh \"$w/installer.sh\" --from \"$w/files\" {setup} || exit 6"
    );
    let status = rsh
        .command(dest, &cmd)
        .stdin(Stdio::from(file))
        .status()
        .with_context(|| format!("cannot run {}", rsh.argv[0]))?;
    match status.code() {
        Some(0) => Ok(Upload::Done),
        Some(3) => Ok(Upload::Short),
        Some(4) => Ok(Upload::NotThisVersion),
        Some(5) => Ok(Upload::DoesNotRun),
        Some(6) => Ok(Upload::InstallerFailed),
        Some(7) => Ok(Upload::CannotUnpack),
        _ => bail!("installing irsync on {dest} failed ({status})"),
    }
}

/// This machine's short host name, the name the server will know this
/// client by. A test-hooks build takes it from `IRSYNC_TEST_HOSTNAME`.
pub fn client_host_name() -> Result<String> {
    let raw = raw_host_name()?;
    short_host_name(&raw).ok_or_else(|| {
        anyhow!(
            "this machine's host name ({raw:?}) cannot be used as its name on the \
             server; give this machine a host name of its own"
        )
    })
}

fn raw_host_name() -> Result<String> {
    #[cfg(feature = "test-hooks")]
    if let Ok(name) = std::env::var("IRSYNC_TEST_HOSTNAME") {
        return Ok(name);
    }
    irsync_engine::platform::host_name().context("cannot read this machine's host name")
}

/// `name` as hex digits, for a command line that several shells read.
fn encode_name(name: &str) -> String {
    name.bytes().map(|b| format!("{b:02x}")).collect()
}

/// The name `encode_name` wrote.
pub fn decode_name(hex: &str) -> Result<String> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        bail!("not a hex-encoded name: {hex:?}");
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
        .collect::<std::result::Result<Vec<u8>, _>>()
        .map_err(|_| anyhow!("not a hex-encoded name: {hex:?}"))?;
    String::from_utf8(bytes).map_err(|_| anyhow!("the name in {hex:?} is not UTF-8"))
}

/// The `ssh-setup` command line for the server. `client_name` is whatever
/// this machine is called, so it goes as hex: the login shell there may be
/// sh, fish or tcsh, and none of them may read any of it as syntax.
pub fn setup_command(client: EndpointId, client_name: &str, flags: &SetupFlags) -> String {
    let mut cmd = format!(
        "\"$HOME/{REMOTE_BIN}\" ssh-setup --client {client} --client-name-hex {}",
        encode_name(client_name)
    );
    if flags.recheck {
        cmd.push_str(" --recheck");
    }
    if flags.no_dht {
        cmd.push_str(" --no-dht");
    }
    if let Some(l) = &flags.limited {
        // Export names, like the client's name, may hold anything a shell reads.
        for (name, access) in &l.exports {
            cmd.push_str(&format!(
                " --export-hex {}={}",
                encode_name(name),
                access.as_str()
            ));
        }
        if let Some(a) = l.all_exports {
            cmd.push_str(&format!(" --all-exports {}", a.as_str()));
        }
        if l.admin {
            cmd.push_str(" --admin");
        }
    }
    cmd
}

/// The [`Limited`] access that [`setup_command`] wrote as `--export-hex`,
/// `--all-exports` and `--admin`; `None` when none is given.
pub fn decode_limited(
    export_hex: &[String],
    all_exports: Option<&str>,
    admin: bool,
) -> Result<Option<Limited>> {
    let exports = export_hex
        .iter()
        .map(|e| {
            let (hex, access) = e
                .split_once('=')
                .ok_or_else(|| anyhow!("--export-hex {e:?} is not HEX=rw|ro"))?;
            Ok(format!(
                "{}={access}",
                decode_name(hex).context("--export-hex")?
            ))
        })
        .collect::<Result<Vec<String>>>()?;
    Limited::from_flags(&exports, all_exports, admin.then_some(true))
}

/// Run `ssh-setup` on the server and parse what it reports; `recheck`
/// passes `--recheck` (a saved host: add back no right a known client lost),
/// `no_dht` passes `--no-dht` (turn the daemon's DHT publishing off).
pub(crate) fn run_setup(
    rsh: &Rsh,
    dest: &str,
    client: EndpointId,
    client_name: &str,
    flags: &SetupFlags,
) -> Result<SetupReport> {
    let cmd = setup_command(client, client_name, flags);
    let out = rsh
        .command(dest, &cmd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("cannot run {}", rsh.argv[0]))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("setup on {dest} failed ({}): {}", out.status, err.trim());
    }
    SetupReport::parse(&String::from_utf8_lossy(&out.stdout))
        .map_err(|e| anyhow!("unreadable setup report from {dest}: {e}"))
}
