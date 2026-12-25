//! What `irsync update` installs: versions, channels, the newest release, and
//! whether a machine needs it (ADR-0046 decision 5). Runs nothing itself.

use std::cmp::Ordering;
use std::fmt;

/// A version as irsync's releases and development builds spell it:
/// `X.Y.Z`, or with a pre-release part, `X.Y.Z-beta.N`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Part>,
}

/// One dotted part of a pre-release. Numbers sort before words, as in
/// Semantic Versioning.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Word(String),
}

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let (core, pre) = match s.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (s, None),
        };
        let number = |t: &str| {
            t.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| t.parse::<u64>().ok())
                .flatten()
        };
        let core: Vec<u64> = core.split('.').map(number).collect::<Option<_>>()?;
        let part = |t: &str| match number(t) {
            Some(n) => Some(Part::Number(n)),
            None if !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                Some(Part::Word(t.to_owned()))
            }
            None => None,
        };
        let pre = match pre {
            Some(pre) => pre.split('.').map(part).collect::<Option<_>>()?,
            None => Vec::new(),
        };
        Some(Version {
            core: core.try_into().ok()?,
            pre,
        })
    }

    /// The version in a `--version` line: `irsync 0.1.0 (abc 2026-11-05)`.
    pub fn of_program(line: &str) -> Option<Version> {
        Version::parse(line.strip_prefix("irsync ")?.split_whitespace().next()?)
    }

    /// Spelled as a release: `X.Y.Z`, `X.Y.Z-beta.N` or `X.Y.Z-alpha.N`.
    fn is_release(&self) -> bool {
        match self.pre.as_slice() {
            [] => true,
            [Part::Word(w), Part::Number(_)] => w == "beta" || w == "alpha",
            _ => false,
        }
    }

    /// A build between releases, of which there may be many with one version.
    pub fn is_dev(&self) -> bool {
        self.pre.contains(&Part::Word("dev".into()))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        // Without a pre-release part is the newer: 0.1.0 after 0.1.0-beta.1.
        (self.core, self.pre.is_empty(), &self.pre).cmp(&(
            other.core,
            other.pre.is_empty(),
            &other.pre,
        ))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [x, y, z] = self.core;
        write!(f, "{x}.{y}.{z}")?;
        for (i, p) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match p {
                Part::Number(n) => write!(f, "{n}")?,
                Part::Word(w) => f.write_str(w)?,
            }
        }
        Ok(())
    }
}

/// Which releases `update` looks at, as the install script's flags do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Channel {
    /// Stable releases.
    Stable,
    /// Betas and stable releases.
    Beta,
    /// All releases.
    Alpha,
}

impl Channel {
    /// The channel `version` came from. A development build counts as the
    /// release before it: `0.1.0-beta.11.dev` is a beta, `0.1.1-dev` stable.
    pub fn of(version: &Version) -> Channel {
        match version.pre.first() {
            Some(Part::Word(w)) if w == "alpha" => Channel::Alpha,
            Some(Part::Word(w)) if w == "beta" => Channel::Beta,
            _ => Channel::Stable,
        }
    }

    /// The releases it holds, for a message: "no beta or stable release".
    pub fn releases(self) -> &'static str {
        match self {
            Channel::Stable => "stable release",
            Channel::Beta => "beta or stable release",
            Channel::Alpha => "release",
        }
    }
}

/// The newest release on `channel` in GitHub's list of releases (JSON),
/// `None` when it has none; an error when the text is no such list.
pub fn newest(list: &str, channel: Channel) -> Result<Option<Version>, String> {
    let list: Vec<serde_json::Value> = serde_json::from_str(list).map_err(|e| e.to_string())?;
    Ok(list
        .iter()
        .filter_map(|r| Version::parse(r.get("tag_name")?.as_str()?.strip_prefix('v')?))
        .filter(|v| v.is_release() && Channel::of(v) <= channel)
        .max())
}

/// What to install: the `newest` release, unless the irsync that runs the
/// command (`mine`) is newer; then that version.
pub fn pick(mine: &Version, newest: Option<Version>) -> Version {
    newest.filter(|n| n >= mine).unwrap_or_else(|| mine.clone())
}

/// Whether to install `target` over what is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Install,
    UpToDate,
    /// A newer version is there: only `--force` replaces it.
    Newer,
}

