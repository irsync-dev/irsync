//! Every call into the operating system goes through the `irsync-platform`
//! crate, so a new platform is one new file there. This test holds the other
//! crates to that: no platform API in their sources, and no platform crate in
//! their manifests.

use std::path::{Path, PathBuf};

const BANNED: [&str; 7] = [
    "nix::",
    "libc::",
    "std::os::unix",
    "std::os::windows",
    "std::os::fd",
    "windows_sys",
    "winapi_util",
];

/// Banned in `crates/irsync/src/` only: an operating system named in product
/// code. A choice by system gets a name in `irsync-platform` instead (such as
/// `platform::tar_writes_xattrs`). Tests may still be switched on or off
/// by system with `#[cfg(target_os = ...)]`.
const BANNED_IN_SRC: &str = "target_os";

/// The `.rs` files below `dir`, at any depth.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Whether `line` names `word` at the start of a name, not as the tail of a
/// longer one: `unix::` does not name `nix::`.
fn names(line: &str, word: &str) -> bool {
    line.match_indices(word).any(|(i, _)| {
        !line[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Crates that are test and tooling programs of their own, with calls into the
/// system that are not irsync's: they stay out of both rules. Each is a
/// binary or harness that no product code depends on.
const OWN_SYSTEM_CALLS: [&str; 4] = ["filegen", "fileset", "irsync-netstress", "irsync-stress"];

/// The crates directory and the directories of the crates in it, sorted.
fn crate_dirs() -> (PathBuf, Vec<PathBuf>) {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = crate_dir.parent().unwrap().to_path_buf();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&crates)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("Cargo.toml").is_file())
        .collect();
    dirs.sort();
    (crates, dirs)
}

fn is_checked(dir: &Path) -> bool {
    let name = dir.file_name().unwrap().to_str().unwrap();
    name != "irsync-platform" && !OWN_SYSTEM_CALLS.contains(&name)
}

#[test]
fn only_the_platform_crate_names_a_platform_api() {
    // Every .rs file under src/, tests/ and benches/ (if there is one) of
    // every crate but irsync-platform, except tests/common/ and this file.
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let (crates, dirs) = crate_dirs();
    let exempt = [
        crate_dir.join("tests").join("common"),
        crate_dir.join("tests").join("platform_rule.rs"),
    ];
    let mut files = Vec::new();
    for dir in dirs.iter().filter(|d| is_checked(d)) {
        for sub in ["src", "tests", "benches"] {
            let sub = dir.join(sub);
            if sub.is_dir() {
                rust_files(&sub, &mut files);
            }
        }
    }
    files.sort();
    assert!(
        files.contains(&crate_dir.join("src").join("lib.rs")),
        "found no sources in {}",
        crate_dir.display()
    );
    let mut offending = Vec::new();
    for file in files
        .iter()
        .filter(|f| !exempt.iter().any(|e| f.starts_with(e)))
    {
        let text = std::fs::read_to_string(file).unwrap();
        let in_src = file.starts_with(crate_dir.join("src"));
        for (i, line) in text.lines().enumerate() {
            if BANNED.iter().any(|word| names(line, word)) || (in_src && names(line, BANNED_IN_SRC))
            {
                offending.push(format!(
                    "{}:{}: {}",
                    file.strip_prefix(&crates).unwrap().display(),
                    i + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        offending.is_empty(),
        "platform APIs named outside irsync-platform:\n{}",
        offending.join("\n")
    );
}

/// The crates whose use of the system is the platform crate's job.
const PLATFORM_DEPENDENCIES: [&str; 4] = ["nix", "libc", "windows-sys", "winapi-util"];

/// Exemptions from the manifest rule: (crate, dependency, why).
const MANIFEST_EXEMPT: [(&str, &str, &str); 1] = [(
    "irsync",
    "windows-sys",
    "dev-dependency only: tests/common names one Windows constant to set a file time",
)];

/// The names in the dependency tables of `manifest`, at the top and under
/// `[target.*]`.
fn dependency_names(manifest: &toml::Table) -> Vec<String> {
    const TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
    let mut out = Vec::new();
    let mut tables: Vec<&toml::Table> = vec![manifest];
    if let Some(targets) = manifest.get("target").and_then(|t| t.as_table()) {
        tables.extend(targets.values().filter_map(|t| t.as_table()));
    }
    for table in tables {
        for key in TABLES {
            if let Some(deps) = table.get(key).and_then(|d| d.as_table()) {
                out.extend(deps.keys().cloned());
            }
        }
    }
    out
}

#[test]
fn only_the_platform_crate_depends_on_a_platform_api() {
    // nix, libc, windows-sys and winapi-util in any [dependencies],
    // [dev-dependencies] or [target.*.dependencies] of a crate other than
    // irsync-platform is a failure.
    let (crates, dirs) = crate_dirs();
    let mut offending = Vec::new();
    for dir in dirs.iter().filter(|d| is_checked(d)) {
        let name = dir.file_name().unwrap().to_str().unwrap();
        let path = dir.join("Cargo.toml");
        let manifest: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
        for dep in dependency_names(&manifest) {
            let exempt = MANIFEST_EXEMPT
                .iter()
                .any(|(c, d, _)| *c == name && *d == dep);
            if PLATFORM_DEPENDENCIES.contains(&dep.as_str()) && !exempt {
                offending.push(format!(
                    "{}: {dep}",
                    path.strip_prefix(&crates).unwrap().display()
                ));
            }
        }
    }
    assert!(
        offending.is_empty(),
        "platform crates named outside irsync-platform:\n{}",
        offending.join("\n")
    );
}
