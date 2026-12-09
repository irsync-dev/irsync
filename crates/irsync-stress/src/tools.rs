//! Locating the `irsync`, `filegen` and `fileset` binaries and recording
//! their versions.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};

use crate::process;

use crate::run_file::{ToolInfo, ToolVersions};

/// A located tool and the first line of its `--version` output.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub path: PathBuf,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tools {
    pub irsync: Tool,
    pub filegen: Tool,
    pub fileset: Tool,
}

fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p)
        .map(|m| crate::sys::is_executable(&m))
        .unwrap_or(false)
}

/// The search without `--version`: an override wins, else the executable's
/// own directory, else the first `PATH` directory holding an executable file.
/// `name` is the tool's bare name; the search adds this system's suffix for
/// programs (`.exe` on Windows).
pub fn find(
    name: &str,
    override_: Option<&Path>,
    exe_dir: &Path,
    path_env: &OsStr,
) -> Option<PathBuf> {
    if let Some(p) = override_ {
        return Some(p.to_path_buf());
    }
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let beside = exe_dir.join(&file);
    if is_executable(&beside) {
        return Some(beside);
    }
    std::env::split_paths(path_env)
        .map(|d| d.join(&file))
        .find(|c| is_executable(c))
}

fn version_of(name: &str, path: &Path) -> Result<String> {
    let out = process::output(
        Command::new(path)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .with_context(|| format!("{name}: cannot run {} --version", path.display()))?;
    if !out.status.success() {
        bail!(
            "{name}: {} --version exited with {}",
            path.display(),
            out.status
        );
    }
    let text = String::from_utf8_lossy(&out.stdout);
    match text.lines().next().map(str::trim) {
        Some(l) if !l.is_empty() => Ok(l.to_string()),
        _ => bail!("{name}: {} --version printed nothing", path.display()),
    }
}

fn locate_one(
    name: &str,
    override_: Option<&Path>,
    exe_dir: &Path,
    path_env: &OsStr,
) -> Result<Tool> {
    let path = find(name, override_, exe_dir, path_env).ok_or_else(|| {
        anyhow!(
            "{name}: not found (searched {} and PATH)",
            exe_dir.display()
        )
    })?;
    let path = absolute(&path);
    let version = version_of(name, &path)?;
    Ok(Tool { path, version })
}

/// `path` canonicalised, or joined to the current directory if that fails
/// (or left as is if even that fails), so `run.toml` and children always
/// see an absolute path.
fn absolute(path: &Path) -> PathBuf {
    crate::sys::canonical(path).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|d| d.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    })
}

impl Tools {
    /// Each override wins; else beside the current executable; else `PATH`.
    /// Every returned path is absolute.
    pub fn locate(
        irsync: Option<&Path>,
        filegen: Option<&Path>,
        fileset: Option<&Path>,
    ) -> Result<Tools> {
        let exe = std::env::current_exe().context("cannot find the current executable")?;
        let exe_dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
        let path_env = std::env::var_os("PATH").unwrap_or_default();
        Ok(Tools {
            irsync: locate_one("irsync", irsync, &exe_dir, &path_env)?,
            filegen: locate_one("filegen", filegen, &exe_dir, &path_env)?,
            fileset: locate_one("fileset", fileset, &exe_dir, &path_env)?,
        })
    }

    pub fn versions(&self) -> ToolVersions {
        let info = |t: &Tool| ToolInfo {
            path: t.path.display().to_string(),
            version: t.version.clone(),
        };
        ToolVersions {
            irsync: info(&self.irsync),
            filegen: info(&self.filegen),
            fileset: info(&self.fileset),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fake_tool, Line};

    /// An empty program file named `name` as `find` looks for it (with
    /// `.exe` on Windows), executable on Unix.
    fn program(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&p, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    }

    #[test]
    fn override_wins_then_exe_dir_then_path() {
        let t = tempfile::tempdir().unwrap();
        let (exe_dir, path_dir) = (t.path().join("exe"), t.path().join("path"));
        for d in [&exe_dir, &path_dir] {
            std::fs::create_dir(d).unwrap();
        }
        let in_path = program(&path_dir, "filegen");
        assert_eq!(
            find("filegen", None, &exe_dir, path_dir.as_os_str()),
            Some(in_path)
        );
        let beside = program(&exe_dir, "filegen");
        assert_eq!(
            find("filegen", None, &exe_dir, path_dir.as_os_str()),
            Some(beside)
        );
        assert_eq!(
            find(
                "filegen",
                Some(Path::new("/o/filegen")),
                &exe_dir,
                path_dir.as_os_str()
            ),
            Some(PathBuf::from("/o/filegen"))
        );
        assert_eq!(find("nothing", None, &exe_dir, path_dir.as_os_str()), None);
    }

    #[test]
    #[cfg(unix)] // Windows has no execute bit: a program is known by its name
    fn non_executable_files_are_skipped() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("filegen"), b"").unwrap();
        assert_eq!(find("filegen", None, t.path(), t.path().as_os_str()), None);
    }

    /// One `..` per directory of `current_dir()`, then `abs` below its
    /// root. Both must be on the same drive on Windows.
    fn relative_to_cwd(abs: &Path) -> PathBuf {
        use std::path::Component;
        let below_root = |p: &Path| -> PathBuf {
            p.components()
                .filter(|c| matches!(c, Component::Normal(_)))
                .collect()
        };
        let cwd = std::env::current_dir().unwrap();
        let mut rel = PathBuf::new();
        for _ in below_root(&cwd).components() {
            rel.push("..");
        }
        rel.join(below_root(abs))
    }

    #[test]
    fn a_relative_override_becomes_absolute() {
        let t = tempfile::tempdir().unwrap();
        let tool = fake_tool(t.path(), "filegen", &[Line::Out("filegen 9")], 0);
        let rel = relative_to_cwd(&tool);
        assert!(rel.is_relative());
        let found = locate_one("filegen", Some(&rel), t.path(), t.path().as_os_str()).unwrap();
        assert!(found.path.is_absolute(), "{}", found.path.display());
        assert_eq!(found.path, absolute(&tool));
        assert_eq!(found.version, "filegen 9");
    }

    #[test]
    fn missing_tool_names_itself() {
        let err = Tools::locate(Some(Path::new("/nonexistent/irsync")), None, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("irsync"), "{err}");
    }

    #[test]
    fn version_is_first_line_and_failures_name_the_tool() {
        let t = tempfile::tempdir().unwrap();
        let ok = fake_tool(
            t.path(),
            "ok",
            &[Line::Out("tool 1.2.3"), Line::Out("second")],
            0,
        );
        assert_eq!(version_of("ok", &ok).unwrap(), "tool 1.2.3");
        let bad = fake_tool(t.path(), "bad", &[], 3);
        assert!(version_of("bad", &bad)
            .unwrap_err()
            .to_string()
            .contains("bad"));
        let empty = fake_tool(t.path(), "empty", &[], 0);
        assert!(version_of("empty", &empty)
            .unwrap_err()
            .to_string()
            .contains("empty"));
    }
}
