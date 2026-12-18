//! The client's SSH driver, run against the fake-ssh fixture.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use irsync_cli::ssh::client::{
    client_host_name, decode_name, install, installer_flags, parse_uname, probe, set_exe_override,
    setup_command, Install, Rsh, REMOTE_BIN,
};
use irsync_cli::ssh::compat::Speaks;
use irsync_cli::ssh::onboard::SetupFlags;
use irsync_cli::ssh::payload::Contents;
use irsync_engine::build_info::LONG_VERSION;
use irsync_engine::config::names::short_host_name;
use irsync_engine::platform::testutil::{set_mode, symlink};
use irsync_engine::platform::{is_root, mode_of};

#[path = "common/release.rs"]
mod release;
#[path = "common/signing.rs"]
mod signing;

/// Tests that set process-wide env must not overlap.
///
/// It is also what makes each `set_var` and `remove_var` below sound:
/// those are unsafe because another thread reading the environment
/// through libc at the same moment could see freed memory. Every test in
/// this file that does more than call a pure function holds this lock for
/// its whole run, so while one changes the environment no other test's
/// code runs. (nextest also runs each test in a process of its own.)
static ENV: Mutex<()> = Mutex::new(());

/// Neither `fileset` nor the man pages.
const ALONE: Contents = Contents {
    fileset: false,
    man: false,
};

/// `fileset` and the man pages. Never HTML: a server reached over ssh has
/// no browser (ADR-0051).
const ALL: Contents = Contents {
    fileset: true,
    man: true,
};

fn fake_ssh() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-ssh")
}

struct Fake {
    /// The server's home. Only the remote commands write there.
    home: PathBuf,
    /// The test's own files: the ssh log, the remote stderr, stand-ins.
    aux: PathBuf,
    log: PathBuf,
    /// What the remote commands wrote to stderr.
    err: PathBuf,
    rsh: Rsh,
    _root: tempfile::TempDir,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Fake {
    /// The state directory of the irsync on the fake server.
    fn state(&self) -> PathBuf {
        self.home.join("xdg/irsync")
    }
}

/// The daemon an install started on the fake server is stopped.
impl Drop for Fake {
    fn drop(&mut self) {
        if let Some(i) = irsync_daemon::daemon_lock::probe(&self.state()) {
            if i.pid != 0 {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &i.pid.to_string()])
                    .status();
            }
        }
    }
}

fn fake(uname: Option<&str>) -> Fake {
    fake_at(uname, "home")
}

/// A fake server whose home directory is named `home_name`.
fn fake_at(uname: Option<&str>, home_name: &str) -> Fake {
    let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join(home_name);
    let aux = root.path().join("aux");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&aux).unwrap();
    let log = aux.join("ssh.log");
    let err = aux.join("ssh.err");
    // SAFETY: `guard` holds ENV (see there).
    unsafe {
        std::env::set_var("FAKE_SSH_HOME", &home);
        std::env::set_var("FAKE_SSH_LOG", &log);
        std::env::set_var("FAKE_SSH_STDERR", &err);
        match uname {
            Some(u) => std::env::set_var("FAKE_SSH_UNAME", u),
            None => std::env::remove_var("FAKE_SSH_UNAME"),
        }
        std::env::remove_var("FAKE_SSH_HIDE");
        std::env::remove_var("IRSYNC_TEST_RELEASE_URL");
        std::env::remove_var("IRSYNC_TEST_RELEASE_KEYS");
        std::env::remove_var("IRSYNC_INSTALLER_ARCHIVE_DIR");
        std::env::set_var("FAKE_SSH_HOSTNAME", "-");
    }
    // A directory of its own, so no `fileset` or man pages from the build
    // directory sit beside it.
    let exe_dir = aux.join("exe");
    std::fs::create_dir(&exe_dir).unwrap();
    let exe = exe_dir.join("irsync");
    symlink(Path::new(env!("CARGO_BIN_EXE_irsync")), &exe).unwrap();
    set_exe_override(exe);
    // The daemon an install sets up stays on this machine.
    let cfg = home.join(".config/irsync");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(
        cfg.join("irsync.toml"),
        "[daemon]\nrelay = \"disabled\"\nportmap = false\n\
         listen = [\"127.0.0.1:0\"]\ndht = false\ndns = false\nmdns = false\n",
    )
    .unwrap();
    set_mode(&cfg.join("irsync.toml"), 0o600).unwrap();
    let rsh = Rsh::from_opts(Some(fake_ssh().to_str().unwrap()));
    Fake {
        home,
        aux,
        log,
        err,
        rsh,
        _root: root,
        _guard: guard,
    }
}

fn this_binary() -> Vec<u8> {
    std::fs::read(env!("CARGO_BIN_EXE_irsync")).unwrap()
}

/// The release target for this machine and "os cpu" as messages print it,
/// or `None` where no release exists for this machine (Intel Mac, FreeBSD).
fn this_platform() -> Option<(&'static str, String)> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let target = irsync_cli::ssh::release::target_for(Some(os), Some(arch))?;
    Some((target, format!("{os} {arch}")))
}

