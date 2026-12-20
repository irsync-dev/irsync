//! Exports never hold irsync's own files (ADR-0059): the folder of the
//! config file, the folders of the keys and the state directory may not
//! lie inside an export, and no export may lie inside the state
//! directory. Refused by every command that writes an export, and a
//! hand-written one is not served.

mod common;

use common::irsync_bin as irsync;
use irsync_daemon::authz::{Authorizer, FileAuthorizer};
use irsync_engine::config::paths::Paths;
use irsync_engine::config::settings::{DaemonSettings, Settings, WebAdminSettings};
use irsync_engine::manage::own_folders::OwnFolders;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// A home as a fresh install lays it out: the config and both keys in
/// `.config/irsync`, the state in `.local/state/irsync`, and a folder of
/// the user's own. Returns the home, made canonical, and its own folders.
fn layout(dir: &Path) -> (PathBuf, OwnFolders) {
    let home = dir.canonicalize().unwrap();
    let config = home.join(".config/irsync");
    let state = home.join(".local/state/irsync");
    for d in [
        &config,
        &state,
        &home.join("photos"),
        &home.join(".configx"),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    let settings = Settings {
        identity: config.join("id_ed25519"),
        state_dir: state,
        daemon: DaemonSettings {
            identity: config.join("daemon_ed25519"),
            ..DaemonSettings::default()
        },
        ..Settings::default()
    };
    let own = OwnFolders::of(&config.join("irsync.toml"), &settings);
    (home, own)
}

#[test]
fn a_folder_that_holds_an_own_folder_or_lies_inside_the_state_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    // The root of the drive the test folder is on: on Windows, `/` may be
    // another drive's.
    let root = home.ancestors().last().unwrap().to_path_buf();
    for p in [
        root,
        home.clone(),
        home.join(".config"),
        home.join(".config/irsync"),
        home.join(".local"),
        home.join(".local/state/irsync"),
    ] {
        let c = own
            .conflict(&p)
            .unwrap_or_else(|| panic!("{}", p.display()));
        assert!(!c.inside, "{}", p.display());
    }
    let c = own
        .conflict(&home.join(".local/state/irsync/index"))
        .expect("inside the state");
    assert!(c.inside);
    assert_eq!(c.own, home.join(".local/state/irsync"));
}

#[test]
fn a_sibling_or_a_folder_inside_the_config_folder_is_fine() {
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    for p in [
        home.join("photos"),
        home.join("photos/missing/deeper"),
        home.join(".configx"),
        home.join(".config/irsync/sub"),
        home.join(".config/other"),
    ] {
        assert_eq!(own.conflict(&p), None, "{}", p.display());
    }
}

#[test]
fn a_key_kept_elsewhere_counts() {
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().canonicalize().unwrap();
    let settings = Settings {
        identity: tmp.join("a/id_ed25519"),
        state_dir: tmp.join("s"),
        daemon: DaemonSettings {
            identity: tmp.join("keys/daemon_ed25519"),
            ..DaemonSettings::default()
        },
        web_admin: WebAdminSettings {
            identity: tmp.join("web/web_admin_ed25519"),
            cert_key: tmp.join("tls/web_admin_cert_key.pem"),
            ..WebAdminSettings::default()
        },
        ..Settings::default()
    };
    let own = OwnFolders::of(&tmp.join("c/irsync.toml"), &settings);
    for p in ["keys", "a", "c", "s", "s/x", "web", "tls"] {
        assert!(own.conflict(&tmp.join(p)).is_some(), "{p}");
    }
    assert_eq!(own.conflict(&tmp.join("b")), None);
}

/// A fresh machine: nothing of the config or the state is made yet. The
/// folders that would hold them are compared as written.
#[test]
fn missing_own_folders_are_compared_as_written() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let settings = Settings {
        identity: home.join(".config/irsync/id_ed25519"),
        state_dir: home.join(".local/state/irsync"),
        daemon: DaemonSettings {
            identity: home.join(".config/irsync/daemon_ed25519"),
            ..DaemonSettings::default()
        },
        ..Settings::default()
    };
    let own = OwnFolders::of(&home.join(".config/irsync/irsync.toml"), &settings);
    assert!(own.conflict(&home).is_some());
    assert!(own.conflict(&home.join(".local")).is_some());
    assert!(own
        .conflict(&home.join(".local/state/irsync/x/../y"))
        .is_some());
    assert_eq!(own.conflict(&home.join("photos")), None);
}

