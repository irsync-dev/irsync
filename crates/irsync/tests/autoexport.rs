//! Where the daemon puts the automatic export for a path a client with
//! `all_paths` reached.

use std::path::Path;
use std::time::Duration;

use irsync_daemon::authz::{Access, Authorizer, FileAuthorizer};
use irsync_daemon::autoexport::{auto_export_dir, check_root, AutoExportError};
use irsync_engine::config::paths::Paths;

/// A `state_dir` line for a config in `dir`: adding an automatic export
/// saves the file, and the save then looks for a running daemon in a state
/// folder of the test's own, not in the default one of whoever runs the
/// tests (#275).
fn state_line(dir: &Path) -> String {
    format!(
        "state_dir = {:?}\n",
        dir.join("state").display().to_string()
    )
}

#[test]
fn auto_export_dir_dir_is_itself() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(
        auto_export_dir(tmp.path(), false, false, false).unwrap(),
        tmp.path()
    );
    assert_eq!(
        auto_export_dir(tmp.path(), true, false, false).unwrap(),
        tmp.path()
    );
}

#[test]
fn auto_export_dir_file_uses_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("hostname");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(
        auto_export_dir(&file, false, false, false).unwrap(),
        tmp.path()
    );
    assert_eq!(
        auto_export_dir(&file, true, false, false).unwrap(),
        tmp.path()
    );
}

#[test]
fn auto_export_dir_missing_push_creates_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let new = tmp.path().join("new");
    assert_eq!(auto_export_dir(&new, true, false, false).unwrap(), new);
    assert!(new.is_dir(), "the push target was not created");
}

/// A dry run makes nothing: the push target is returned as it would be
/// made, and its parent is still checked (#456).
#[test]
fn auto_export_dir_missing_dry_run_push_creates_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let new = tmp.path().join("new");
    assert_eq!(auto_export_dir(&new, true, false, true).unwrap(), new);
    assert!(!new.exists(), "a dry run created the push target");
    assert_eq!(
        auto_export_dir(&new.join("deeper"), true, false, true),
        Err(AutoExportError::NotFound)
    );
}

#[test]
fn missing_file_dest_exports_parent_and_creates_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let new = tmp.path().join("new.iso");
    assert_eq!(
        auto_export_dir(&new, true, true, false),
        Ok(tmp.path().to_path_buf())
    );
    assert!(!new.exists());
}

#[test]
fn existing_dir_with_file_dest_is_itself() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(
        auto_export_dir(tmp.path(), true, true, false),
        Ok(tmp.path().to_path_buf())
    );
}

#[test]
fn auto_export_dir_is_never_the_filesystem_root() {
    assert_eq!(
        auto_export_dir(Path::new("/"), false, false, false),
        Err(AutoExportError::Root)
    );
    assert_eq!(
        auto_export_dir(Path::new("/"), true, false, false),
        Err(AutoExportError::Root)
    );
    assert_eq!(check_root(Path::new("/")), Err(AutoExportError::Root));
}

#[test]
#[cfg(unix)]
fn auto_export_dir_refuses_non_utf8_before_creating() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp
        .path()
        .join(irsync_engine::platform::testutil::name_from_bytes(
            b"caf\xe9",
        ));
    assert_eq!(
        auto_export_dir(&bad, true, false, false),
        Err(AutoExportError::NotUtf8)
    );
    assert!(!bad.exists(), "a refused root was created");
}

fn id(n: u8) -> iroh::EndpointId {
    iroh::SecretKey::from_bytes(&[n; 32]).public()
}