#[test]
fn parse_uname_maps() {
    assert_eq!(parse_uname("Linux x86_64"), (Some("linux"), Some("x86_64")));
    assert_eq!(
        parse_uname("Darwin arm64"),
        (Some("macos"), Some("aarch64"))
    );
    assert_eq!(parse_uname("Linux amd64"), (Some("linux"), Some("x86_64")));
    // FreeBSD calls x86_64 amd64.
    assert_eq!(
        parse_uname("FreeBSD amd64"),
        (Some("freebsd"), Some("x86_64"))
    );
    assert_eq!(parse_uname("SunOS x86_64"), (None, Some("x86_64")));
}

#[test]
fn rsh_splits_like_rsync() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        Rsh::from_opts(Some("ssh -p 2222")).argv(),
        ["ssh", "-p", "2222"]
    );
    // SAFETY: `_g` holds ENV (see there).
    unsafe { std::env::remove_var("IRSYNC_RSH") };
    assert_eq!(Rsh::from_opts(None).argv(), ["ssh"]);
}

#[test]
fn install_copies_then_is_current() {
    let f = fake(None);
    let p = probe(&f.rsh, "myserver").unwrap();
    assert_eq!(p.installed, None);
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Copied {
            replaced: None,
            contents: ALONE
        }
    );
    let dst = f.home.join(REMOTE_BIN);
    assert_ne!(mode_of(&dst.metadata().unwrap()) & 0o111, 0);
    assert_eq!(std::fs::read(&dst).unwrap(), this_binary());
    // The server now reports this build.
    let want = format!("irsync {}", *LONG_VERSION);
    assert_eq!(probe(&f.rsh, "myserver").unwrap().installed, Some(want));
    assert!(std::fs::read_to_string(&f.log)
        .unwrap()
        .contains("myserver"));
}

#[test]
fn installer_flags_set_up_the_daemon_and_no_client() {
    assert_eq!(installer_flags(false), "--client=no --daemon=yes --yes");
    assert_eq!(
        installer_flags(true),
        "--client=no --daemon=yes --yes --no-service"
    );
}

/// The installer ends with `irsync setup`. Under `pair` that sets up the
/// daemon role on the server, and makes no client key there.
#[test]
fn install_sets_up_the_daemon_and_makes_no_client_key() {
    let f = fake(None);
    let p = probe(&f.rsh, "myserver").unwrap();
    install(&f.rsh, "myserver", &p, true).unwrap();
    let keys = f.home.join(".config/irsync");
    assert!(!keys.join("id_ed25519").exists(), "a client key was made");
    assert!(keys.join("daemon_ed25519").exists(), "no daemon key");
    assert!(
        irsync_daemon::daemon_lock::probe(&f.state()).is_some(),
        "no daemon running"
    );
    let info = probe(&f.rsh, "myserver").unwrap().info.unwrap();
    assert!(info.daemon && !info.client, "{info:?}");
}

#[test]
fn install_lands_in_local_bin_with_no_leftovers() {
    let f = fake(None);
    let p = probe(&f.rsh, "myserver").unwrap();
    install(&f.rsh, "myserver", &p, false).unwrap();
    let dst = f.home.join(".local/bin/irsync");
    assert_ne!(mode_of(&dst.metadata().unwrap()) & 0o111, 0);
    assert_eq!(std::fs::read(&dst).unwrap(), this_binary());
    assert_no_work_dir(&f);
    // The installer's own messages reach ssh's stderr.
    let err = std::fs::read_to_string(&f.err).unwrap();
    assert!(err.contains("irsync: installed irsync"), "{err}");
}

#[test]
fn install_brings_fileset_and_pages_when_beside_the_exe() {
    let f = fake(None);
    let dir = f.aux.join("full");
    std::fs::create_dir(&dir).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_irsync"), dir.join("irsync")).unwrap();
    release::put_extras(&dir);
    set_exe_override(dir.join("irsync"));
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Copied {
            replaced: None,
            contents: ALL
        }
    );
    assert_extras_installed(&f);
    assert_no_html_sent(&f);
}

#[test]
fn install_refuses_a_platform_without_a_release() {
    let f = fake(Some("Linux riscv64"));
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false).unwrap_err();
    let msg = e.to_string();
    assert!(
        msg.starts_with("myserver runs linux an unknown CPU, this irsync is "),
        "{msg}"
    );
    assert!(
        msg.contains("there is no release binary for that platform"),
        "{msg}"
    );
    assert!(
        msg.contains(
            "Install irsync on both machines and set the server up by hand: \
             https://irsync.org/book/tutorial/first-sync#set-the-server-up-by-hand"
        ),
        "{msg}"
    );
    assert!(!f.home.join(".local").exists());
}

/// Point the release download at the release in `dir`, signed with the
/// test key.
fn set_release_dir(dir: &Path) {
    // SAFETY: every caller holds ENV through its `Fake` (see ENV).
    unsafe {
        std::env::set_var("IRSYNC_TEST_RELEASE_URL", release::url_of(dir));
        std::env::set_var("IRSYNC_TEST_RELEASE_KEYS", release::keys_file(dir));
    }
}

