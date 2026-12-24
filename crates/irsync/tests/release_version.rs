#[path = "common/repo.rs"]
mod repo;

#[test]
fn release_package_version_matches_the_workspace() {
    let Some(root) = repo::root() else { return };
    let dist: toml::Table = std::fs::read_to_string(root.join("packaging/dist/dist.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        dist["package"]["version"].as_str(),
        Some(env!("CARGO_PKG_VERSION")),
        "bump packaging/dist/dist.toml together with [workspace.package] version"
    );
}

/// The version main holds between releases (ADR-0047): `X.Y.Z-beta.N.dev`,
/// `X.Y.Z-alpha.N.dev` or `X.Y.Z-dev`. It is never released, so it has no
/// notes. `.github/scripts/releaselib.py` (`DEV_RE`) reads it the same way.
fn is_dev(version: &str) -> bool {
    let (core, pre) = version.split_once('-').unwrap_or((version, ""));
    let numbers = |s: &str, n: usize| {
        let parts: Vec<&str> = s.split('.').collect();
        parts.len() == n
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    numbers(core, 3)
        && (pre == "dev"
            || ["alpha.", "beta."].iter().any(|ch| {
                pre.strip_prefix(ch)
                    .and_then(|rest| rest.strip_suffix(".dev"))
                    .is_some_and(|n| numbers(n, 1))
            }))
}

#[test]
fn dev_versions_are_told_from_releases() {
    for v in [
        "0.1.0-beta.10.dev",
        "0.1.0-alpha.3.dev",
        "0.1.1-dev",
        "1.0.0-dev",
    ] {
        assert!(is_dev(v), "{v}");
    }
    for v in [
        "0.1.0-beta.10",
        "0.1.0",
        "0.1.0-rc.1.dev",
        "0.1.0.dev",
        "0.1.0-beta.dev",
        "0.1.0-dev.1",
    ] {
        assert!(!is_dev(v), "{v}");
    }
}

/// The release notes of this version are written: `CHANGELOG.md` has the
/// heading `## v<version>` once, with text under it. dist puts that section
/// at the top of the GitHub Release, and the release gate makes the same
/// check (`.github/scripts/changelog-section.sh`). Here it fails the pull
/// request that bumps the version without the notes.
#[test]
fn the_changelog_has_notes_for_this_version() {
    if is_dev(env!("CARGO_PKG_VERSION")) {
        return;
    }
    let Some(root) = repo::root() else { return };
    let text = std::fs::read_to_string(root.join("CHANGELOG.md"))
        .expect("CHANGELOG.md at the root of the repository");
    let heading = concat!("## v", env!("CARGO_PKG_VERSION"));
    let lines: Vec<&str> = text.lines().collect();
    let at: Vec<usize> = (0..lines.len()).filter(|&i| lines[i] == heading).collect();
    assert_eq!(
        at.len(),
        1,
        "CHANGELOG.md must have the heading '{heading}' exactly once"
    );
    let written = lines[at[0] + 1..]
        .iter()
        .take_while(|l| !l.starts_with("## "))
        .any(|l| !l.trim().is_empty());
    assert!(
        written,
        "nothing is written under '{heading}' in CHANGELOG.md"
    );
}
