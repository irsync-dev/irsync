//! `irsync completions SHELL` (#367, ADR-0054): a tab completion script
//! for bash, zsh, fish or PowerShell. What they do in their shells is in
//! press_tab.rs, and what irsync answers them in tab_complete.rs.

mod common;

use std::process::Command;

/// What `irsync completions SHELL` prints, after checking that it succeeded.
fn script(shell: &str) -> String {
    let home = tempfile::tempdir().unwrap();
    let out = common::irsync_command(home.path())
        .args(["completions", shell])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "irsync completions {shell}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// Has the shell itself read the script without running it (`-n`), when
/// that shell is installed here. Not on Windows: these shells are for Unix,
/// and a `bash` found there is WSL's or Git Bash, which fail on their own.
fn parses_in(shell: &str, script: &str) {
    if cfg!(windows) {
        eprintln!("skipping: {shell} -n on Windows");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("script");
    std::fs::write(&path, script).unwrap();
    match Command::new(shell).arg("-n").arg(&path).output() {
        Ok(out) => assert!(
            out.status.success(),
            "{shell} -n: {}",
            String::from_utf8_lossy(&out.stderr)
        ),
        Err(e) => eprintln!("skipping: {shell} -n: {e}"),
    }
}

#[test]
fn bash_script_registers_irsync() {
    let s = script("bash");
    assert!(s.contains("-F _irsync irsync"), "{s}");
    parses_in("bash", &s);
}

#[test]
fn zsh_script_is_a_completion_function() {
    let s = script("zsh");
    assert!(s.starts_with("#compdef irsync"), "{s}");
    parses_in("zsh", &s);
}

#[test]
fn fish_script_completes_irsync() {
    let s = script("fish");
    assert!(s.contains("complete -c irsync"), "{s}");
    parses_in("fish", &s);
}

#[test]
fn powershell_script_registers_irsync() {
    let s = script("powershell");
    assert!(
        s.contains("Register-ArgumentCompleter -Native -CommandName 'irsync'"),
        "{s}"
    );
}

/// A flag first: an older irsync refuses it, where it would take any other
/// word for a path and could start a sync (ADR-0070).
#[test]
fn every_script_asks_with_the_flag_first() {
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let s = script(shell);
        let calls: Vec<&str> = s
            .lines()
            .filter(|l| !l.starts_with('#') && l.contains("--tab-complete"))
            .collect();
        assert_eq!(calls.len(), 1, "{shell}: {calls:?}");
        assert!(calls[0].contains("irsync --tab-complete "), "{}", calls[0]);
    }
}

#[test]
fn refuses_another_shell() {
    let home = tempfile::tempdir().unwrap();
    let out = common::irsync_command(home.path())
        .args(["completions", "tcsh"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("possible values: bash, zsh, fish, powershell"),
        "{err}"
    );
}
