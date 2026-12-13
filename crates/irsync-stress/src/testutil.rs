//! Helpers for the unit tests. Fake tools are scripts that print lines and
//! exit with a code, written as `#!/bin/sh` scripts on Unix and as batch
//! files on Windows, so one test runs on both. The other helpers give a
//! relative path to a temporary folder.

use std::path::{Path, PathBuf};

/// The workspace's binary `name` (`filegen`, `fileset`, ...), in a
/// folder above the test binary. `cargo test -p irsync-stress` alone does
/// not build it: run `cargo build --workspace` first.
pub fn workspace_bin(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .skip(1)
        .map(|d| d.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
        .unwrap_or_else(|| {
            panic!(
                "no {name} above {}: run `cargo build --workspace` first",
                exe.display()
            )
        })
}

/// A temporary folder that a path relative to the working folder can
/// reach. On Windows the system's temporary folder can be on another drive
/// than the working folder (CI checks out on D: and has its temp on C:),
/// and no relative path leads from one drive to another; the folder is
/// then made under the working folder instead.
pub fn tempdir_reachable_from_cwd() -> tempfile::TempDir {
    let cwd = std::env::current_dir().unwrap();
    let drive = |p: &Path| p.components().next().map(|c| c.as_os_str().to_owned());
    if drive(&cwd) == drive(&std::env::temp_dir()) {
        tempfile::tempdir().unwrap()
    } else {
        tempfile::tempdir_in(&cwd).unwrap()
    }
}

/// `abs` as a path relative to the working folder, which must be on the
/// same drive: `..` up to the root, then down to `abs`.
pub fn relative_to_cwd(abs: &Path) -> PathBuf {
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

/// One line a fake tool prints. `$NAME` in the text is the environment
/// variable `NAME`; the text holds no other `$`, no quotes, no backslash
/// and no `%`.
pub enum Line<'a> {
    Out(&'a str),
    Err(&'a str),
}

/// The text with each character the shell or `cmd` would read checked.
fn checked(text: &str) -> &str {
    assert!(
        !text.contains(['"', '\\', '`', '%', '\'']),
        "a fake tool's line holds only plain text and $NAME: {text}"
    );
    text
}

/// `$NAME` as `cmd` writes it, `%NAME%`, and `cmd`'s special characters
/// escaped with `^`.
#[cfg_attr(unix, allow(dead_code))]
fn for_cmd(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '$' => {
                out.push('%');
                while let Some(&n) = chars.peek() {
                    if !(n.is_ascii_alphanumeric() || n == '_') {
                        break;
                    }
                    out.push(n);
                    chars.next();
                }
                out.push('%');
            }
            '^' | '&' | '|' | '<' | '>' | '(' | ')' => {
                out.push('^');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// Writes the fake tool `name` into `dir` (`name.cmd` on Windows) and
/// returns its path: it prints `lines` in order, then exits with `exit`.
pub fn fake_tool(dir: &Path, name: &str, lines: &[Line], exit: i32) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut s = String::from("#!/bin/sh\n");
        for l in lines {
            match l {
                Line::Out(t) => s.push_str(&format!("echo \"{}\"\n", checked(t))),
                Line::Err(t) => s.push_str(&format!("echo \"{}\" >&2\n", checked(t))),
            }
        }
        s.push_str(&format!("exit {exit}\n"));
        let p = dir.join(name);
        std::fs::write(&p, s).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    #[cfg(windows)]
    {
        let mut s = String::from("@echo off\r\n");
        for l in lines {
            // The redirection first, so no space ends up after the text.
            match l {
                Line::Out(t) => s.push_str(&format!("echo {}\r\n", for_cmd(checked(t)))),
                Line::Err(t) => s.push_str(&format!(">&2 echo {}\r\n", for_cmd(checked(t)))),
            }
        }
        s.push_str(&format!("exit /b {exit}\r\n"));
        let p = dir.join(format!("{name}.cmd"));
        std::fs::write(&p, s).unwrap();
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_text_names_variables_and_escapes_specials() {
        assert_eq!(for_cmd("probe=$NETSIM_PROBE!"), "probe=%NETSIM_PROBE%!");
        assert_eq!(for_cmd("a > b & (c)"), "a ^> b ^& ^(c^)");
    }

    #[test]
    fn a_fake_prints_its_lines_and_exits_with_its_code() {
        let t = tempfile::tempdir().unwrap();
        let p = fake_tool(
            t.path(),
            "tool",
            &[
                Line::Out("tool 1.2.3"),
                Line::Err("probe=$FAKE_PROBE"),
                Line::Out("x: y"),
            ],
            3,
        );
        let out = crate::process::output(
            std::process::Command::new(p)
                .env("FAKE_PROBE", "seen")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped()),
        )
        .unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .collect::<Vec<_>>(),
            ["tool 1.2.3", "x: y"]
        );
        assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "probe=seen");
    }
}
