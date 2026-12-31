//! The scripts of `irsync completions` in their shells (#967, ADR-0070): a real
//! bash, zsh, fish and PowerShell, with Tab pressed, on Unix through a
//! terminal (tests/fixtures/press_tab.py). Each case types a line, presses
//! Tab, types an X and Enter, and looks at the arguments irsync would get:
//! the X is on its own only where Tab added a space.
//!
//! A shell that is not installed is skipped, or fails the test when `CI` is
//! set.

mod common;

use std::path::Path;
use std::process::Command;

const ID: &str = "37777ebe8edf9ca964925ce9b6467ab0f93fa231090bca6beffd4cc57562079d";

/// A name that would run a program if a shell read it bare.
const NASTY: &str = "$(touch pwned)";

/// A home with a config, some files and the script for `shell`.
fn home(shell: &str) -> (tempfile::TempDir, String) {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let file = common::bin::locations(dir).config.unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    irsync_engine::fs::private::write(
        file,
        format!(
            "config_version = 2\n\
             [servers.\"büro\"]\nendpoint_id = \"{ID}\"\n\
             [servers.myserver]\nendpoint_id = \"{ID}\"\n\
             [servers.nas]\nendpoint_id = \"{ID}\"\n\
             [clients.\"{NASTY}\"]\nclient_id = \"{ID}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("readme.txt"), "").unwrap();
    std::fs::create_dir(dir.join("space dir")).unwrap();
    let out = common::irsync_command(dir)
        .args(["completions", shell])
        .output()
        .unwrap();
    assert!(out.status.success());
    (home, String::from_utf8(out.stdout).unwrap())
}

/// Whether `shell` runs here; without it the caller returns, unless `CI`.
fn installed(shell: &str) -> bool {
    let probe = match shell {
        "powershell" | "pwsh" => ["-NoProfile", "-Command", "exit 0"].as_slice(),
        _ => &["-c", "exit 0"],
    };
    let found = Command::new(shell).args(probe).output().is_ok();
    assert!(
        found || std::env::var_os("CI").is_none(),
        "CI is set, but {shell} is not installed"
    );
    if !found {
        eprintln!("skipping: {shell} is not installed");
    }
    found
}

#[cfg(unix)]
mod unix {
    use super::*;

    /// The arguments irsync gets when `typed` and Enter are typed into the
    /// shell `argv`, which reads its startup file from `home`.
    fn arguments(home: &Path, argv: &[&str], typed: &str) -> Vec<String> {
        let real = common::irsync_command(home);
        // In front of the real irsync on PATH: answers a Tab with it, and
        // writes down the arguments of anything else.
        let bin = home.join("bin");
        let out = home.join("arguments");
        let _ = std::fs::remove_file(&out);
        std::fs::create_dir_all(&bin).unwrap();
        let stand_in = bin.join("irsync");
        std::fs::write(
            &stand_in,
            format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = --tab-complete ]; then exec '{}' \"$@\"; fi\n\
                 printf '%s\\n' \"$@\" >\"$OUT.new\" && mv \"$OUT.new\" \"$OUT\"\n",
                real.get_program().to_str().unwrap()
            ),
        )
        .unwrap();
        common::set_mode_where_modes_exist(&stand_in, 0o755).unwrap();
        let path = std::env::var("PATH").unwrap();
        let mut cmd = Command::new("python3");
        cmd.arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("press_tab.py"),
        )
        .arg(&out)
        .arg(typed)
        .args(argv)
        .envs(real.get_envs().filter_map(|(k, v)| Some((k, v?))))
        .env("PATH", format!("{}:{path}", bin.display()))
        .env("OUT", &out)
        .env("ZDOTDIR", home)
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("TERM", "xterm")
        .env_remove("INPUTRC")
        .current_dir(home);
        let run = cmd.output().unwrap();
        assert!(
            run.status.success(),
            "{typed:?}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let text = std::fs::read_to_string(&out).unwrap();
        text.lines().map(String::from).collect()
    }

    /// Every case, in the shell `argv`. `clean`: not bash 3.2, which cannot
    /// offer nothing at all, and adds no space after a file in quotes.
    fn cases(home: &Path, argv: &[&str], clean: bool) {
        let in_home = format!("{}/readme.txt", home.display());
        let mut cases: Vec<(&str, Vec<&str>)> = vec![
            // A server, with no space after the colon; a second Tab there
            // changes nothing.
            ("mys\tX", vec!["myserver:X"]),
            (
                "-av readme.txt mys\tX",
                vec!["-av", "readme.txt", "myserver:X"],
            ),
            ("mys\t\tX", vec!["myserver:X"]),
            ("myserver:\tX", vec!["myserver:X"]),
            // Never a local file after the colon.
            ("myserver:zz\tX", vec!["myserver:zzX"]),
            ("server remove na\tX", vec!["server", "remove", "nas", "X"]),
            ("server remove b\tX", vec!["server", "remove", "büro", "X"]),
            ("server remove zz\tX", vec!["server", "remove", "zzX"]),
            (
                "config set daemon.li\tX",
                vec!["config", "set", "daemon.listen", "X"],
            ),
            // A name is never run.
            ("client remove \tX", vec!["client", "remove", NASTY, "X"]),
            ("--modi\tX", vec!["--modify-window", "X"]),
            // Files, by the shell itself.
            ("rea\tX", vec!["readme.txt", "X"]),
            ("spa\tX", vec!["space dir/X"]),
            ("./spa\tX", vec!["./space dir/X"]),
            ("~/rea\tX", vec![&in_home, "X"]),
            ("--config rea\tX", vec!["--config", "readme.txt", "X"]),
            ("--config=rea\tX", vec!["--config=readme.txt", "X"]),
        ];
        if clean {
            cases.push(("\"rea\tX", vec!["readme.txt", "X"]));
            cases.push(("myserver:rea\tX", vec!["myserver:reaX"]));
            cases.push(("server remove rea\tX", vec!["server", "remove", "reaX"]));
        }
        let mut wrong = Vec::new();
        for (typed, want) in cases {
            let got = arguments(home, argv, &format!("irsync {typed}"));
            if got != want {
                wrong.push(format!("{typed:?}: got {got:?}, want {want:?}"));
            }
        }
        assert!(wrong.is_empty(), "{argv:?}:\n{}", wrong.join("\n"));
        assert!(!home.join("pwned").exists(), "Tab ran a name");
    }

    fn bash(program: &str) {
        let (home, script) = home("bash");
        let rc = home.path().join("bashrc");
        std::fs::write(&rc, format!("{script}\nPS1='READY>'\n")).unwrap();
        // bash 3.2 cannot turn its files off for one Tab.
        let version = Command::new(program)
            .args(["-c", "echo ${BASH_VERSINFO[0]}"])
            .output()
            .unwrap();
        let version = String::from_utf8(version.stdout).unwrap();
        let clean = version.trim().parse::<u32>().unwrap() >= 4;
        let argv = [program, "--rcfile", rc.to_str().unwrap(), "-i"];
        cases(home.path(), &argv, clean);
    }

    #[test]
    fn in_bash() {
        if installed("bash") {
            bash("bash");
        }
    }

    /// macOS has bash 3.2, whatever a newer one on PATH is.
    #[cfg(target_os = "macos")]
    #[test]
    fn in_the_bash_of_macos() {
        bash("/bin/bash");
    }

    /// Loaded as the installer and the packages do: a file on fpath.
    #[test]
    fn in_zsh() {
        if !installed("zsh") {
            return;
        }
        let (home, script) = home("zsh");
        let functions = home.path().join("functions");
        std::fs::create_dir(&functions).unwrap();
        std::fs::write(functions.join("_irsync"), script).unwrap();
        std::fs::write(
            home.path().join(".zshrc"),
            "fpath=(~/functions $fpath)\nautoload -Uz compinit\ncompinit -u -D\nPS1='READY>'\n",
        )
        .unwrap();
        cases(home.path(), &["zsh", "-d", "-i"], true);
    }

    #[test]
    fn in_fish() {
        if !installed("fish") {
            return;
        }
        let (home, script) = home("fish");
        let fish = home.path().join(".config").join("fish");
        std::fs::create_dir_all(fish.join("completions")).unwrap();
        std::fs::write(fish.join("completions").join("irsync.fish"), script).unwrap();
        std::fs::write(
            fish.join("config.fish"),
            "set -g fish_greeting\nfunction fish_prompt; echo -n 'READY>'; end\n",
        )
        .unwrap();
        // A first fish in a new home starts a program that writes completions
        // from the man pages into its cache, and does not wait for it: it
        // would still write while the home is removed (#1380). fish leaves
        // that out when the folder is there.
        let cache = home.path().join(".cache").join("fish");
        std::fs::create_dir_all(cache.join("generated_completions")).unwrap();
        cases(home.path(), &["fish", "-i"], true);
        let left = std::fs::read_dir(cache.join("generated_completions")).unwrap();
        assert_eq!(left.count(), 0, "fish wrote completions of its own");
    }
}

