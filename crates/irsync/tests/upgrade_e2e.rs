//! `irsync update [HOST]`: which release it picks, what it asks, and what
//! it installs, here and on a server over (fake) ssh. The releases are
//! fake, and so is the irsync in them: it logs how it was called.
#![cfg(unix)]

mod common;
#[path = "common/release.rs"]
mod release;
#[path = "common/signing.rs"]
mod signing;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use irsync_engine::build_info::LONG_VERSION;
use irsync_engine::platform::testutil::set_mode;

/// Newer than any irsync that runs these tests.
const NEW: &str = "99.0.0";
const MINE: &str = env!("CARGO_PKG_VERSION");

/// This machine's release target, where there is a release for it.
fn this_target() -> Option<&'static str> {
    irsync_cli::ssh::release::target_for(Some(std::env::consts::OS), Some(std::env::consts::ARCH))
}

/// The irsync these tests were built with. `home` is the temporary home.
fn built(home: &Path) -> PathBuf {
    common::irsync_command(home).get_program().into()
}

/// Copies the program at `from` to `to`, in a `cp` of its own. A copy made
/// in this process is open for writing while other tests' threads start
/// children: each child holds the file open until it runs its own program,
/// and Linux then refuses to run the copy ("Text file busy", #1270).
fn copy_program(from: &Path, to: &Path) {
    let status = Command::new("cp").arg(from).arg(to).status().unwrap();
    assert!(
        status.success(),
        "cp {} {}: {status}",
        from.display(),
        to.display()
    );
}

struct World {
    here: tempfile::TempDir,
    server: tempfile::TempDir,
    rel: tempfile::TempDir,
    /// What runs as `irsync`.
    program: PathBuf,
    /// The server's installer finds the release's files, as if it had
    /// downloaded them.
    downloads: bool,
    /// The ssh account is root.
    root: bool,
}

impl World {
    /// irsync installed here as the install script does; GitHub lists `tags`.
    fn new(tags: &[&str]) -> World {
        let here = tempfile::tempdir().unwrap();
        let program = here.path().join(".local/bin/irsync");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        let exe = built(here.path());
        if std::fs::hard_link(&exe, &program).is_err() {
            copy_program(&exe, &program);
        }
        let w = World {
            here,
            server: tempfile::tempdir().unwrap(),
            rel: tempfile::tempdir().unwrap(),
            program,
            downloads: true,
            root: false,
        };
        let list: Vec<String> = tags
            .iter()
            .map(|t| format!("{{\"tag_name\": \"{t}\"}}"))
            .collect();
        std::fs::write(w.list(), format!("[{}]", list.join(", "))).unwrap();
        w
    }

    fn list(&self) -> PathBuf {
        self.rel.path().join("releases.json")
    }

    /// Publishes irsync `version` for `target`, signed with test key `key`.
    fn publish(&self, version: &str, target: &str, key: &str) {
        let dir = self.rel.path();
        let bin = dir.join("new-irsync");
        std::fs::write(&bin, stand_in(&format!("irsync {version} (new)"))).unwrap();
        set_mode(&bin, 0o755).unwrap();
        release::full_release(dir, target, &bin);
        release::sign_sums(dir, key, &format!("irsync v{version}"));
        release::signed_installer_of(dir, key, version);
    }

    /// Puts a stand-in irsync that reports `version` on the server.
    fn server_has(&self, version: &str) {
        let bin = self.server.path().join(".local/bin/irsync");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, stand_in(version)).unwrap();
        set_mode(&bin, 0o755).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(&self.program);
        for (k, v) in common::irsync_command(self.here.path()).get_envs() {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        let fake_ssh = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-ssh");
        cmd.arg("update")
            .args(args)
            .env("SHELL", "/nonexistent/shell")
            .env("IRSYNC_RSH", fake_ssh)
            .env("FAKE_SSH_HOME", self.server.path())
            .env("FAKE_SSH_LOG", self.rel.path().join("ssh.log"))
            .env("IRSYNC_TEST_RELEASES_URL", release::url_of(&self.list()))
            .env("IRSYNC_TEST_RELEASE_URL", release::url_of(self.rel.path()))
            .env(
                "IRSYNC_TEST_RELEASE_KEYS",
                release::keys_file(self.rel.path()),
            )
            .env_remove("RUST_LOG")
            .stdin(Stdio::null());
        if self.downloads {
            cmd.env("IRSYNC_INSTALLER_ARCHIVE_DIR", self.rel.path());
        } else {
            cmd.env_remove("IRSYNC_INSTALLER_ARCHIVE_DIR");
        }
        if self.root {
            cmd.env("FAKE_SSH_ID_U", "0");
        }
        cmd.output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(o.status.success(), "update {args:?}: {err}");
        err
    }