#[test]
fn install_downloads_for_another_platform() {
    let (uname, target, platform) = release::other_platform();
    let f = fake(Some(uname));
    let rel = tempfile::tempdir().unwrap();
    let this = Path::new(env!("CARGO_BIN_EXE_irsync"));
    release::fake_release(rel.path(), target, this);
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Downloaded {
            replaced: None,
            platform: platform.into(),
            contents: ALONE
        }
    );
    assert_eq!(
        std::fs::read(f.home.join(REMOTE_BIN)).unwrap(),
        this_binary()
    );
    // The server now reports this build.
    let want = format!("irsync {}", *LONG_VERSION);
    assert_eq!(probe(&f.rsh, "myserver").unwrap().installed, Some(want));
}

#[test]
fn release_install_brings_everything() {
    let (uname, target, platform) = release::other_platform();
    let f = fake(Some(uname));
    let rel = tempfile::tempdir().unwrap();
    let ours = fake_exe(&f, Some(&format!("irsync {}", *LONG_VERSION)));
    release::full_release(rel.path(), target, &ours);
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Downloaded {
            replaced: None,
            platform: platform.into(),
            contents: ALL
        }
    );
    assert_eq!(
        std::fs::read(f.home.join(REMOTE_BIN)).unwrap(),
        std::fs::read(&ours).unwrap()
    );
    assert_extras_installed(&f);
    assert_no_html_sent(&f);
    assert_no_work_dir(&f);
}

/// The server reads the release tarballs from `dir` instead of
/// downloading them (the installer's `IRSYNC_INSTALLER_ARCHIVE_DIR`; the
/// fake ssh passes it on).
fn server_downloads_from(dir: &Path) {
    // SAFETY: every caller holds ENV through its `Fake` (see ENV).
    unsafe { std::env::set_var("IRSYNC_INSTALLER_ARCHIVE_DIR", dir) };
}

/// A release build first lets the server download its release itself:
/// the client sends only the release's own installer, whose signature it
/// checked, and the installer checks the download against its checksums.
#[test]
fn a_release_build_lets_the_server_download_it() {
    let Some((target, _)) = this_platform() else {
        return;
    };
    let f = fake(None);
    let rel = tempfile::tempdir().unwrap();
    let ours = fake_exe(&f, Some(&format!("irsync {}", *LONG_VERSION)));
    release::full_release(rel.path(), target, &ours);
    release::signed_installer(rel.path(), "a");
    set_release_dir(rel.path());
    server_downloads_from(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(r, Install::Fetched { replaced: None });
    assert_eq!(
        std::fs::read(f.home.join(REMOTE_BIN)).unwrap(),
        std::fs::read(&ours).unwrap()
    );
    assert_extras_installed(&f);
    assert_book_installed(&f);
    assert_no_work_dir(&f);
}

/// A server that cannot download the release gets the files from here.
#[test]
fn a_server_that_cannot_download_gets_the_files_sent() {
    let Some((target, platform)) = this_platform() else {
        return;
    };
    let f = fake(None);
    let rel = tempfile::tempdir().unwrap();
    let ours = fake_exe(&f, Some(&format!("irsync {}", *LONG_VERSION)));
    release::full_release(rel.path(), target, &ours);
    release::signed_installer(rel.path(), "a");
    set_release_dir(rel.path());
    // No archive directory: the installer's download leads nowhere.
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Downloaded {
            replaced: None,
            platform,
            contents: ALL
        }
    );
    assert_no_work_dir(&f);
}

/// An installer whose signature does not check out is never sent.
#[test]
fn an_installer_with_a_bad_signature_is_not_sent() {
    let Some((target, platform)) = this_platform() else {
        return;
    };
    let f = fake(None);
    let rel = tempfile::tempdir().unwrap();
    let ours = fake_exe(&f, Some(&format!("irsync {}", *LONG_VERSION)));
    release::full_release(rel.path(), target, &ours);
    release::signed_installer(rel.path(), "b");
    set_release_dir(rel.path());
    server_downloads_from(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert!(
        matches!(r, Install::Downloaded { .. }),
        "{r:?} on {platform}"
    );
}

/// When the server downloaded and placed the files but `irsync setup`
/// failed, the files are not sent again: the error says what failed.
#[test]
fn a_failed_setup_after_the_download_is_not_retried() {
    let Some((target, _)) = this_platform() else {
        return;
    };
    let f = fake(None);
    let rel = tempfile::tempdir().unwrap();
    let dir = f.aux.join("failing-setup");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("irsync");
    std::fs::write(
        &exe,
        format!(
            "#!/bin/sh\ncase \"$1\" in setup) echo 'setup broke' >&2; exit 3 ;; \
             *) echo 'irsync {}' ;; esac\n",
            *LONG_VERSION
        ),
    )
    .unwrap();
    set_mode(&exe, 0o755).unwrap();
    release::full_release(rel.path(), target, &exe);
    release::signed_installer(rel.path(), "a");
    set_release_dir(rel.path());
    server_downloads_from(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("the installer failed on myserver"), "{e}");
    let calls = std::fs::read_to_string(&f.log).unwrap().lines().count();
    // The probe and the one install: nothing was sent after it.
    assert_eq!(calls, 2, "{e}");
}

#[test]
fn same_platform_release_build_downloads_first() {
    let Some((target, platform)) = this_platform() else {
        return;
    };
    let f = fake(None);
    let rel = tempfile::tempdir().unwrap();
    let ours = fake_exe(&f, Some(&format!("irsync {}", *LONG_VERSION)));
    release::full_release(rel.path(), target, &ours);
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Downloaded {
            replaced: None,
            platform,
            contents: ALL
        }
    );
    assert_eq!(
        std::fs::read(f.home.join(REMOTE_BIN)).unwrap(),
        std::fs::read(&ours).unwrap()
    );
}

