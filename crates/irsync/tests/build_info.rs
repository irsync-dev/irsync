//! The build info baked into the binary: package version, git commit and
//! whether the tree was dirty when it was built.

#[path = "common/bin.rs"]
mod bin;
#[path = "common/repo.rs"]
mod repo;

use std::process::{Command, Stdio};

use irsync_engine::build_info::{build_id, BuildInfo, LONG_VERSION};

fn irsync(args: &[&str]) -> std::process::Output {
    let home = tempfile::tempdir().unwrap();
    bin::irsync_command(home.path())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn git(args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

#[test]
fn current_build_reports_the_package_version_and_checked_out_commit() {
    let b = BuildInfo::current();
    assert_eq!(b.version, env!("CARGO_PKG_VERSION"));
    if repo::root().is_none() {
        return;
    }
    assert_eq!(b.commit, git(&["rev-parse", "HEAD"])[..9]);
    // Known one way or the other inside a checkout; the value itself can
    // lag an edit to a file that is neither Rust source nor staged.
    assert!(b.dirty.is_some());
    assert_eq!(
        b.date.as_deref(),
        Some(git(&["log", "-1", "--format=%cd", "--date=short"]).as_str())
    );
}

#[test]
fn current_build_displays_as_the_long_version() {
    assert_eq!(
        BuildInfo::current().to_string(),
        irsync_engine::build_info::build::LONG_VERSION
    );
}

#[test]
fn display_matches_esh_version() {
    let b = |dirty, date| BuildInfo::from_parts("0.1.0", Some("abc123456"), dirty, date);
    assert_eq!(
        b(Some(false), Some("2026-11-05")).to_string(),
        "0.1.0 (abc123456 2026-11-05)"
    );
    let dirty = b(Some(true), Some("2026-11-05"));
    assert_eq!(dirty.to_string(), "0.1.0 (abc123456-dirty 2026-11-05)");
    assert_eq!(dirty.commit, "abc123456");
    assert_eq!(dirty.dirty, Some(true));
    // An unknown dirty state adds no marker, as in esh-version.
    assert_eq!(
        b(None, Some("2026-11-05")).to_string(),
        "0.1.0 (abc123456 2026-11-05)"
    );
    assert_eq!(b(Some(false), None).to_string(), "0.1.0 (abc123456)");
}

#[test]
fn date_label_is_the_date_or_unknown() {
    let b = BuildInfo::from_parts("0.1.0", Some("abc123456"), None, Some("2026-11-05"));
    assert_eq!(b.date_label(), "2026-11-05");
    assert_eq!(
        BuildInfo::from_parts("0.1.0", None, None, None).date_label(),
        "unknown"
    );
}

#[test]
fn a_build_outside_a_checkout_reports_unknown() {
    let b = BuildInfo::from_parts("0.1.0", None, None, None);
    assert_eq!(b.commit, "unknown");
    assert_eq!(b.dirty, None);
    assert_eq!(b.date, None);
    assert_eq!(b.to_string(), "0.1.0");
}

#[test]
fn version_flag_prints_the_build_info() {
    let o = irsync(&["--version"]);
    assert!(o.status.success());
    assert_eq!(
        String::from_utf8(o.stdout).unwrap(),
        format!("irsync {}\n", *LONG_VERSION)
    );
}

#[test]
fn help_opens_with_the_build_info() {
    let o = irsync(&["--help"]);
    assert!(o.status.success());
    let out = String::from_utf8(o.stdout).unwrap();
    assert_eq!(
        out.lines().next().unwrap(),
        format!("irsync {}", *LONG_VERSION)
    );
    assert!(out.contains("rsync-like directory sync over iroh"), "{out}");
    // Subcommand help carries it as well.
    let o = irsync(&["daemon", "--help"]);
    assert!(o.status.success());
    let out = String::from_utf8(o.stdout).unwrap();
    assert!(out.contains(LONG_VERSION.as_str()), "{out}");
}

#[test]
fn build_info_survives_the_wire_and_an_absent_one_is_unknown() {
    let b = BuildInfo::current();
    assert_eq!(BuildInfo::from_wire(Some(&b.to_wire())), b);
    let dirty = BuildInfo::from_parts("0.2.0", Some("def567890"), Some(true), Some("2026-11-05"));
    assert_eq!(BuildInfo::from_wire(Some(&dirty.to_wire())), dirty);
    // A peer that sends no build info at all.
    let none = BuildInfo::from_wire(None);
    assert_eq!(
        (none.version.as_str(), none.commit.as_str()),
        ("unknown", "unknown")
    );
    assert_eq!(none.dirty, None);
    assert_eq!(none.date, None);
    assert_eq!(none.to_string(), "unknown");
    // A peer that sends no commit date.
    let wire = irsync_proto::v1::BuildInfo {
        version: "0.2.0".into(),
        commit: "def567890".into(),
        dirty: Some(false),
        commit_date: String::new(),
    };
    let b = BuildInfo::from_wire(Some(&wire));
    assert_eq!(b.date, None);
    assert_eq!(b.to_string(), "0.2.0 (def567890)");
}

#[test]
fn build_id_drops_only_the_commit_date() {
    assert_eq!(
        build_id("irsync 0.1.0 (abc123456 2026-11-05)"),
        "irsync 0.1.0 (abc123456)"
    );
    assert_eq!(
        build_id("irsync 0.1.0 (abc123456-dirty 2026-11-05) [netsim]"),
        "irsync 0.1.0 (abc123456-dirty) [netsim]"
    );
    // Already without a date, or without a commit: unchanged.
    for same in [
        "irsync 0.1.0 (abc123456)",
        "irsync 0.1.0",
        "",
        "irsync 0.1.0 (abc123456 2026-11-05",
        "irsync 0.1.0 (abc123456 2026-1-05)",
        "irsync 0.1.0 (abc123456 2026x11-05)",
    ] {
        assert_eq!(build_id(same), same);
    }
}

/// The same build from crates.io (no date) and from the release (with
/// its date) has the same id.
#[test]
fn a_packaged_build_has_the_release_build_id() {
    let release =
        BuildInfo::from_parts("0.1.0", Some("abc123456"), Some(false), Some("2026-11-05"));
    let packaged = BuildInfo::from_parts("0.1.0", Some("abc123456"), Some(false), None);
    assert_eq!(build_id(&release.to_string()), packaged.to_string());
    let other = BuildInfo::from_parts("0.1.0", Some("def456789"), Some(false), None);
    assert_ne!(build_id(&release.to_string()), other.to_string());
}

/// The remote shell's sed gives the same text as `build_id`.
#[cfg(unix)]
#[test]
fn build_id_sed_matches_build_id() {
    use irsync_engine::build_info::BUILD_ID_SED;
    for text in [
        "irsync 0.1.0 (abc123456 2026-11-05)".to_string(),
        "irsync 0.1.0 (abc123456-dirty 2026-11-05) [netsim]".to_string(),
        "irsync 0.1.0 (abc123456)".to_string(),
        "irsync 0.1.0".to_string(),
        format!("irsync {}", *LONG_VERSION),
    ] {
        let o = Command::new("sh")
            .arg("-c")
            .arg(format!("printf '%s\\n' \"$1\" | sed \"{BUILD_ID_SED}\""))
            .arg("sh")
            .arg(&text)
            .output()
            .unwrap();
        assert!(o.status.success());
        assert_eq!(
            String::from_utf8(o.stdout).unwrap().trim_end(),
            build_id(&text),
            "{text}"
        );
    }
}