    /// Runs an update that must stop with exit code 1.
    fn stops(&self, args: &[&str]) -> String {
        let o = self.run(args);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(o.status.code(), Some(1), "update {args:?}: {err}");
        err
    }
}

/// An irsync that prints `version` and logs every call beside itself.
fn stand_in(version: &str) -> String {
    format!(
        "#!/bin/sh\necho \"$*\" >> \"$0.calls\"\n\
         case \"$1\" in --version) echo '{version}' ;; ssh-info) exit 2 ;; esac\n"
    )
}

/// Whether the irsync in `home` is the published stand-in of `version`.
fn has(home: &Path, version: &str) -> bool {
    std::fs::read(home.join(".local/bin/irsync")).unwrap()
        == stand_in(&format!("irsync {version} (new)")).into_bytes()
}

/// The `irsync setup` calls the installer made in `home`.
fn setups(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join(".local/bin/irsync.calls"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with("setup"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_newer_stable_release_is_installed_here() {
    let Some(target) = this_target() else { return };
    let w = World::new(&["v100.0.0-alpha.1", "v99.0.0", "v0.0.1"]);
    w.publish(NEW, target, "a");
    let err = w.ok(&["--yes"]);
    assert!(has(w.here.path(), NEW), "{err}");
    assert!(err.contains("updated irsync here to 99.0.0"), "{err}");
    // The roles the machine has stay; nothing more is asked.
    assert_eq!(setups(w.here.path()), ["setup --yes"]);
}

#[test]
fn without_a_terminal_and_yes_nothing_changes_here() {
    let Some(target) = this_target() else { return };
    let w = World::new(&["v99.0.0"]);
    w.publish(NEW, target, "a");
    let err = w.stops(&[]);
    assert!(err.contains("--yes"), "{err}");
    assert!(err.contains("Nothing was changed"), "{err}");
    assert!(!has(w.here.path(), NEW));
}

#[test]
fn no_newer_release_is_up_to_date() {
    for tags in [&[][..], &["v0.0.1", "v99.0.0-alpha.1"]] {
        let w = World::new(tags);
        let err = w.ok(&[]);
        assert!(err.contains("up to date"), "{tags:?}: {err}");
        assert!(setups(w.here.path()).is_empty());
    }
}

/// `--beta` and `--alpha` look at more releases, here and for a server.
#[test]
fn a_channel_flag_picks_a_newer_pre_release() {
    let Some(target) = this_target() else { return };
    for (flag, version) in [("--beta", "100.0.0-beta.1"), ("--alpha", "101.0.0-alpha.1")] {
        let w = World::new(&["v101.0.0-alpha.1", "v100.0.0-beta.1", "v99.0.0"]);
        w.publish(version, target, "a");
        w.server_has("irsync 0.0.1 (old)");
        let err = w.ok(&[flag, "--yes"]);
        assert!(has(w.here.path(), version), "{flag}: {err}");
        // The stand-in is no irsync to run: go on with the real one.
        let mut w = w;
        w.program = built(w.here.path());
        let err = w.ok(&[flag, "--yes", "myserver"]);
        assert!(has(w.server.path(), version), "{flag}: {err}");
    }
}

/// The message names the releases it looked at.
#[test]
fn up_to_date_names_the_channel() {
    let w = World::new(&["v0.0.1"]);
    let err = w.ok(&["--beta"]);
    assert!(err.contains("no beta or stable release is newer"), "{err}");
    let err = w.ok(&["--alpha"]);
    assert!(err.contains("no release is newer"), "{err}");
}

#[test]
fn force_reinstalls_this_version_here() {
    let Some(target) = this_target() else { return };
    let w = World::new(&[]);
    w.publish(MINE, target, "a");
    let err = w.ok(&["--force", "--yes"]);
    assert!(has(w.here.path(), MINE), "{err}");
}

/// A copy from Homebrew, apt or cargo gets no second irsync beside it.
#[test]
fn a_copy_the_installer_did_not_place_is_left_alone() {
    let Some(target) = this_target() else { return };
    let mut w = World::new(&["v99.0.0"]);
    w.publish(NEW, target, "a");
    std::fs::remove_file(&w.program).unwrap();
    w.program = built(w.here.path());
    let err = w.stops(&["--yes"]);
    assert!(err.contains("the way you installed it"), "{err}");
    assert!(!w.here.path().join(".local/bin/irsync").exists());
    let err = w.ok(&["--yes", "--force"]);
    assert!(has(w.here.path(), NEW), "{err}");
    assert!(err.contains("comes first on your PATH"), "{err}");
}

#[test]
fn a_release_signed_with_another_key_is_refused() {
    let Some(target) = this_target() else { return };
    let w = World::new(&["v99.0.0"]);
    w.publish(NEW, target, "b");
    let err = w.stops(&["--yes"]);
    assert!(err.contains("signature check"), "{err}");
    assert!(!has(w.here.path(), NEW));
}

#[test]
fn an_unreadable_release_list_stops_it() {
    let w = World::new(&[]);
    for text in [None, Some("{\"message\": \"rate limit\"}")] {
        match text {
            Some(t) => std::fs::write(w.list(), t).unwrap(),
            None => std::fs::remove_file(w.list()).unwrap(),
        }
        let err = w.stops(&["--yes"]);
        assert!(err.contains("list of releases"), "{err}");
    }
}

/// The server downloads the release itself, and keeps its roles: no client
/// key is made and no daemon added.
#[test]
fn a_server_is_updated_to_the_newer_stable_release() {
    let Some(target) = this_target() else { return };
    let w = World::new(&["v99.0.0"]);
    w.publish(NEW, target, "a");
    w.server_has("irsync 0.0.1 (old)");
    let err = w.ok(&["--yes", "myserver"]);
    assert!(has(w.server.path(), NEW), "{err}");
    assert_eq!(setups(w.server.path()), ["setup --client=no --yes"]);
    assert!(
        err.contains("updated myserver from irsync 0.0.1 (old) to 99.0.0"),
        "{err}"
    );
    // The server is ahead of this machine now.
    assert!(err.contains("irsync update"), "{err}");
    assert!(!err.contains("sending the files"), "{err}");
}

#[test]
fn a_server_that_cannot_download_gets_the_files_from_here() {
    let Some(target) = this_target() else { return };
    let mut w = World::new(&["v99.0.0"]);
    w.publish(NEW, target, "a");
    w.downloads = false;
    w.server_has("irsync 0.0.1 (old)");
    let err = w.ok(&["--yes", "myserver"]);
    assert!(err.contains("sending the files from here"), "{err}");
    assert!(has(w.server.path(), NEW), "{err}");
    // The installer that ran is the release's own.
    assert!(err.contains("installed irsync 99.0.0"), "{err}");
    assert_eq!(setups(w.server.path()), ["setup --client=no --yes"]);
}

/// With no newer stable release a server gets this irsync's own version.
#[test]
fn a_server_gets_this_version_when_no_stable_release_is_newer() {
    let Some(target) = this_target() else { return };
    let w = World::new(&["v0.0.2"]);
    w.publish(MINE, target, "a");
    w.server_has("irsync 0.0.1 (old)");
    let err = w.ok(&["--yes", "myserver"]);
    assert!(has(w.server.path(), MINE), "{err}");
    assert_eq!(setups(w.server.path()), ["setup --client=no --yes"]);
}

#[test]
fn a_server_is_asked_about_first() {
    let w = World::new(&["v99.0.0"]);
    w.server_has("irsync 0.0.1 (old)");
    let err = w.stops(&["myserver"]);
    assert!(err.contains("myserver runs irsync 0.0.1 (old)"), "{err}");
    assert!(err.contains("--yes"), "{err}");
    assert!(!has(w.server.path(), NEW));
}

#[test]
fn a_server_with_this_build_is_up_to_date() {
    let w = World::new(&[]);
    w.server_has(&format!("irsync {}", *LONG_VERSION));
    let err = w.ok(&["myserver"]);
    assert!(err.contains("myserver is up to date"), "{err}");
    assert!(setups(w.server.path()).is_empty());
}

#[test]
fn a_newer_server_is_downgraded_only_with_force() {
    let Some(target) = this_target() else { return };
    let w = World::new(&["v99.0.0"]);
    w.publish(NEW, target, "a");
    w.server_has("irsync 100.0.0 (newer)");
    let err = w.stops(&["--yes", "myserver"]);
    assert!(err.contains("newer than 99.0.0"), "{err}");
    assert!(err.contains("--force"), "{err}");
    assert!(!has(w.server.path(), NEW));
    w.ok(&["--yes", "-f", "myserver"]);
    assert!(has(w.server.path(), NEW));
}

#[test]
fn a_server_without_irsync_is_left_to_pair() {
    let w = World::new(&["v99.0.0"]);
    let err = w.stops(&["--yes", "myserver"]);
    assert!(err.contains("irsync pair myserver"), "{err}");
    assert!(!w.server.path().join(".local").exists());
}
