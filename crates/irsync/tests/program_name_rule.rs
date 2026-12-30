//! No program the build makes has a name that Windows takes for an
//! installer (#1237).
//!
//! Windows guesses from a program's file name whether it is an installer,
//! and refuses to start one without admin rights ("The requested operation
//! requires elevation", os error 740). A test file `tests/setup_e2e.rs`
//! builds `setup_e2e-HASH.exe`, which a developer's shell then cannot
//! start, not even to list its tests, so the whole test run stops. CI does
//! not see it: its runners have admin rights. This test runs on every
//! system, so the name is refused where it is written.
//!
//! The words are the ones Windows 11 refused when tried: `setup`,
//! `update`, `instal`, `uninst` and `patch` anywhere in the name, in any
//! case. `dispatch` started, so it is let through.

#[path = "common/repo.rs"]
mod repo;

use std::path::{Path, PathBuf};

/// The word in `name` that makes Windows take the program for an
/// installer, if there is one.
fn installer_word(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase().replace("dispatch", "");
    ["setup", "update", "instal", "uninst", "patch"]
        .into_iter()
        .find(|word| name.contains(word))
}

/// The `Cargo.toml` files below `dir`, leaving out build output and
/// hidden folders.
fn manifests(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "target" && name != "node_modules" && !name.starts_with('.') {
                manifests(&path, out);
            }
        } else if name == "Cargo.toml" {
            out.push(path);
        }
    }
}

/// The names of the programs the package of `manifest` builds, each with
/// where it is written: the package and the targets its `Cargo.toml` names,
/// and the files Cargo makes a program of by itself.
fn program_names(manifest: &Path) -> Vec<(String, PathBuf)> {
    let mut names = Vec::new();
    // A `name = "..."` line of its own is the package's or a target's; a
    // dependency's is written inside braces or as a table's heading.
    for line in std::fs::read_to_string(manifest).unwrap().lines() {
        let named = line.strip_prefix("name").map(str::trim_start);
        if let Some(value) = named.and_then(|rest| rest.strip_prefix('=')) {
            let name = value.trim().trim_matches('"');
            names.push((name.to_owned(), manifest.to_path_buf()));
        }
    }
    let package = manifest.parent().unwrap();
    for folder in ["tests", "benches", "examples", "src/bin"] {
        let Ok(entries) = std::fs::read_dir(package.join(folder)) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            let is_program = if path.is_dir() {
                path.join("main.rs").is_file()
            } else {
                path.extension().is_some_and(|e| e == "rs")
            };
            if is_program {
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                names.push((name, path));
            }
        }
    }
    names
}

#[test]
fn the_words_are_the_ones_windows_refused() {
    for name in [
        "setup_e2e",
        "update_e2e",
        "my-setup-x",
        "foo_install",
        "ssh_installer",
        "uninst",
        "patch_x",
        "Updater",
    ] {
        assert!(installer_word(name).is_some(), "{name}");
    }
    for name in ["set_up_e2e", "upgrade_e2e", "dispatcher", "irsync", "inst"] {
        assert_eq!(installer_word(name), None, "{name}");
    }
}

#[test]
fn no_program_is_named_like_an_installer() {
    let Some(repo) = repo::root() else { return };
    let mut found = Vec::new();
    for dir in ["crates", "fuzz", "web"] {
        let dir = repo.join(dir);
        if dir.is_dir() {
            manifests(&dir, &mut found);
        }
    }
    found.sort();
    let names: Vec<(String, PathBuf)> = found.iter().flat_map(|m| program_names(m)).collect();
    assert!(
        names
            .iter()
            .any(|(name, at)| name == "module_file_rule" && at.ends_with("module_file_rule.rs")),
        "found no test program below {}; is the walk looking in the right place?",
        repo.display()
    );
    let offending: Vec<String> = names
        .iter()
        .filter_map(|(name, at)| {
            let word = installer_word(name)?;
            let at = at.strip_prefix(&repo).unwrap().display();
            Some(format!("  {name} ({at}): `{word}`"))
        })
        .collect();
    assert!(
        offending.is_empty(),
        "Windows takes a program with one of these words in its name for an \
         installer and will not start it without admin rights; give each \
         another name (`set_up`, `upgrade`):\n{}",
        offending.join("\n")
    );
}
