mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
#[cfg(unix)]
use std::time::Instant;
use std::time::{Duration, SystemTime};

use common::snapshot;
use filegen::platform::{self, testutil};

#[test]
fn cli_help_and_seed_resume_exclusive() {
    let bin = env!("CARGO_BIN_EXE_filegen");
    let help = Command::new(bin).args(["run", "--help"]).output().unwrap();
    assert!(help.status.success());
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(
        help.contains(
            "With --seed, truncate an existing log and state file for this prefix \
             instead of refusing"
        ),
        "{help}"
    );
    // neither --seed nor --resume
    let out = Command::new(bin)
        .args(["run", "--steps", "1", "/tmp"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let out = Command::new(bin)
        .args([
            "run", "--steps", "1", "--seed", "1", "--resume", "x", "/tmp",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn cli_resume_appends_where_the_state_file_is() {
    // The first run finds its out dir through $FILEGENTMP; the resume runs
    // with $FILEGENTMP pointing elsewhere and still appends to that history.
    let t = tempfile::TempDir::new().unwrap();
    let (root, first, second) = (
        t.path().join("root"),
        t.path().join("o1"),
        t.path().join("o2"),
    );
    for d in [&root, &first, &second] {
        std::fs::create_dir(d).unwrap();
    }
    let bin = env!("CARGO_BIN_EXE_filegen");
    let run = |env: &std::path::Path, args: &[&str]| {
        Command::new(bin)
            .env("FILEGENTMP", env)
            .args(["run", "-q", "--set", "max_file_size=16K"])
            .args(args)
            .arg(&root)
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(run(&first, &["--seed", "3", "--steps", "20"]), Some(0));
    let state = first.join("filegen-3.state.yaml");
    let state_arg = state.to_str().unwrap();
    assert_eq!(
        run(&second, &["--resume", state_arg, "--steps", "10"]),
        Some(0)
    );
    let log = std::fs::read_to_string(first.join("filegen-3.log")).unwrap();
    assert_eq!(log.lines().filter(|l| l.starts_with("# run")).count(), 2);
    assert_eq!(log.lines().filter(|l| l.starts_with("step=")).count(), 30);
    assert_eq!(std::fs::read_dir(&second).unwrap().count(), 0);
}

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_filegen"))
}

/// A temp dir holding an empty `root` and an empty output dir `out`.
fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let t = tempfile::TempDir::new().unwrap();
    let (root, out) = (t.path().join("root"), t.path().join("out"));
    fs::create_dir(&root).unwrap();
    fs::create_dir(&out).unwrap();
    (t, root, out)
}

fn lines_starting(log: &Path, prefix: &str) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap()
        .lines()
        .filter(|l| l.starts_with(prefix))
        .map(str::to_string)
        .collect()
}

fn steps_done(state: &Path) -> u64 {
    filegen::state::read(state).unwrap().steps_done
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The quoted value of `key="..."` in a log line, escapes kept.
fn quoted_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let start = line.find(&format!(" {key}=\""))? + key.len() + 3;
    let rest = &line[start..];
    let mut escaped = false;
    for (i, c) in rest.char_indices() {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return Some(&rest[..i]),
            _ => escaped = false,
        }
    }
    panic!("unterminated {key} value in {line:?}");
}

#[test]
fn cli_run_seed_then_resume_exit_codes_and_files() {
    let (_t, root, out) = dirs();
    let o = bin()
        .args(["run", "--seed", "5", "--steps", "100", "--out-dir"])
        .arg(&out)
        .args(["--set", "max_file_size=16K"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let (log, state) = (out.join("filegen-5.log"), out.join("filegen-5.state.yaml"));
    assert!(log.is_file() && state.is_file());
    let err = stderr(&o);
    let out_canon = out.canonicalize().unwrap();
    for p in [&log, &state] {
        let p = out_canon.join(p.file_name().unwrap());
        assert!(err.contains(p.to_str().unwrap()), "{err}");
    }
    assert_eq!(steps_done(&state), 100);

    let o = bin()
        .args(["run", "-q", "--steps", "50", "--resume"])
        .arg(&state)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(steps_done(&state), 150);
    assert_eq!(lines_starting(&log, "# run ").len(), 2);
    assert_eq!(lines_starting(&log, "step=").len(), 150);

    let again = || {
        let mut c = bin();
        c.args(["run", "-q", "--seed", "5", "--steps", "1", "--out-dir"])
            .arg(&out)
            .arg(&root);
        c
    };
    let o = again().output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    for want in ["--resume", "--prefix", "--force"] {
        assert!(err.contains(want), "{err}");
    }
    // The refusal leaves the history alone.
    assert_eq!(lines_starting(&log, "# run ").len(), 2);

    let o = again().arg("--force").output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(lines_starting(&log, "# run ").len(), 1);
    assert_eq!(lines_starting(&log, "step=").len(), 1);
    assert_eq!(steps_done(&state), 1);
}

#[test]
fn cli_prefix_and_env_lookup() {
    let (t, root, _) = dirs();
    let (o2, o3) = (t.path().join("o2"), t.path().join("o3"));
    fs::create_dir(&o2).unwrap();
    fs::create_dir(&o3).unwrap();
    let o = bin()
        .env("FILEGENTMP", &o2)
        .env("TMPDIR", &o3)
        .args([
            "run", "-q", "--seed", "7", "--steps", "5", "--prefix", "mine",
        ])
        .args(["--set", "max_file_size=16K"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(o2.join("mine.log").is_file());
    assert!(o2.join("mine.state.yaml").is_file());
    assert_eq!(fs::read_dir(&o3).unwrap().count(), 0);

    let o = bin()
        .env_remove("FILEGENTMP")
        .env("TMPDIR", &o3)
        .args(["run", "-q", "--seed", "7", "--steps", "5"])
        .args(["--set", "max_file_size=16K"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(o3.join("filegen-7.log").is_file());
    assert!(o3.join("filegen-7.state.yaml").is_file());
    assert_eq!(fs::read_dir(&o2).unwrap().count(), 2);
}

#[test]
fn cli_bad_config_exits_2() {
    let (t, root, out) = dirs();
    let cfg = t.path().join("cfg.yaml");
    fs::write(&cfg, "max_total_sise: 4M\n").unwrap();
    let o = bin()
        .args(["run", "--seed", "1", "--steps", "1", "--config"])
        .arg(&cfg)
        .arg("--out-dir")
        .arg(&out)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("max_total_sise"), "{}", stderr(&o));

    let o = bin()
        .args([
            "run",
            "--seed",
            "1",
            "--steps",
            "1",
            "--set",
            "names.bogus=1",
        ])
        .arg("--out-dir")
        .arg(&out)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("bogus"), "{}", stderr(&o));
    // Neither refusal started a history or touched the tree.
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn cli_never_touches_planted_manifests() {
    let (_t, root, out) = dirs();
    fs::create_dir_all(root.join("d/.fileset.fjall")).unwrap();
    fs::create_dir_all(root.join("d/e")).unwrap();
    let planted = [
        (root.join(".fileset.sqlite"), &b"sqlite manifest"[..]),
        (root.join("d/.fileset.fjall/x"), &b"fjall segment"[..]),
        (
            root.join("d/e/.fileset.sqlite-wal"),
            &b"write-ahead log"[..],
        ),
    ];
    // An old mtime, so any rewrite would show.
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    for (p, bytes) in &planted {
        fs::write(p, bytes).unwrap();
        fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let o = bin()
        .args(["run", "-q", "--seed", "6", "--steps", "2000", "--out-dir"])
        .arg(&out)
        .args(["--set", "max_file_size=16K", "--set", "max_total_size=4M"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    for (p, bytes) in &planted {
        assert_eq!(fs::read(p).unwrap(), *bytes, "{}", p.display());
        let md = fs::symlink_metadata(p).unwrap();
        assert_eq!(md.modified().unwrap(), old, "{}", p.display());
    }
    assert!(root.join("d/.fileset.fjall").is_dir());
    let steps = lines_starting(&out.join("filegen-6.log"), "step=");
    assert_eq!(steps.len(), 2000);
    for l in &steps {
        for key in ["path", "to"] {
            if let Some(v) = quoted_value(l, key) {
                assert!(!v.contains(".fileset"), "{l}");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn cli_sigterm_resumable() {
    interrupt_then_resume(testutil::SIGTERM, "SIGTERM", 8);
}

#[cfg(unix)]
#[test]
fn cli_sigint_resumable() {
    interrupt_then_resume(testutil::SIGINT, "SIGINT", 21);
}

/// Sends `sig` (named `name`) to a long run of `seed` once it has logged 50
/// steps: the run exits with 128 + the signal number after writing its
/// footer and state; resumed for 100 more steps, the tree is the
/// uninterrupted run's.
#[cfg(unix)]
fn interrupt_then_resume(sig: i32, name: &str, seed: u64) {
    let (t, root, out) = dirs();
    let sets = ["--set", "max_file_size=4K"];
    let seed_arg = seed.to_string();
    let mut child = bin()
        .args(["run", "-q", "--seed", &seed_arg, "--steps", "200000"])
        .arg("--out-dir")
        .arg(&out)
        .args(sets)
        .arg(&root)
        .spawn()
        .unwrap();
    let log = out.join(format!("filegen-{seed}.log"));
    let state = out.join(format!("filegen-{seed}.state.yaml"));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let n = fs::read_to_string(&log)
            .map(|s| s.lines().filter(|l| l.starts_with("step=")).count())
            .unwrap_or(0);
        if n >= 50 {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("no 50 step lines within 30 s (saw {n})");
        }
        if let Some(st) = child.try_wait().unwrap() {
            panic!("run ended before the signal: {st}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    testutil::send_interrupt(child.id(), sig);
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(128 + sig), "{name}");

    let done = steps_done(&state);
    assert!((50..200000).contains(&done), "{done}");
    assert_eq!(lines_starting(&log, "step=").len() as u64, done);
    let ends = lines_starting(&log, "# end ");
    assert_eq!(ends.len(), 1);
    assert!(
        ends[0].starts_with(&format!(
            "# end steps_done={done} outcome=\"interrupted: {name}\" "
        )),
        "{}",
        ends[0]
    );

    let o = bin()
        .args(["run", "-q", "--steps", "100", "--resume"])
        .arg(&state)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let total = done + 100;
    assert_eq!(steps_done(&state), total);

    // Absolute symlink targets carry the root's path, so the fresh run
    // happens at the same path once the resumed tree is snapshotted.
    let resumed = snapshot(&root);
    fs::rename(&root, t.path().join("resumed")).unwrap();
    fs::create_dir(&root).unwrap();
    let o = bin()
        .args([
            "run",
            "-q",
            "--seed",
            &seed_arg,
            "--steps",
            &total.to_string(),
        ])
        .arg("--out-dir")
        .arg(t.path().join("fresh-out"))
        .args(sets)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(resumed, snapshot(&root));
}

#[cfg(unix)]
#[test]
fn cli_sigterm_during_startup_is_resumable() {
    interrupt_during_startup(testutil::SIGTERM, "SIGTERM", false);
}

#[cfg(unix)]
#[test]
fn cli_sigint_during_startup_is_resumable() {
    interrupt_during_startup(testutil::SIGINT, "SIGINT", false);
}

#[cfg(unix)]
#[test]
fn cli_sigterm_during_a_forced_startup_leaves_a_state() {
    interrupt_during_startup(testutil::SIGTERM, "SIGTERM", true);
}

/// Sends `sig` (named `name`) to a run that is still starting: its config
/// file is a FIFO, so it waits there until this test closes the writing end.
/// The run takes no step, leaves the tree alone, and exits with 128 + the
/// signal number after writing a footer and a state that a resume goes on
/// from. With `force`, it replaces an earlier run's log and state.
#[cfg(unix)]
fn interrupt_during_startup(sig: i32, name: &str, force: bool) {
    let (t, root, out) = dirs();
    let sets = ["--set", "max_file_size=4K"];
    if force {
        let o = bin()
            .args(["run", "-q", "--seed", "31", "--steps", "20", "--out-dir"])
            .arg(&out)
            .args(sets)
            .arg(&root)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    }
    let before = snapshot(&root);
    let config = t.path().join("config.yaml");
    assert!(testutil::mkfifo(&config));
    let mut child = bin()
        .args(["run", "-q", "--seed", "31", "--steps", "200000"])
        .args(force.then_some("--force"))
        .arg("--config")
        .arg(&config)
        .arg("--out-dir")
        .arg(&out)
        .args(sets)
        .arg(&root)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let writer = loop {
        if let Some(w) = testutil::fifo_writer(&config) {
            break w;
        }
        if let Some(st) = child.try_wait().unwrap() {
            panic!("run ended before the signal: {st}");
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the run did not open its config file within 30 s");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    testutil::send_interrupt(child.id(), sig);
    // Nothing written: an empty config file, which changes no setting. The
    // signal can cut the run's `open` short, and the system then starts it
    // again; on macOS it waits for a new writer if this one has gone by
    // then. So keep offering one until the run ends.
    let mut writer = Some(writer);
    let deadline = Instant::now() + Duration::from_secs(30);
    let st = loop {
        std::thread::sleep(Duration::from_millis(20));
        drop(writer.take());
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the run did not end within 30 s of {name}");
        }
        writer = testutil::fifo_writer(&config);
    };
    assert_eq!(st.code(), Some(128 + sig), "{name}: {st}");

    assert_eq!(snapshot(&root), before);
    let log = out.join("filegen-31.log");
    let state = out.join("filegen-31.state.yaml");
    assert_eq!(steps_done(&state), 0);
    assert_eq!(lines_starting(&log, "# run ").len(), 1);
    assert_eq!(lines_starting(&log, "step=").len(), 0);
    let ends = lines_starting(&log, "# end ");
    assert_eq!(ends.len(), 1);
    assert!(
        ends[0].starts_with(&format!(
            "# end steps_done=0 outcome=\"interrupted: {name}\" "
        )),
        "{}",
        ends[0]
    );

    let o = bin()
        .args(["run", "-q", "--steps", "50", "--resume"])
        .arg(&state)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(steps_done(&state), 50);
}

#[test]
fn cli_dry_run_leaves_tree_untouched() {
    let (_t, root, out) = dirs();
    let real = bin()
        .args(["run", "-q", "--seed", "9", "--steps", "200", "--out-dir"])
        .arg(&out)
        .args(["--set", "max_file_size=16K"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(real.status.code(), Some(0), "{}", stderr(&real));
    let before = snapshot(&root);
    assert!(!before.is_empty());

    let o = bin()
        .args(["run", "-q", "--dry-run", "--seed", "10", "--steps", "300"])
        .arg("--out-dir")
        .arg(&out)
        .args(["--set", "max_file_size=16K"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(snapshot(&root), before);
    assert!(out.join("filegen-10.dry.state.yaml").is_file());
    assert!(!out.join("filegen-10.log").exists());
    let steps = lines_starting(&out.join("filegen-10.dry.log"), "step=");
    assert_eq!(steps.len(), 300);
    for l in &steps {
        assert!(l.split(' ').any(|w| w == "dry=1"), "{l}");
    }
}

#[test]
fn cli_verbose_echoes_steps_quiet_silences() {
    let (_t, root, out) = dirs();
    let o = bin()
        .args(["run", "-v", "--seed", "11", "--steps", "10", "--out-dir"])
        .arg(&out)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let err = stderr(&o);
    assert!(
        err.lines()
            .filter(|l| l.starts_with("step=") && l.contains(" op="))
            .count()
            >= 10,
        "{err}"
    );

    let o = bin()
        .args(["run", "-q", "--seed", "12", "--steps", "10", "--out-dir"])
        .arg(&out)
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(o.stderr.is_empty(), "{}", stderr(&o));
    assert!(o.stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn cli_read_only_files_do_not_stop_the_run() {
    let (_t, root, out) = dirs();
    // As in a git checkout: files without owner write. Unless running as
    // root (which may write them anyway), the walk puts them off limits.
    fs::create_dir(root.join("sub")).unwrap();
    let planted: Vec<PathBuf> = (0..20)
        .map(|i| {
            let dir = if i % 2 == 0 { "" } else { "sub/" };
            let p = root.join(format!("{dir}ro{i}.txt"));
            fs::write(&p, format!("read only {i}")).unwrap();
            testutil::set_mode(&p, 0o444);
            p
        })
        .collect();
    let o = bin()
        .args(["run", "-q", "--seed", "13", "--steps", "500", "--out-dir"])
        .arg(&out)
        .args(["--set", "max_file_size=16K", "--set", "max_total_size=4M"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(steps_done(&out.join("filegen-13.state.yaml")), 500);
    if !platform::is_root() {
        for (i, p) in planted.iter().enumerate() {
            assert_eq!(fs::read_to_string(p).unwrap(), format!("read only {i}"));
        }
    }
}

/// The Windows counterpart of the test above: files with the read-only
/// attribute are off limits, and the run goes on around them.
#[cfg(windows)]
#[test]
fn cli_read_only_files_do_not_stop_the_run() {
    let (_t, root, out) = dirs();
    let set_readonly = |p: &Path, on: bool| {
        let mut perms = fs::metadata(p).unwrap().permissions();
        perms.set_readonly(on);
        fs::set_permissions(p, perms).unwrap();
    };
    fs::create_dir(root.join("sub")).unwrap();
    let planted: Vec<PathBuf> = (0..20)
        .map(|i| {
            let dir = if i % 2 == 0 { "" } else { "sub/" };
            let p = root.join(format!("{dir}ro{i}.txt"));
            fs::write(&p, format!("read only {i}")).unwrap();
            set_readonly(&p, true);
            p
        })
        .collect();
    let o = bin()
        .args(["run", "-q", "--seed", "13", "--steps", "500", "--out-dir"])
        .arg(&out)
        .args(["--set", "max_file_size=16K", "--set", "max_total_size=4M"])
        .arg(&root)
        .output()
        .unwrap();
    // Whatever happened, the attribute comes off so the temp dir can go.
    let still_there: Vec<bool> = planted.iter().map(|p| p.exists()).collect();
    for p in planted.iter().filter(|p| p.exists()) {
        set_readonly(p, false);
    }
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(steps_done(&out.join("filegen-13.state.yaml")), 500);
    assert!(
        still_there.iter().all(|&e| e),
        "a read-only file was removed"
    );
    for (i, p) in planted.iter().enumerate() {
        assert_eq!(fs::read_to_string(p).unwrap(), format!("read only {i}"));
    }
}

/// Every entry below `dir`, as relative paths.
fn entries_below(dir: &Path) -> Vec<PathBuf> {
    snapshot(dir)
        .into_iter()
        .map(|e| PathBuf::from(String::from_utf8(e.0).unwrap()))
        .collect()
}

#[test]
fn cli_relative_out_dir_resumes_from_another_cwd() {
    let t = tempfile::TempDir::new().unwrap();
    let (root, a, b) = (
        t.path().join("root"),
        t.path().join("a"),
        t.path().join("b"),
    );
    for d in [&root, &a, &b] {
        fs::create_dir(d).unwrap();
    }
    let o = bin()
        .current_dir(&a)
        .args([
            "run",
            "-q",
            "--seed",
            "14",
            "--steps",
            "20",
            "--out-dir",
            "out",
        ])
        .args(["--set", "max_file_size=16K"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let (log, state) = (
        a.join("out/filegen-14.log"),
        a.join("out/filegen-14.state.yaml"),
    );
    // The state records the directory actually used, not the relative name.
    let saved = filegen::state::read(&state).unwrap().config.out_dir;
    assert_eq!(saved, Some(a.join("out").canonicalize().unwrap()));

    let o = bin()
        .current_dir(&b)
        .args([
            "run",
            "-q",
            "--steps",
            "10",
            "--resume",
            "../a/out/filegen-14.state.yaml",
        ])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(lines_starting(&log, "# run ").len(), 2);
    assert_eq!(lines_starting(&log, "step=").len(), 30);
    assert_eq!(steps_done(&state), 30);
    assert_eq!(entries_below(&b), Vec::<PathBuf>::new());
    assert_eq!(
        entries_below(&a),
        [
            PathBuf::from("out"),
            "out/filegen-14.log".into(),
            "out/filegen-14.state.yaml".into()
        ]
    );
}

#[test]
fn cli_config_file_out_dir_in_the_lookup_order() {
    let (t, root, out) = dirs();
    let (env_dir, cfg_dir) = (t.path().join("env"), t.path().join("from-config"));
    fs::create_dir(&env_dir).unwrap();
    let cfg = t.path().join("cfg.yaml");
    fs::write(&cfg, format!("out_dir: {:?}\n", cfg_dir.to_str().unwrap())).unwrap();
    let run = |seed: &str, extra: &[&std::ffi::OsStr]| {
        let o = bin()
            .env("FILEGENTMP", &env_dir)
            .env("TMPDIR", &env_dir)
            .args(["run", "-q", "--seed", seed, "--steps", "5", "--config"])
            .arg(&cfg)
            .args(["--set", "max_file_size=16K"])
            .args(extra)
            .arg(&root)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    };
    // The config file's out_dir beats $FILEGENTMP and $TMPDIR.
    run("15", &[]);
    assert!(cfg_dir.join("filegen-15.log").is_file());
    assert!(cfg_dir.join("filegen-15.state.yaml").is_file());
    assert_eq!(fs::read_dir(&env_dir).unwrap().count(), 0);
    // --out-dir beats the config file.
    run("16", &["--out-dir".as_ref(), out.as_os_str()]);
    assert!(out.join("filegen-16.log").is_file());
    assert!(!cfg_dir.join("filegen-16.log").exists());
    assert_eq!(fs::read_dir(&env_dir).unwrap().count(), 0);
}

#[test]
fn cli_resume_names_a_missing_or_unreadable_state_file() {
    let (t, root, _) = dirs();
    let missing = t.path().join("gone.state.yaml");
    // A directory: it exists but cannot be read as a file.
    let unreadable = t.path().join("dir.state.yaml");
    fs::create_dir(&unreadable).unwrap();
    for state in [&missing, &unreadable] {
        let o = bin()
            .args(["run", "-q", "--steps", "1", "--resume"])
            .arg(state)
            .arg(&root)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
        let err = stderr(&o);
        let want = format!("state file {}: ", state.display());
        assert!(err.contains(&want), "{err}");
        assert!(err.contains("(os error "), "{err}");
    }
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn cli_warns_when_steps_found_nothing_to_do() {
    let (_t, root, out) = dirs();
    let run = |seed: &str, quiet: bool| {
        let mut c = bin();
        c.args(["run", "--seed", seed, "--steps", "4", "--out-dir"])
            .arg(&out)
            .args(["--set", "max_path_len=0"]);
        if quiet {
            c.arg("-q");
        }
        c.arg(&root).output().unwrap()
    };
    let o = run("18", false);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let err = stderr(&o);
    assert_eq!(
        err.lines().filter(|l| l.contains("warning")).count(),
        1,
        "{err}"
    );
    assert!(err.contains("4 of 4 steps"), "{err}");
    let o = run("19", true);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(o.stderr.is_empty(), "{}", stderr(&o));
    let ends = lines_starting(&out.join("filegen-19.log"), "# end ");
    assert!(ends[0].ends_with(" skipped=4"), "{}", ends[0]);
}

/// Everything about `dir` and the entries below it, never following
/// symlinks: relative path ("" for `dir`), mode, size, mtime to the
/// nanosecond, and the content of files or the target of symlinks.
type Exact = Vec<(PathBuf, u32, u64, (i64, i64), Vec<u8>)>;

fn exact_snapshot(dir: &Path) -> Exact {
    use platform::FileKind;
    let mut out = Exact::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        let md = platform::lstat(&p).unwrap();
        let data = if md.kind == FileKind::Dir {
            for e in fs::read_dir(&p).unwrap() {
                stack.push(e.unwrap().path());
            }
            Vec::new()
        } else if md.kind == FileKind::Symlink {
            platform::read_link(&p).unwrap()
        } else {
            fs::read(&p).unwrap()
        };
        let rel = p.strip_prefix(dir).unwrap().to_path_buf();
        let ns = 1_000_000_000;
        let mtime = (
            md.mtime_ns.div_euclid(ns) as i64,
            md.mtime_ns.rem_euclid(ns) as i64,
        );
        out.push((rel, md.mode, md.size, mtime, data));
    }
    out.sort();
    out
}

#[test]
fn cli_never_writes_beside_the_root() {
    let t = tempfile::TempDir::new().unwrap();
    if !testutil::symlinks_available(t.path()) {
        return;
    }
    let (root, out, canary) = (
        t.path().join("root"),
        t.path().join("out"),
        t.path().join("canary"),
    );
    for d in [&root, &out, &canary] {
        fs::create_dir(d).unwrap();
    }
    fs::create_dir(canary.join("sub")).unwrap();
    for (rel, bytes) in [
        ("a.txt", &b"canary a"[..]),
        ("b.bin", &[0u8, 1, 2, 3][..]),
        ("sub/c", &b"canary c"[..]),
    ] {
        fs::write(canary.join(rel), bytes).unwrap();
    }
    // An old mtime on every canary entry, so any change to one shows. Set
    // through the platform: a directory cannot be opened as a file
    // everywhere.
    for rel in ["a.txt", "b.bin", "sub/c", "sub", ""] {
        platform::set_mtime(&canary.join(rel), 1_000_000_000, 0).unwrap();
    }
    // Links into the canary, one absolute and one relative, in the root.
    testutil::symlink(&canary, &root.join("abs")).unwrap();
    testutil::symlink(Path::new("../canary"), &root.join("rel")).unwrap();
    let before = exact_snapshot(&canary);

    let o = bin()
        .args(["run", "-q", "--seed", "17", "--steps", "3000", "--out-dir"])
        .arg(&out)
        .args(["--set", "max_file_size=16K", "--set", "max_total_size=4M"])
        .arg(&root)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(steps_done(&out.join("filegen-17.state.yaml")), 3000);
    assert_eq!(exact_snapshot(&canary), before);
    assert_eq!(
        entries_below(&out),
        [
            PathBuf::from("filegen-17.log"),
            "filegen-17.state.yaml".into()
        ]
    );
    assert_eq!(
        fs::read_dir(t.path()).unwrap().count(),
        3,
        "only root, out and canary beside the root"
    );
}

#[test]
fn version_flag_prints_the_long_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_filegen"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("filegen {}\n", filegen::VERSION)
    );
    // Built in a checkout, so the commit follows the version.
    let v = filegen::VERSION;
    assert!(
        v.starts_with(concat!(env!("CARGO_PKG_VERSION"), " (")),
        "{v}"
    );
}