#[test]
fn a_link_to_an_own_folder_conflicts() {
    if !common::symlinks_available() {
        eprintln!("skipping: no symlinks");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    let link = home.join("photos/conf");
    irsync_engine::platform::testutil::symlink(&home.join(".config"), &link).unwrap();
    assert!(own.conflict(&link).is_some());
    let up = home.join("photos/up");
    irsync_engine::platform::testutil::symlink(&home, &up).unwrap();
    assert!(own.conflict(&up).is_some());
    let state = home.join("photos/st");
    irsync_engine::platform::testutil::symlink(&home.join(".local/state/irsync"), &state).unwrap();
    assert!(own.conflict(&state.join("index")).unwrap().inside);
}

#[test]
fn the_error_names_both_folders() {
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    let err = own.check(&home).unwrap_err().to_string();
    assert_eq!(
        err,
        format!(
            "cannot export {}: it holds {}, where irsync keeps its own files; export a folder that does not hold it",
            home.display(),
            home.join(".config/irsync").display()
        )
    );
    let inside = home.join(".local/state/irsync/index");
    let err = own.check(&inside).unwrap_err().to_string();
    assert_eq!(
        err,
        format!(
            "cannot export {}: it lies inside {}, where irsync keeps its state; export a folder outside it",
            inside.display(),
            home.join(".local/state/irsync").display()
        )
    );
}

/// The config file of a command run with `home`.
fn config_of(home: &Path) -> PathBuf {
    common::bin::locations(home).config.unwrap()
}

fn config_text(home: &Path) -> Option<String> {
    fs::read_to_string(config_of(home)).ok()
}

#[test]
fn export_add_of_the_home_or_into_the_state_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(home.join("photos")).unwrap();
    // Nothing of irsync's is there yet: the home is refused all the same.
    let o = irsync(
        &home,
        &["export", "add", &format!("home:{}", home.display())],
    );
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("where irsync keeps its own files"),
        "{}",
        stderr(&o)
    );
    assert_eq!(config_text(&home), None, "a config was written");
    let o = irsync(
        &home,
        &[
            "export",
            "add",
            &format!("photos:{}", home.join("photos").display()),
        ],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let before = config_text(&home);
    // Where `irsync_bin` keeps the state.
    let state = home.join("xdg/irsync");
    fs::create_dir_all(state.join("index")).unwrap();
    for (target, why) in [
        (
            format!("conf:{}", config_of(&home).parent().unwrap().display()),
            "where irsync keeps its own files",
        ),
        (
            format!("idx:{}", state.join("index").display()),
            "where irsync keeps its state",
        ),
    ] {
        let o = irsync(&home, &["export", "add", &target]);
        assert!(
            !o.status.success(),
            "{target}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            stderr(&o)
        );
        assert!(stderr(&o).contains(why), "{target}: {}", stderr(&o));
        assert_eq!(config_text(&home), before, "{target}: the config changed");
    }
}

#[test]
fn export_add_of_a_link_to_the_config_folder_is_refused() {
    if !common::symlinks_available() {
        eprintln!("skipping: no symlinks");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let conf = config_of(&home).parent().unwrap().to_path_buf();
    fs::create_dir_all(&conf).unwrap();
    fs::create_dir_all(home.join("photos")).unwrap();
    let link = home.join("photos/conf");
    irsync_engine::platform::testutil::symlink(&conf, &link).unwrap();
    let o = irsync(
        &home,
        &["export", "add", &format!("conf:{}", link.display())],
    );
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("where irsync keeps its own files"),
        "{}",
        stderr(&o)
    );
    assert_eq!(config_text(&home), None);
}

/// `config set` changes a path by another route: refused the same way.
/// So is a `state_dir` moved inside an export.
#[test]
fn config_set_cannot_make_an_export_hold_an_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(home.join("photos")).unwrap();
    let photos = home.join("photos");
    let o = irsync(
        &home,
        &["export", "add", &format!("photos:{}", photos.display())],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let before = config_text(&home);
    let path_value = home.display().to_string();
    let state_value = photos.join("state").display().to_string();
    for args in [
        ["config", "set", "exports.photos.path", path_value.as_str()],
        ["config", "set", "state_dir", state_value.as_str()],
    ] {
        let o = irsync(&home, &args);
        assert!(!o.status.success(), "{args:?}");
        assert!(
            stderr(&o).contains("cannot export"),
            "{args:?}: {}",
            stderr(&o)
        );
        assert_eq!(config_text(&home), before, "{args:?}: the config changed");
    }
}

/// An export written into the file by hand that holds the config folder
/// is not served; the others are, and other edits still save.
#[test]
fn a_hand_written_export_of_the_home_is_skipped_and_the_rest_served() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let photos = home.join("photos");
    fs::create_dir_all(&photos).unwrap();
    let o = irsync(
        &home,
        &["export", "add", &format!("photos:{}", photos.display())],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let config = config_of(&home);
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str(&format!(
        "\n[exports.everything]\npath = {:?}\n",
        home.display().to_string()
    ));
    // Rewritten in place, so the file keeps its private mode.
    fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&config)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
        .unwrap();
    let authz = FileAuthorizer::new(Paths::resolve(Some(&config)));
    let names: Vec<String> = authz.snapshot().unwrap().exports.into_keys().collect();
    assert_eq!(names, ["photos"]);
    // Other edits still save; the hand-written export stays as it was.
    fs::create_dir_all(home.join("music")).unwrap();
    let music = home.join("music");
    let o = irsync(
        &home,
        &["export", "add", &format!("music:{}", music.display())],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(fs::read_to_string(&config)
        .unwrap()
        .contains("[exports.everything]"));
}