#[test]
fn same_platform_falls_back_when_the_download_fails() {
    if this_platform().is_none() {
        return;
    }
    let f = fake(None);
    let rel = tempfile::tempdir().unwrap();
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Copied {
            replaced: None,
            contents: ALONE
        }
    );
    assert_eq!(
        std::fs::read(f.home.join(REMOTE_BIN)).unwrap(),
        this_binary()
    );
}

#[test]
fn same_platform_falls_back_when_the_release_is_another_build() {
    let Some((target, _)) = this_platform() else {
        return;
    };
    let f = fake(None);
    let rel = tempfile::tempdir().unwrap();
    let other = fake_exe(&f, Some("irsync 0.0.0 (other)"));
    release::full_release(rel.path(), target, &other);
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Copied {
            replaced: None,
            contents: ALONE
        }
    );
    assert_eq!(
        std::fs::read(f.home.join(REMOTE_BIN)).unwrap(),
        this_binary()
    );
    assert_no_work_dir(&f);
}

#[test]
fn other_platform_has_no_fallback() {
    let (uname, target, _) = release::other_platform();
    let f = fake(Some(uname));
    let rel = tempfile::tempdir().unwrap();
    let other = fake_exe(&f, Some("irsync 0.0.0 (other)"));
    release::full_release(rel.path(), target, &other);
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("is not this build"), "{e}");
    assert!(!f.home.join(".local").exists());
    assert_no_work_dir(&f);
}

/// The version text of this build with another commit date, or with none:
/// what the release of the same commit prints when this is a crates.io
/// build, and the other way round.
fn same_build_other_dates() -> Vec<String> {
    let id = irsync_engine::build_info::build_id(&format!("irsync {}", *LONG_VERSION));
    let mut v = vec![id.clone()];
    if let Some(at) = id.rfind(')') {
        v.push(format!("{} 1999-01-02{}", &id[..at], &id[at..]));
    }
    v
}

/// A release of the same version and commit installs, though its version
/// text has another commit date, or none: a build from crates.io knows
/// its commit but not its date.
#[test]
fn release_of_the_same_commit_installs_without_the_same_date() {
    let (uname, target, platform) = release::other_platform();
    for text in same_build_other_dates() {
        let f = fake(Some(uname));
        let rel = tempfile::tempdir().unwrap();
        let theirs = fake_exe(&f, Some(&text));
        release::full_release(rel.path(), target, &theirs);
        set_release_dir(rel.path());
        let p = probe(&f.rsh, "myserver").unwrap();
        let r = install(&f.rsh, "myserver", &p, false).unwrap();
        assert_eq!(
            r,
            Install::Downloaded {
                replaced: None,
                platform: platform.into(),
                contents: ALL
            },
            "{text}"
        );
        let p = probe(&f.rsh, "myserver").unwrap();
        assert_eq!(p.installed.as_deref(), Some(text.as_str()));
    }
}

#[test]
fn home_with_a_space() {
    let f = fake_at(None, "my home");
    let p = probe(&f.rsh, "myserver").unwrap();
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Copied {
            replaced: None,
            contents: ALONE
        }
    );
    assert_eq!(
        std::fs::read(f.home.join(REMOTE_BIN)).unwrap(),
        this_binary()
    );
    assert_no_work_dir(&f);
    // The server now reports this build.
    let want = format!("irsync {}", *LONG_VERSION);
    assert_eq!(probe(&f.rsh, "myserver").unwrap().installed, Some(want));
}

#[test]
fn server_without_tar_changes_nothing() {
    let f = fake(None);
    // SAFETY: `f` holds ENV (see there).
    unsafe { std::env::set_var("FAKE_SSH_HIDE", "tar") };
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("could not unpack"), "{e}");
    assert!(e.contains("Nothing was changed"), "{e}");
    // Only the test's own config is there.
    let left: Vec<_> = std::fs::read_dir(&f.home)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != ".config")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Gives `dir` its permissions back when dropped, so the temporary
/// directory holding it can be removed.
struct Restore(PathBuf, u32);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = set_mode(&self.0, self.1);
    }
}

