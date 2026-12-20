//! The admin folder picker (ADR-0059): the folders directly inside a path,
//! only under `[daemon] browse_roots`, never irsync's own folders or what
//! holds them, nothing inside the state directory, links resolved. A path
//! it will not look into is answered like one that does not exist.

mod common;

use irsync_daemon::manage::folders::{list, MAX_FOLDERS};
use irsync_engine::config::settings::{DaemonSettings, Settings};
use irsync_engine::manage::own_folders::OwnFolders;
use std::fs;
use std::path::{Path, PathBuf};

/// A home with the config and keys in `.config/irsync`, the state in
/// `.local/state/irsync`, folders of the user's own and a file. Returns
/// the home, made canonical, and its own folders.
fn layout(dir: &Path) -> (PathBuf, OwnFolders) {
    let home = dir.canonicalize().unwrap();
    let config = home.join(".config/irsync");
    let state = home.join(".local/state/irsync");
    for d in [
        config.clone(),
        state.join("index"),
        home.join("Photos/2024"),
        home.join("Music"),
        home.join(".hidden"),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(home.join("notes.txt"), b"x").unwrap();
    let settings = Settings {
        identity: config.join("id_ed25519"),
        state_dir: state,
        daemon: DaemonSettings {
            identity: config.join("daemon_ed25519"),
            ..DaemonSettings::default()
        },
        ..Settings::default()
    };
    (home, OwnFolders::of(&config.join("irsync.toml"), &settings))
}

fn home_root() -> Vec<PathBuf> {
    vec![PathBuf::from("~")]
}

#[test]
fn the_home_lists_its_folders_but_not_files_or_what_holds_irsyncs_own() {
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    let f = list("~", &home_root(), Some(&home), &own).unwrap();
    // `.config` and `.local` hold the config and the state: not offered.
    assert_eq!(f.names, [".hidden", "Music", "Photos"]);
    assert!(!f.more);
    assert_eq!(f.path, home.to_string_lossy());
    assert_eq!(f.roots, [home.to_string_lossy()]);
    let f = list("~/Photos", &home_root(), Some(&home), &own).unwrap();
    assert_eq!(f.names, ["2024"]);
    // The same folder by its absolute path.
    let abs = home.join("Photos").to_string_lossy().into_owned();
    assert_eq!(
        list(&abs, &home_root(), Some(&home), &own).unwrap().names,
        ["2024"]
    );
}

#[test]
fn no_path_answers_the_roots_only() {
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    let roots = vec![PathBuf::from("~/Photos"), home.join("Music")];
    let f = list("", &roots, Some(&home), &own).unwrap();
    assert_eq!(
        f.roots,
        [
            home.join("Photos").to_string_lossy(),
            home.join("Music").to_string_lossy()
        ]
    );
    assert!(f.names.is_empty() && f.path.is_empty());
}

#[test]
fn outside_the_roots_the_state_and_missing_paths_are_refused_alike() {
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    let roots = vec![PathBuf::from("~/Photos")];
    let refused = |path: &str, roots: &[PathBuf]| {
        let e = list(path, roots, Some(&home), &own).unwrap_err();
        assert_eq!(e, format!("no folder {path} to look into"));
    };
    refused("~", &roots);
    refused("~/Music", &roots);
    refused("~/Photos/..", &roots);
    refused("~/Photos/missing", &roots);
    refused("~/notes.txt", &home_root());
    refused("relative/path", &home_root());
    refused("~/.local/state/irsync", &home_root());
    refused("~/.local/state/irsync/index", &home_root());
    // No roots: nothing to look into.
    refused("~", &[]);
    // Inside a root, only the folders under it.
    assert_eq!(
        list("~/Photos", &roots, Some(&home), &own).unwrap().names,
        ["2024"]
    );
}

#[test]
fn a_tilde_with_no_home_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (_home, own) = layout(dir.path());
    let f = list("", &home_root(), None, &own).unwrap();
    assert!(f.roots.is_empty());
    assert!(list("~", &home_root(), None, &own).is_err());
}

#[test]
fn links_are_followed_and_must_stay_under_a_root() {
    if !common::symlinks_available() {
        eprintln!("skipping: no symlinks");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(outside.path().join("secret")).unwrap();
    let (home, own) = layout(dir.path());
    let link = |target: &Path, name: &str| {
        irsync_engine::platform::testutil::symlink(target, &home.join(name)).unwrap();
    };
    link(outside.path(), "away");
    link(&home.join("Photos"), "pics");
    link(&home.join(".config/irsync"), "conf");
    link(&home.join(".local/state/irsync"), "state");
    let f = list("~", &home_root(), Some(&home), &own).unwrap();
    // `pics` leads to a folder that may be offered; `away` leaves the
    // root, `conf` and `state` lead to irsync's own folders.
    assert_eq!(f.names, [".hidden", "Music", "Photos", "pics"]);
    assert_eq!(
        list("~/pics", &home_root(), Some(&home), &own)
            .unwrap()
            .names,
        ["2024"]
    );
    for p in ["~/away", "~/state", "~/state/index"] {
        assert!(list(p, &home_root(), Some(&home), &own).is_err(), "{p}");
    }
}

#[test]
fn a_crowded_folder_says_there_is_more() {
    let dir = tempfile::tempdir().unwrap();
    let (home, own) = layout(dir.path());
    let many = home.join("many");
    for i in 0..=MAX_FOLDERS {
        fs::create_dir_all(many.join(format!("d{i:05}"))).unwrap();
    }
    let f = list("~/many", &home_root(), Some(&home), &own).unwrap();
    assert_eq!(f.names.len(), MAX_FOLDERS);
    assert!(f.more);
    assert_eq!(f.names[0], "d00000");
}