/// `there`: the version installed, `None` when it cannot be read (it counts
/// as older). `same_build`: it is the very build that runs this command.
pub fn judge(there: Option<&Version>, target: &Version, same_build: bool, force: bool) -> Verdict {
    match there.map(|t| t.cmp(target)) {
        _ if force => Verdict::Install,
        Some(Ordering::Greater) => Verdict::Newer,
        Some(Ordering::Equal) if same_build || !target.is_dev() => Verdict::UpToDate,
        _ => Verdict::Install,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("{s} is a version"))
    }

    #[test]
    fn versions_sort_as_released() {
        let order = [
            "0.1.0-alpha.2",
            "0.1.0-beta.2",
            "0.1.0-beta.11",
            "0.1.0-beta.11.dev",
            "0.1.0-beta.12",
            "0.1.0",
            "0.1.1-dev",
            "0.1.1",
            "0.10.0",
            "1.0.0",
        ];
        for (i, a) in order.iter().enumerate() {
            for (j, b) in order.iter().enumerate() {
                assert_eq!(v(a).cmp(&v(b)), i.cmp(&j), "{a} {b}");
            }
            assert_eq!(v(a).to_string(), *a);
            assert_eq!(v(a).is_dev(), a.contains("dev"), "{a}");
        }
    }

    #[test]
    fn other_text_is_no_version() {
        for s in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.x",
            "1.2.3-",
            "1.2.3-a..b",
            "1.2.3-$(x)",
            "+1.2.3",
        ] {
            assert_eq!(Version::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn a_version_line_gives_its_version() {
        for s in ["irsync 0.1.0", "irsync 0.1.0 (abc123456 2026-11-05)"] {
            assert_eq!(Version::of_program(s), Some(v("0.1.0")), "{s}");
        }
        assert_eq!(Version::of_program("irsync"), None);
        assert_eq!(Version::of_program("sh: not found"), None);
    }

    #[test]
    fn a_version_names_its_channel() {
        for (version, channel) in [
            ("0.1.0", Channel::Stable),
            ("0.1.1-dev", Channel::Stable),
            ("0.1.0-beta.11", Channel::Beta),
            ("0.1.0-beta.11.dev", Channel::Beta),
            ("0.2.0-alpha.1", Channel::Alpha),
            ("0.2.0-alpha.1.dev", Channel::Alpha),
        ] {
            assert_eq!(Channel::of(&v(version)), channel, "{version}");
        }
    }

    #[test]
    fn the_newest_release_of_a_channel_is_found_in_any_order() {
        let list = r#"[{"tag_name":"v0.9.0"},{"tag_name":"v0.10.0"},{"tag_name":"v0.11.0-beta.2"},
            {"tag_name":"v0.11.0-beta.10"},{"tag_name":"v0.12.0-alpha.1"},{"tag_name":"nightly"},
            {"tag_name":"v1.0.0-rc.1"},{"tag_name":"v1.0.0-dev"},{"tag_name":"v1.0.0-beta.1.dev"},
            {"name":"no tag"},{"tag_name":"v0.2.0"}]"#;
        for (channel, want) in [
            (Channel::Stable, "0.10.0"),
            (Channel::Beta, "0.11.0-beta.10"),
            (Channel::Alpha, "0.12.0-alpha.1"),
        ] {
            assert_eq!(newest(list, channel), Ok(Some(v(want))));
            assert_eq!(newest("[]", channel), Ok(None));
            assert!(newest(r#"{"message":"rate limit"}"#, channel).is_err());
            assert!(newest("<html>", channel).is_err());
        }
        let beta = r#"[{"tag_name":"v0.1.0-beta.1"}]"#;
        assert_eq!(newest(beta, Channel::Stable), Ok(None));
        // A stable release ends its betas on every channel.
        let done = r#"[{"tag_name":"v0.1.0-beta.1"},{"tag_name":"v0.1.0"}]"#;
        assert_eq!(newest(done, Channel::Alpha), Ok(Some(v("0.1.0"))));
    }

    #[test]
    fn a_newer_irsync_is_never_taken_back() {
        assert_eq!(pick(&v("0.1.0"), Some(v("0.2.0"))), v("0.2.0"));
        assert_eq!(
            pick(&v("0.3.0-beta.1"), Some(v("0.2.0"))),
            v("0.3.0-beta.1")
        );
        assert_eq!(pick(&v("0.2.0-beta.1"), Some(v("0.2.0"))), v("0.2.0"));
        assert_eq!(pick(&v("0.1.0-beta.1"), None), v("0.1.0-beta.1"));
    }

    #[test]
    fn only_an_older_version_is_replaced_without_force() {
        let t = v("0.2.0");
        for (there, want) in [
            (Some("0.1.0"), Verdict::Install),
            (Some("0.2.0"), Verdict::UpToDate),
            (Some("0.3.0"), Verdict::Newer),
            (None, Verdict::Install),
        ] {
            let there = there.map(v);
            assert_eq!(judge(there.as_ref(), &t, false, false), want, "{there:?}");
            assert_eq!(judge(there.as_ref(), &t, false, true), Verdict::Install);
        }
    }

    /// Development builds share a version: another one is not up to date.
    #[test]
    fn another_development_build_is_replaced() {
        let t = v("0.1.0-beta.11.dev");
        assert_eq!(judge(Some(&t), &t, false, false), Verdict::Install);
        assert_eq!(judge(Some(&t), &t, true, false), Verdict::UpToDate);
    }
}