#[test]
fn unwritable_home_changes_nothing() {
    if is_root() {
        eprintln!("skipped: root can write to a read-only directory");
        return;
    }
    let f = fake(None);
    let p = probe(&f.rsh, "myserver").unwrap();
    let mode = mode_of(&f.home.metadata().unwrap()) & 0o7777;
    set_mode(&f.home, 0o555).unwrap();
    let _restore = Restore(f.home.clone(), mode);
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("could not unpack"), "{e}");
    assert!(e.contains("Nothing was changed"), "{e}");
    // Only the test's own config is there.
    let left: Vec<_> = std::fs::read_dir(&f.home)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != ".config")
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_release_that_is_not_this_build_is_not_installed() {
    let (uname, target, _) = release::other_platform();
    let f = fake(Some(uname));
    let rel = tempfile::tempdir().unwrap();
    let other = fake_exe(&f, Some("irsync 9.9.9 (other)"));
    release::fake_release(rel.path(), target, &other);
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("development build"), "{e}");
    assert!(e.contains("Nothing was changed"), "{e}");
    assert_nothing_installed(&f);
}

#[test]
fn a_downloaded_binary_that_does_not_run_says_so() {
    let (uname, target, _) = release::other_platform();
    let f = fake(Some(uname));
    let rel = tempfile::tempdir().unwrap();
    let broken = fake_exe(&f, None);
    release::fake_release(rel.path(), target, &broken);
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("does not run on myserver"), "{e}");
    assert!(e.contains("Nothing was changed"), "{e}");
    assert!(!e.contains("development build"), "{e}");
    assert_nothing_installed(&f);
}

#[test]
fn a_failed_download_changes_nothing() {
    let (uname, _, _) = release::other_platform();
    let f = fake(Some(uname));
    let rel = tempfile::tempdir().unwrap();
    set_release_dir(rel.path());
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("could not download"), "{e}");
    assert!(!f.home.join(".local").exists());
}

#[test]
fn install_replaces_other_version() {
    let f = fake(None);
    let dst = f.home.join(REMOTE_BIN);
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    std::fs::write(&dst, "#!/bin/sh\necho 'irsync 0.0.1 (old)'\n").unwrap();
    set_mode(&dst, 0o755).unwrap();
    let p = probe(&f.rsh, "myserver").unwrap();
    assert_eq!(p.installed.as_deref(), Some("irsync 0.0.1 (old)"));
    let r = install(&f.rsh, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Copied {
            replaced: Some("irsync 0.0.1 (old)".into()),
            contents: ALONE
        }
    );
    assert_eq!(std::fs::read(&dst).unwrap(), this_binary());
}

/// A one-line script standing in for ssh, outside the fake home.
fn script(f: &Fake, name: &str, body: &str) -> Rsh {
    let p = f.aux.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    set_mode(&p, 0o755).unwrap();
    Rsh::from_opts(Some(p.to_str().unwrap()))
}

#[test]
fn probe_failure_names_the_destination() {
    let f = fake(None);
    let rsh = script(
        &f,
        "bad-ssh",
        "echo 'ssh: Could not resolve hostname x' >&2; exit 255",
    );
    let e = probe(&rsh, "x").unwrap_err();
    assert!(e.to_string().contains("cannot reach x"), "{e}");
}

#[test]
fn probe_ignores_a_login_banner() {
    let f = fake(Some("Darwin arm64"));
    let wrapper = script(
        &f,
        "noisy-ssh",
        &format!(
            "echo Welcome; echo 'Linux x86_64'; exec {} \"$@\"",
            fake_ssh().display()
        ),
    );
    let p = probe(&wrapper, "myserver").unwrap();
    // The server's uname, not the banner's.
    assert_eq!(p.os, Some("macos"));
    assert_eq!(p.arch, Some("aarch64"));
}

/// A login shell that is not sh (fish, tcsh) cannot run the remote
/// commands as written, so each one is handed to `/bin/sh` whole. The
/// stand-in refuses anything else, the way such a shell would choke.
#[test]
fn remote_commands_run_under_sh() {
    let f = fake(Some("Linux riscv64"));
    let wrapper = script(
        &f,
        "fish-ssh",
        &format!(
            "case \"$2\" in \"exec /bin/sh -c '\"*\"'\") ;; \
             *) echo \"fish: unsupported syntax\" >&2; exit 127 ;; esac; exec {} \"$@\"",
            fake_ssh().display()
        ),
    );
    let p = probe(&wrapper, "myserver").unwrap();
    // FAKE_SSH_UNAME still reaches the inner sh.
    assert_eq!((p.os, p.arch), (Some("linux"), None));
    // SAFETY: `f` holds ENV (see there).
    unsafe { std::env::remove_var("FAKE_SSH_UNAME") };
    let p = probe(&wrapper, "myserver").unwrap();
    let r = install(&wrapper, "myserver", &p, false).unwrap();
    assert_eq!(
        r,
        Install::Copied {
            replaced: None,
            contents: ALONE
        }
    );
    // The server now reports this build.
    let want = format!("irsync {}", *LONG_VERSION);
    assert_eq!(probe(&wrapper, "myserver").unwrap().installed, Some(want));
}