/// Another editor holding the config lock briefly does not fail the add:
/// it waits for the lock.
#[test]
fn file_authorizer_waits_for_the_config_lock() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("irsync.toml");
    irsync_engine::fs::private::write(
        &config,
        format!(
            "{}[clients.c]\nclient_id = \"{}\"\nall_paths = \"rw\"\n",
            state_line(dir.path()),
            id(1)
        ),
    )
    .unwrap();
    let lock = dir.path().join("irsync.toml.lock");
    std::fs::write(&lock, b"").unwrap();
    let release = std::thread::spawn({
        let lock = lock.clone();
        move || {
            std::thread::sleep(Duration::from_millis(300));
            std::fs::remove_file(lock).unwrap();
        }
    });
    let authz = FileAuthorizer::new(Paths::resolve(Some(&config)));
    let root = dir.path().join("data");
    std::fs::create_dir(&root).unwrap();
    authz
        .add_auto_export(&root, id(1), Access::ReadWrite)
        .expect("add after the lock is released");
    release.join().unwrap();
    let snap = authz.snapshot().unwrap();
    let auto: Vec<_> = snap.exports.values().filter(|e| e.auto).collect();
    assert_eq!(auto.len(), 1, "{:?}", snap.exports);
    assert_eq!(auto[0].path, root);
    assert!(!lock.exists());
}

/// A lock that another editor is just releasing does not fail the add
/// either: on Windows the lock file can linger for a moment as "being
/// deleted", where creating a new one is refused with "access denied".
#[test]
#[cfg(windows)]
fn file_authorizer_waits_for_a_config_lock_being_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("irsync.toml");
    irsync_engine::fs::private::write(
        &config,
        format!(
            "{}[clients.c]\nclient_id = \"{}\"\nall_paths = \"rw\"\n",
            state_line(dir.path()),
            id(1)
        ),
    )
    .unwrap();
    let lock = dir.path().join("irsync.toml.lock");
    std::fs::write(&lock, b"").unwrap();
    let deleting = irsync_engine::platform::testutil::start_deleting(&lock).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(deleting);
    });
    let authz = FileAuthorizer::new(Paths::resolve(Some(&config)));
    let root = dir.path().join("data");
    std::fs::create_dir(&root).unwrap();
    authz
        .add_auto_export(&root, id(1), Access::ReadWrite)
        .expect("add after the lock is released");
    release.join().unwrap();
    let snap = authz.snapshot().unwrap();
    assert_eq!(snap.exports.values().filter(|e| e.auto).count(), 1);
    assert!(!lock.exists());
}

#[test]
fn auto_export_dir_missing_pull_is_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(
        auto_export_dir(&tmp.path().join("nope"), false, false, false),
        Err(AutoExportError::NotFound)
    );
}

#[test]
fn auto_export_dir_missing_parent_is_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let deep = tmp.path().join("no/such");
    assert_eq!(
        auto_export_dir(&deep, true, false, false),
        Err(AutoExportError::NotFound)
    );
    assert_eq!(
        auto_export_dir(&deep, false, false, false),
        Err(AutoExportError::NotFound)
    );
    // A parent that is a file is no directory to export either.
    let file = tmp.path().join("f");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(
        auto_export_dir(&file.join("x"), true, false, false),
        Err(AutoExportError::NotFound)
    );
}

#[test]
fn auto_export_names_the_client_by_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("irsync.toml");
    irsync_engine::fs::private::write(
        &config,
        format!(
            "{}[clients.laptop]\nclient_id = \"{}\"\nall_paths = \"rw\"\n",
            state_line(dir.path()),
            id(1)
        ),
    )
    .unwrap();
    let authz = FileAuthorizer::new(Paths::resolve(Some(&config)));
    let root = dir.path().join("data");
    std::fs::create_dir(&root).unwrap();
    authz
        .add_auto_export(&root, id(1), Access::ReadWrite)
        .unwrap();
    let snap = authz.snapshot().unwrap();
    let auto: Vec<_> = snap.exports.values().filter(|e| e.auto).collect();
    assert_eq!(auto.len(), 1, "{:?}", snap.exports);
    assert_eq!(auto[0].rw, ["laptop"]);
    assert!(!std::fs::read_to_string(&config)
        .unwrap()
        .contains(&format!("rw = [\"{}\"]", id(1))));
}