/// What PowerShell offers, asked without a terminal: it has a command for
/// that.
fn powershell(program: &str) {
    let (home, script) = home("powershell");
    let home = home.path();
    // Windows PowerShell reads a script as UTF-8 only with this mark, as
    // the installer writes it.
    std::fs::write(home.join("irsync.ps1"), format!("\u{feff}{script}")).unwrap();
    let real = common::irsync_command(home);
    let bin = Path::new(real.get_program()).parent().unwrap();
    let mut path = vec![bin.to_path_buf()];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let path = std::env::join_paths(path).unwrap();
    // Where nothing fits the word stays as it is, and no file is offered.
    // Percent-encoded, so that only ASCII comes back through the console.
    let cases = [
        ("mys", "myserver%3A"),
        ("server remove b", "b%C3%BCro"),
        ("myserver:", "myserver%3A"),
        ("myserver:rea", "myserver%3Area"),
        ("server remove ", "b%C3%BCro%7Cmyserver%7Cnas"),
        ("server remove na", "nas"),
        ("server remove rea", "rea"),
        ("config set daemon.li", "daemon.listen"),
        ("client remove ", "%27%24%28touch%20pwned%29%27"),
        ("--modi", "--modify-window"),
        ("pai", "pair"),
    ];
    // One PowerShell for all of them: in a new home its first Tab is slow,
    // whatever the command, as it looks through all its modules. So the first
    // one here is not irsync's. Each answer starts with the time it took.
    let mut ask = String::from(
        ". ./irsync.ps1\n\
         function Ask($line) {\n\
         $watch = [Diagnostics.Stopwatch]::StartNew()\n\
         $found = (TabExpansion2 $line $line.Length).CompletionMatches.CompletionText -join '|'\n\
         \"$($watch.ElapsedMilliseconds) \" + [uri]::EscapeDataString($found)\n\
         }\n\
         Ask 'another-program rea'\n",
    );
    for (typed, _) in cases {
        ask += &format!("Ask 'irsync {typed}'\n");
    }
    // Files, by PowerShell itself: how it spells them is its own.
    ask += "Ask 'irsync rea'\n";
    std::fs::write(home.join("ask.ps1"), ask).unwrap();
    let out = Command::new(program)
        .args(["-NoProfile", "-NonInteractive"])
        .args(["-ExecutionPolicy", "Bypass", "-File", "ask.ps1"])
        .envs(real.get_envs().filter_map(|(k, v)| Some((k, v?))))
        .env("PATH", &path)
        .current_dir(home)
        .output()
        .unwrap();
    let got = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    eprintln!("{program}, the milliseconds and the answer of each Tab:\n{got}{err}");
    let answers: Vec<&str> = got
        .lines()
        .map(|l| l.split_once(' ').map_or(l, |(_, answer)| answer))
        .collect();
    assert_eq!(answers.len(), cases.len() + 2, "{program}: {got}{err}");
    for ((typed, want), answer) in cases.iter().zip(&answers[1..]) {
        // Windows PowerShell leaves these three as they are.
        let answer = answer
            .replace('\'', "%27")
            .replace('(', "%28")
            .replace(')', "%29");
        assert_eq!(answer, *want, "{program}: {typed:?}: {err}");
    }
    let files = answers[answers.len() - 1];
    assert!(files.contains("readme.txt"), "{program}: {files}");
    assert!(!home.join("pwned").exists(), "Tab ran a name");
}

/// PowerShell 7. On Unix it is optional in CI too: few use it there.
#[test]
fn in_powershell_7() {
    let optional = cfg!(unix) && Command::new("pwsh").arg("-Version").output().is_err();
    if optional {
        eprintln!("skipping: pwsh is not installed");
    } else if installed("pwsh") {
        powershell("pwsh");
    }
}

#[cfg(windows)]
#[test]
fn in_windows_powershell() {
    if installed("powershell") {
        powershell("powershell");
    }
}
