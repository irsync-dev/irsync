//! `web-admin.setup` in the state directory: the lines the web admin
//! printed for the first visit (the page's address, the one-time code and
//! the certificate's fingerprint), so `irsync setup` can print them too.
//! Readable only by the account; gone once a password is set, or the web
//! admin stops.

use std::path::{Path, PathBuf};

/// What the first visit needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupLines {
    pub url: String,
    pub code: String,
    /// The certificate's SHA-256 fingerprint; none over plain HTTP.
    pub fingerprint: Option<String>,
}

impl SetupLines {
    /// The lines as printed.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![
            format!("Finish setup at {}", self.url),
            format!("  one-time code: {}", self.code),
        ];
        if let Some(fp) = &self.fingerprint {
            out.push(format!("  certificate:   SHA-256 {fp}"));
        }
        out
    }

    fn to_text(&self) -> String {
        let mut out = format!("url={}\ncode={}\n", self.url, self.code);
        if let Some(fp) = &self.fingerprint {
            out.push_str(&format!("fingerprint={fp}\n"));
        }
        out
    }

    fn parse(text: &str) -> Option<SetupLines> {
        let get = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
                .map(|v| v.trim().to_string())
        };
        Some(SetupLines {
            url: get("url")?,
            code: get("code")?,
            fingerprint: get("fingerprint"),
        })
    }
}

pub fn path(state: &Path) -> PathBuf {
    state.join("web-admin.setup")
}

pub(crate) fn write(state: &Path, lines: &SetupLines) -> std::io::Result<()> {
    irsync_engine::fs::private::create_dir_all(state)?;
    irsync_engine::fs::private::write(path(state), lines.to_text())
}

pub(crate) fn remove(state: &Path) {
    let _ = std::fs::remove_file(path(state));
}

/// The lines of the web admin running with state directory `state`,
/// while it waits for its first visit.
pub fn read(state: &Path) -> Option<SetupLines> {
    std::fs::read_to_string(path(state))
        .ok()
        .and_then(|t| SetupLines::parse(&t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_go_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let l = SetupLines {
            url: "https://nas.local:8443/".into(),
            code: "4F7K-92QD".into(),
            fingerprint: Some("3A:9C".into()),
        };
        write(dir.path(), &l).unwrap();
        assert_eq!(read(dir.path()), Some(l.clone()));
        assert_eq!(
            l.lines(),
            [
                "Finish setup at https://nas.local:8443/",
                "  one-time code: 4F7K-92QD",
                "  certificate:   SHA-256 3A:9C",
            ]
        );
        remove(dir.path());
        assert_eq!(read(dir.path()), None);
    }
}