/// The probe asks for the server's host name and keeps its short form,
/// with or without an installed irsync before it in the reply.
#[test]
fn probe_reports_the_host_name() {
    let f = fake(None);
    assert_eq!(probe(&f.rsh, "myserver").unwrap().hostname, None);
    // SAFETY: `f` holds ENV (see there).
    unsafe { std::env::set_var("FAKE_SSH_HOSTNAME", "myserver.example.com") };
    let p = probe(&f.rsh, "192.168.1.5").unwrap();
    assert_eq!(p.hostname.as_deref(), Some("myserver"));
    assert_eq!(p.installed, None);
    install(&f.rsh, "192.168.1.5", &p, false).unwrap();
    let p = probe(&f.rsh, "192.168.1.5").unwrap();
    assert_eq!(p.hostname.as_deref(), Some("myserver"));
    assert!(p.installed.is_some());
    // SAFETY: `f` still holds ENV.
    unsafe { std::env::set_var("FAKE_SSH_HOSTNAME", "localhost") };
    assert_eq!(probe(&f.rsh, "192.168.1.5").unwrap().hostname, None);
}

/// The client's name goes into a shell command on the server. It travels
/// as hex digits, so whatever it holds, no shell (sh, fish, tcsh) reads
/// any of it as syntax.
#[test]
fn client_name_travels_as_hex() {
    let id = iroh::SecretKey::from_bytes(&[1; 32]).public();
    let nasty = "x'; touch \"$HOME/pwned\"; echo '\\ `id` ü";
    let all = SetupFlags {
        recheck: true,
        no_dht: true,
        no_install: true,
        no_service: true,
        limited: None,
    };
    let cmd = setup_command(id, nasty, &all);
    let fixed = format!("\"$HOME/{REMOTE_BIN}\" ssh-setup --client {id} --client-name-hex ");
    let rest = cmd.strip_prefix(&fixed).unwrap_or_else(|| panic!("{cmd}"));
    let (hex, flags) = rest.split_once(' ').unwrap();
    // --no-service goes to the installer's setup, not to ssh-setup.
    assert_eq!(flags, "--recheck --no-dht");
    assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()), "{hex}");
    assert_eq!(decode_name(hex).unwrap(), nasty);
    assert!(setup_command(id, "myclient", &SetupFlags::default()).ends_with(" 6d79636c69656e74"));
    // Not hex, half a byte, not UTF-8.
    for bad in ["zz", "abc", "ff", ""] {
        assert!(decode_name(bad).is_err(), "{bad:?}");
    }
}

/// Export names go into the same shell command as hex digits, and come
/// back as the access asked for.
#[test]
fn limited_access_travels_as_hex() {
    use irsync_cli::ssh::client::decode_limited;
    use irsync_cli::ssh::setup::Limited;
    let id = iroh::SecretKey::from_bytes(&[1; 32]).public();
    let nasty = "x'; touch \"$HOME/pwned\"; echo `id`=";
    let limited = Limited::from_flags(
        &[format!("{nasty}=ro"), "photos=rw".into()],
        Some("rw"),
        Some(true),
    )
    .unwrap()
    .unwrap();
    let flags = SetupFlags {
        limited: Some(limited.clone()),
        ..SetupFlags::default()
    };
    let cmd = setup_command(id, "myclient", &flags);
    let rest = cmd
        .split_once(" 6d79636c69656e74 ")
        .unwrap_or_else(|| panic!("{cmd}"))
        .1;
    let words: Vec<&str> = rest.split(' ').collect();
    assert_eq!(words.len(), 7, "{cmd}");
    assert_eq!(&words[4..], ["--all-exports", "rw", "--admin"], "{cmd}");
    assert!(!rest.contains(['\'', '"', '`', ';']), "{cmd}");
    let hexes: Vec<String> = words
        .chunks(2)
        .take(2)
        .map(|w| {
            assert_eq!(w[0], "--export-hex", "{cmd}");
            w[1].to_string()
        })
        .collect();
    assert_eq!(
        decode_limited(&hexes, Some("rw"), true).unwrap(),
        Some(limited)
    );
    assert_eq!(decode_limited(&[], None, false).unwrap(), None);
    assert!(decode_limited(&["zz=rw".into()], None, false).is_err());
    assert!(decode_limited(&["70686f746f73".into()], None, false).is_err());
}

/// The short host name of this machine; a test build takes it from
/// `IRSYNC_TEST_HOSTNAME`.
#[test]
fn client_host_name_is_the_short_usable_one() {
    let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: `_g` holds ENV (see there).
    unsafe { std::env::set_var("IRSYNC_TEST_HOSTNAME", "myclient.example.com") };
    assert_eq!(client_host_name().unwrap(), "myclient");
    // SAFETY: `_g` still holds ENV.
    unsafe { std::env::set_var("IRSYNC_TEST_HOSTNAME", "localhost") };
    let e = client_host_name().unwrap_err().to_string();
    assert!(
        e.contains("\"localhost\"") && e.contains("host name"),
        "{e}"
    );
    // SAFETY: `_g` still holds ENV.
    unsafe { std::env::remove_var("IRSYNC_TEST_HOSTNAME") };
    // The real one: what `uname -n` prints, cut short, or an error when
    // that is no usable name.
    let out = std::process::Command::new("uname")
        .arg("-n")
        .output()
        .unwrap();
    let real = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(client_host_name().ok(), short_host_name(&real), "{real:?}");
}

