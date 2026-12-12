//! What this binary was built from: the package version, the git commit,
//! whether the tree had uncommitted changes, and the commit date. They
//! come from esh-version, which asks git at compile time (ADR-0040).

use std::fmt;
use std::sync::LazyLock;

use irsync_proto::v1;

esh_version::git_info!(
    /// This crate's build, from esh-version: `VERSION`, `LONG_VERSION`,
    /// `COMMIT_ID`, `SHORT_COMMIT_ID`, `DIRTY` and `COMMIT_DATE`.
    pub mod build
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    /// Package version, or "unknown" for a peer that sent none.
    pub version: String,
    /// Short commit hash, or "unknown" when not built from a checkout.
    pub commit: String,
    /// Uncommitted changes at build time; `None` when unknown.
    pub dirty: Option<bool>,
    /// Commit date, `YYYY-MM-DD`; `None` when unknown.
    pub date: Option<String>,
}

impl BuildInfo {
    /// The info compiled into this binary.
    pub fn current() -> Self {
        Self::from_parts(
            build::VERSION,
            build::SHORT_COMMIT_ID,
            build::DIRTY,
            build::COMMIT_DATE,
        )
    }

    /// From its parts; a missing commit is "unknown".
    pub fn from_parts(
        version: &str,
        commit: Option<&str>,
        dirty: Option<bool>,
        date: Option<&str>,
    ) -> Self {
        BuildInfo {
            version: version.to_string(),
            commit: commit.unwrap_or("unknown").to_string(),
            dirty,
            date: date.map(str::to_string),
        }
    }

    /// As sent in `Hello` and `HelloAck`.
    pub fn to_wire(&self) -> v1::BuildInfo {
        v1::BuildInfo {
            version: self.version.clone(),
            commit: self.commit.clone(),
            dirty: self.dirty,
            commit_date: self.date.clone().unwrap_or_default(),
        }
    }

    /// From a peer's `Hello` or `HelloAck`; "unknown" for one that sends none.
    pub fn from_wire(wire: Option<&v1::BuildInfo>) -> Self {
        let Some(w) = wire else {
            return BuildInfo::from_parts("unknown", None, None, None);
        };
        let or_unknown = |s: &str| if s.is_empty() { "unknown" } else { s }.to_string();
        BuildInfo {
            version: or_unknown(&w.version),
            commit: or_unknown(&w.commit),
            dirty: w.dirty,
            date: (!w.commit_date.is_empty()).then(|| w.commit_date.clone()),
        }
    }
}

impl BuildInfo {
    /// The dirty flag as a word: "true", "false" or "unknown".
    pub fn dirty_label(&self) -> &'static str {
        match self.dirty {
            Some(true) => "true",
            Some(false) => "false",
            None => "unknown",
        }
    }

    /// The commit date, or "unknown".
    pub fn date_label(&self) -> &str {
        self.date.as_deref().unwrap_or("unknown")
    }

    /// Announces this build at info; called once logging is up.
    pub fn log_startup(&self) {
        tracing::info!(
            version = %self.version,
            commit = %self.commit,
            dirty = %self.dirty_label(),
            date = %self.date_label(),
            "starting irsync"
        );
    }
}

/// The same text as esh-version's `LONG_VERSION`: `version (commit[-dirty][ date])`,
/// or the version alone when the commit is unknown.
impl fmt::Display for BuildInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.version)?;
        if self.commit == "unknown" {
            return Ok(());
        }
        write!(f, " ({}", self.commit)?;
        if self.dirty == Some(true) {
            f.write_str("-dirty")?;
        }
        if let Some(date) = &self.date {
            write!(f, " {date}")?;
        }
        f.write_str(")")
    }
}

/// The long version, for clap's `--version` and help.
pub static LONG_VERSION: LazyLock<String> = LazyLock::new(|| {
    let version = build::LONG_VERSION.to_string();
    // A fault build says so in `--version`.
    #[cfg(feature = "netsim")]
    let version = version + " [netsim]";
    version
});
