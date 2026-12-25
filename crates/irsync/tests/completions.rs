//! `irsync completions SHELL` (#367, ADR-0054): a tab completion script
//! for bash, zsh or fish, made from irsync's own command line.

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
    assert!(s.contains("complete -F _irsync"), "{s}");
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
fn powershell_script_completes_irsync() {
    let s = script("powershell");
    assert!(
        s.contains("Register-ArgumentCompleter -Native -CommandName 'irsync'"),
        "{s}"
    );
    // In PowerShell, when it is installed here: load the script and ask
    // what Tab offers after `irsync pa`.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("irsync.ps1");
    std::fs::write(&path, &s).unwrap();
    let ask = format!(
        ". '{}'; (TabExpansion2 'irsync pa' 9).CompletionMatches.CompletionText",
        path.display()
    );
    match Command::new("pwsh")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ask])
        .output()
    {
        Ok(out) => {
            assert!(
                out.status.success(),
                "pwsh: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let offered = String::from_utf8_lossy(&out.stdout);
            assert_eq!(offered.trim(), "pair", "{offered}");
        }
        Err(e) => eprintln!("skipping: pwsh: {e}"),
    }
}

#[test]
fn offers_the_commands_and_their_flags() {
    for shell in ["bash", "zsh", "fish"] {
        let s = script(shell);
        // fish names a long flag without its dashes: `-l dry-run`.
        let flag = |f: &str| match shell {
            "fish" => format!("-l {f}"),
            _ => format!("--{f}"),
        };
        for word in [
            "pair".into(),
            "setup".into(),
            "update".into(),
            "completions".into(),
            flag("dry-run"),
            flag("modify-window"),
        ] {
            assert!(s.contains(&word), "{shell}: {word} is missing");
        }
    }
}

#[test]
fn hides_the_hidden_commands() {
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let s = script(shell);
        // `id generate` is the older form of `id add`; `show --debug` is
        // for bug reports.
        for word in [
            "ssh-setup",
            "ssh-info",
            "verify-signature",
            "generate",
            "--debug=",
        ] {
            assert!(!s.contains(word), "{shell} offers {word}");
        }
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