/// The probe says whether the ssh user is root (`id -u` is 0).
#[test]
fn probe_sees_root() {
    let f = fake(Some("Linux x86_64"));
    assert!(!probe(&f.rsh, "myserver").unwrap().root || is_root());
    let bin = f.aux.join("fake-bin");
    std::fs::create_dir(&bin).unwrap();
    let id = bin.join("id");
    std::fs::write(&id, "#!/bin/sh\necho 0\n").unwrap();
    set_mode(&id, 0o755).unwrap();
    let wrapper = script(
        &f,
        "root-ssh",
        &format!(
            "PATH={}:$PATH exec {} \"$@\"",
            bin.display(),
            fake_ssh().display()
        ),
    );
    let p = probe(&wrapper, "myserver").unwrap();
    assert!(p.root);
    assert_eq!(p.os, Some("linux"));
}

#[test]
fn install_removes_a_short_upload() {
    let f = fake(None);
    // Truncates stdin to 10 bytes before it reaches the remote command.
    let wrapper = script(
        &f,
        "short-ssh",
        &format!("head -c 10 | {} \"$@\"", fake_ssh().display()),
    );
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&wrapper, "myserver", &p, false).unwrap_err();
    assert!(e.to_string().contains("cut short"), "{e}");
    assert_nothing_installed(&f);
}

/// A stand-in binary that reports `version` (or fails when `None`), alone
/// in a directory outside the fake home.
fn fake_exe(f: &Fake, version: Option<&str>) -> PathBuf {
    let dir = f.aux.join("fake-exe");
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("fake-irsync");
    let body = match version {
        Some(v) => format!("#!/bin/sh\necho '{v}'\n"),
        None => "#!/bin/sh\nexit 126\n".to_owned(),
    };
    std::fs::write(&p, body).unwrap();
    set_mode(&p, 0o755).unwrap();
    p
}

/// No entry in the fake home is the install's work directory.
fn assert_no_work_dir(f: &Fake) {
    let left: Vec<String> = std::fs::read_dir(&f.home)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".irsync-install"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A fresh home stays as it was: no `.local`, no work directory.
fn assert_nothing_installed(f: &Fake) {
    assert!(!f.home.join(".local").exists());
    assert_no_work_dir(f);
}

/// `fileset` and the three man pages are in place under `~/.local`.
fn assert_extras_installed(f: &Fake) {
    let fileset = f.home.join(".local/bin/fileset");
    assert_ne!(mode_of(&fileset.metadata().unwrap()) & 0o111, 0);
    for page in ["man1/irsync.1", "man1/fileset.1", "man5/irsync.toml.5"] {
        let p = f.home.join(".local/share/man").join(page);
        assert!(p.is_file(), "{} missing", p.display());
    }
}

/// No HTML under `~/.local`: the client sends none (ADR-0051).
fn assert_no_html_sent(f: &Fake) {
    let doc = f.home.join(".local/share/doc/irsync");
    assert!(!doc.exists(), "{} exists", doc.display());
}

/// A server that downloads the release itself gets its book, as from
/// the installer run by hand.
fn assert_book_installed(f: &Fake) {
    let p = f
        .home
        .join(".local/share/doc/irsync/book/man/irsync.1.html");
    assert!(p.is_file(), "{} missing", p.display());
}

#[test]
fn install_rejects_a_copy_that_reports_another_version() {
    let f = fake(None);
    set_exe_override(fake_exe(&f, Some("irsync 9.9.9 (other)")));
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("does not run on myserver"), "{e}");
    assert!(e.contains("Nothing was changed"), "{e}");
    assert_nothing_installed(&f);
}

#[test]
fn install_rejects_a_copy_that_does_not_run() {
    let f = fake(None);
    set_exe_override(fake_exe(&f, None));
    let p = probe(&f.rsh, "myserver").unwrap();
    let e = install(&f.rsh, "myserver", &p, false)
        .unwrap_err()
        .to_string();
    assert!(e.contains("does not run on myserver"), "{e}");
    assert_nothing_installed(&f);
}

#[test]
fn a_rejected_copy_keeps_the_old_binary() {
    let f = fake(None);
    let dst = f.home.join(REMOTE_BIN);
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    std::fs::write(&dst, "#!/bin/sh\necho 'irsync 0.0.1 (old)'\n").unwrap();
    set_mode(&dst, 0o755).unwrap();
    set_exe_override(fake_exe(&f, Some("irsync 9.9.9 (other)")));
    let p = probe(&f.rsh, "myserver").unwrap();
    install(&f.rsh, "myserver", &p, false).unwrap_err();
    assert!(std::fs::read_to_string(&dst)
        .unwrap()
        .contains("0.0.1 (old)"));
    assert_eq!(std::fs::read_dir(dst.parent().unwrap()).unwrap().count(), 1);
    assert_no_work_dir(&f);
}

