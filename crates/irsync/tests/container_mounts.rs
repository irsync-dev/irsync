//! In a container, only folders mounted from outside it are exported, and
//! the folder picker starts at them (#1199). The container is told by
//! `IRSYNC_CONTAINER=1`; the mounts come from `IRSYNC_TEST_MOUNTS`
//! instead of the machine's mount table.
#![cfg(unix)]

mod common;

use common::irsync_bin_env;
use irsync_engine::config::settings::Settings;
use irsync_engine::manage::container::HostMounts;
use irsync_engine::manage::own_folders::OwnFolders;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// `irsync ARGS` in a container whose only mount from outside is `mounts`.
fn in_container(home: &Path, mounts: &[&Path], args: &[&str]) -> Output {
    let list = std::env::join_paths(mounts).unwrap();
    let list = PathBuf::from(list);
    irsync_bin_env(
        home,
        None,
        &[
            ("IRSYNC_CONTAINER", Path::new("1")),
            ("IRSYNC_TEST_MOUNTS", &list),
        ],
        args,
    )
}

fn config_text(home: &Path) -> Option<String> {
    fs::read_to_string(common::bin::locations(home).config.unwrap()).ok()
}

#[test]
fn export_add_takes_only_a_folder_on_a_mount() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = home.join("data");
    let photos = data.join("photos");
    for d in [photos.join("2024"), data.join("music")] {
        fs::create_dir_all(d).unwrap();
    }
    let add = |name: &str, path: &Path| {
        in_container(
            &home,
            &[&photos],
            &["export", "add", &format!("{name}:{}", path.display())],
        )
    };
    let o = add("music", &data.join("music"));
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("is in the container's own files")
            && stderr(&o).contains("mount a folder from the host there"),
        "{}",
        stderr(&o)
    );
    assert_eq!(config_text(&home), None, "a config was written");
    // Above the mount: its other folders are the container's own.
    assert!(!add("data", &data).status.success());
    for (name, path) in [("photos", photos.clone()), ("y2024", photos.join("2024"))] {
        let o = add(name, &path);
        assert!(o.status.success(), "{name}: {}", stderr(&o));
    }
    // Outside a container the same folder is fine.
    let o = irsync_bin_env(
        &home,
        None,
        &[],
        &[
            "export",
            "add",
            &format!("music:{}", data.join("music").display()),
        ],
    );
    assert!(o.status.success(), "{}", stderr(&o));
}

/// The rule the daemon applies to exports already in the file: one in the
/// container's own files breaks it, with the error `export add` gives.
#[test]
fn a_saved_export_off_the_mounts_breaks_the_rule() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (data, mounted) = (root.join("data"), root.join("data/photos"));
    fs::create_dir_all(&mounted).unwrap();
    let settings = Settings {
        state_dir: root.join("state"),
        ..Settings::default()
    };
    let config = root.join("config/irsync.toml");
    let own = OwnFolders::with_container(
        &config,
        &settings,
        Some(HostMounts::from_points([mounted.clone()])),
    );
    assert!(own.check(&mounted).is_ok());
    let err = own.check(&data.join("music")).unwrap_err().to_string();
    assert!(err.contains("is in the container's own files"), "{err}");
    // Not in a container: no such rule.
    let own = OwnFolders::with_container(&config, &settings, None);
    assert!(own.check(&data.join("music")).is_ok());
}