/// A server command that prints nothing does not shift the lines after
/// it: with a silent `uname -sm`, the host name is still the host name
/// and the version line is not taken for it.
#[test]
fn probe_keeps_its_lines_apart_when_one_is_empty() {
    let f = fake(None);
    // No stand-in from the fake ssh: the `uname` below is the one found.
    // SAFETY: `f` holds ENV (see there).
    unsafe { std::env::remove_var("FAKE_SSH_HOSTNAME") };
    let bin = f.aux.join("fake-bin");
    std::fs::create_dir(&bin).unwrap();
    let uname = bin.join("uname");
    std::fs::write(
        &uname,
        "#!/bin/sh\nif [ \"$1\" = -n ]; then echo myserver.example.com; fi\n",
    )
    .unwrap();
    set_mode(&uname, 0o755).unwrap();
    let wrapper = script(
        &f,
        "quiet-uname-ssh",
        &format!(
            "PATH={}:$PATH exec {} \"$@\"",
            bin.display(),
            fake_ssh().display()
        ),
    );
    let p = probe(&wrapper, "192.168.1.5").unwrap();
    assert_eq!((p.os, p.arch), (None, None));
    assert_eq!(p.hostname.as_deref(), Some("myserver"));
    assert_eq!(p.installed, None);
    assert!(!p.root || is_root());
    // With irsync there, its version is the version, not the host name.
    let exe = f.home.join(irsync_cli::ssh::client::REMOTE_BIN);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "#!/bin/sh\necho irsync 9.9.9\necho more\n").unwrap();
    set_mode(&exe, 0o755).unwrap();
    let p = probe(&wrapper, "192.168.1.5").unwrap();
    assert_eq!(p.hostname.as_deref(), Some("myserver"));
    assert_eq!(p.installed.as_deref(), Some("irsync 9.9.9"));
}

/// A stand-in irsync at `~/.local/bin/irsync` on the fake server:
/// `--version` prints `version`, `ssh-info` prints `info` (or fails, as
/// an irsync from before `ssh-info` does, when it is `None`).
fn server_irsync(f: &Fake, version: &str, info: Option<&str>) {
    let exe = f.home.join(REMOTE_BIN);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    let info = match info {
        Some(i) => format!("printf '%s' '{i}'"),
        None => "echo \"error: unrecognized subcommand 'ssh-info'\" >&2; exit 2".to_string(),
    };
    std::fs::write(
        &exe,
        format!(
            "#!/bin/sh\ncase \"$1\" in --version) echo '{version}' ;; ssh-info) {info} ;; *) exit 2 ;; esac\n"
        ),
    )
    .unwrap();
    set_mode(&exe, 0o755).unwrap();
}

#[test]
fn probe_reads_what_the_server_speaks() {
    let f = fake(Some("Linux x86_64"));
    server_irsync(
        &f,
        "irsync 9.9.9",
        Some("version=9.9.9\nprotocols=14,15\nsetup=1\nclient=no\ndaemon=yes\nrunning=yes\n"),
    );
    let p = probe(&f.rsh, "myserver").unwrap();
    assert_eq!(p.installed.as_deref(), Some("irsync 9.9.9"));
    let info = p.info.expect("ssh-info was read");
    assert_eq!(info.version, "9.9.9");
    assert_eq!(
        info.speaks,
        Speaks {
            protocols: vec![14, 15],
            setup: vec![1]
        }
    );
    assert!(!info.client);
    assert!(info.daemon);
}

#[test]
fn probe_of_an_irsync_without_ssh_info_has_no_info() {
    let f = fake(Some("Linux x86_64"));
    server_irsync(&f, "irsync 0.1.0-beta.9", None);
    let p = probe(&f.rsh, "myserver").unwrap();
    assert_eq!(p.installed.as_deref(), Some("irsync 0.1.0-beta.9"));
    assert_eq!(p.info, None);
}

#[test]
fn probe_of_an_unreadable_ssh_info_has_no_info() {
    let f = fake(Some("Linux x86_64"));
    server_irsync(&f, "irsync 9.9.9", Some("something else entirely\n"));
    assert_eq!(probe(&f.rsh, "myserver").unwrap().info, None);
}

#[test]
fn probe_reads_this_build_on_the_server() {
    let f = fake(None);
    let exe = f.home.join(REMOTE_BIN);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    symlink(Path::new(env!("CARGO_BIN_EXE_irsync")), &exe).unwrap();
    let p = probe(&f.rsh, "myserver").unwrap();
    let info = p.info.expect("ssh-info was read");
    assert_eq!(info.speaks, Speaks::this_build());
    assert_eq!(
        format!("irsync {}", info.version),
        format!("irsync {}", *LONG_VERSION)
    );
    assert!(!info.daemon);
}
