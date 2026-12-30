//! The daemon as a real Windows service (ADR-0071): installed through the
//! service manager, started, found running and holding its lock, stopped
//! cleanly, and removed; once with its own virtual account and once with a
//! throwaway local user's account.
//!
//! Installing a service needs an admin and changes the machine, so these
//! run only where `IRSYNC_TEST_SERVICE=1` allows it: on CI's x86_64
//! Windows runner. Elsewhere they print a line that starts `skipping:`.
//! Each removes its service, user and folder even when it fails.

mod common;

/// Runs `irsync service-daemon` by hand: it says it is run by the service
/// manager, and fails. On every system.
#[test]
fn service_daemon_by_hand_refuses() {
    let home = tempfile::tempdir().unwrap();
    let out = common::irsync_bin(home.path(), &["service-daemon"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("irsync daemon"), "stderr: {err}");
}

#[cfg(windows)]
mod service {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    use irsync_engine::platform::service::{
        install_service, remove_service, service_status, start_service, stop_service,
        wait_for_service, ServiceAccount, ServiceRunState, ServiceSpec,
    };

    /// Whether this machine may get a service: `IRSYNC_TEST_SERVICE=1`.
    fn allowed(test: &str) -> bool {
        let ok = std::env::var_os("IRSYNC_TEST_SERVICE").is_some_and(|v| v == "1");
        if !ok {
            eprintln!("skipping: {test} installs a Windows service; set IRSYNC_TEST_SERVICE=1 to run it (CI does, as an admin)");
        }
        ok
    }

    /// What a test made, removed when it ends, also on a failure.
    struct Cleanup {
        service: String,
        user: Option<String>,
        dir: PathBuf,
    }

    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Err(e) = remove_service(&self.service, Duration::from_secs(60)) {
                eprintln!("removing the service {}: {e:#}", self.service);
            }
            if let Some(user) = &self.user {
                let _ = Command::new("net").args(["user", user, "/delete"]).status();
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn run_cmd(cmd: &mut Command) {
        run(cmd)
    }

    fn run(cmd: &mut Command) {
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{cmd:?}: {out:?}");
    }

    /// A folder the service's account can be given: not in the test
    /// user's profile, which another account may not open.
    fn test_dir(name: &str) -> PathBuf {
        let base = std::env::var_os("ProgramData").expect("ProgramData");
        let dir = Path::new(&base).join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Installs, starts, checks, stops and removes the daemon as the
    /// service `name`, run by `account` (`grantee` is how icacls names it).
    fn round_trip(name: &str, account: ServiceAccount, grantee: &str, cleanup: &Cleanup) {
        let dir = &cleanup.dir;
        // A copy of its own, as setup puts one in Program Files.
        let program = dir.join("irsync.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_irsync"), &program).unwrap();
        let state = dir.join("state");
        let config = dir.join("irsync.toml");
        std::fs::write(
            &config,
            format!(
                "state_dir = '{}'\n[daemon]\nidentity = '{}'\nrelay = \"disabled\"\n\
                 portmap = false\ndht = false\ndns = false\nmdns = false\n",
                state.display(),
                dir.join("daemon_ed25519").display()
            ),
        )
        .unwrap();
        let cfg = config.to_str().unwrap();
        // The config names where the key goes; the helper wants a home of
        // its own inside the temporary folder.
        let home = tempfile::tempdir().unwrap();
        let out = crate::common::irsync_bin(home.path(), &["--config", cfg, "id", "add", "daemon"]);
        assert!(out.status.success(), "id add daemon: {out:?}");
        let log = dir.join("daemon.log");

        install_service(&ServiceSpec {
            name,
            display_name: &format!("irsync test daemon ({name})"),
            description: "Written by the irsync tests; removed when they end",
            program: &program,
            args: vec![
                "service-daemon".into(),
                "--config".into(),
                config.clone().into(),
                "--log-file".into(),
                log.clone().into(),
                "--listen".into(),
                "127.0.0.1:0".into(),
                "-vv".into(),
            ],
            account,
        })
        .unwrap();
        // Its account exists now: let it at the folder.
        run(Command::new("icacls").arg(dir).args([
            "/grant",
            &format!("{grantee}:(OI)(CI)F"),
            "/T",
            "/Q",
        ]));

        let show_log = || std::fs::read_to_string(&log).unwrap_or_default();
        start_service(name).unwrap();
        let running = wait_for_service(name, ServiceRunState::Running, Duration::from_secs(60));
        assert!(running.is_ok(), "{running:?}\nlog:\n{}", show_log());
        let lock = irsync_daemon::daemon_lock::probe(&state);
        assert!(lock.is_some(), "no daemon lock\nlog:\n{}", show_log());

        let code = stop_service(name, Duration::from_secs(60)).unwrap();
        assert_eq!(code, 0, "exit code\nlog:\n{}", show_log());
        assert!(
            irsync_daemon::daemon_lock::probe(&state).is_none(),
            "lock still held\nlog:\n{}",
            show_log()
        );
        remove_service(name, Duration::from_secs(60)).unwrap();
        assert_eq!(service_status(name).unwrap(), None);
    }

    #[test]
    fn as_a_virtual_account() {
        if !allowed("as_a_virtual_account") {
            return;
        }
        let name = format!("irsync-test-v{}", std::process::id());
        let cleanup = Cleanup {
            service: name.clone(),
            user: None,
            dir: test_dir(&name),
        };
        round_trip(
            &name,
            ServiceAccount::Virtual,
            &format!(r"NT SERVICE\{name}"),
            &cleanup,
        );
    }

    #[test]
    fn as_a_local_user() {
        if !allowed("as_a_local_user") {
            return;
        }
        let pid = std::process::id();
        let name = format!("irsync-test-u{pid}");
        // Local user names are at most 20 characters.
        let user = format!("irsynct{pid}");
        let cleanup = Cleanup {
            service: name.clone(),
            user: Some(user.clone()),
            dir: test_dir(&name),
        };
        // A throwaway account on a throwaway runner, deleted at the end:
        // the password only has to meet Windows' rules for one, in at most
        // 14 characters, or `net user` asks a question nobody answers.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let password = format!("Ir!{nanos:08x}9z");
        run(Command::new("net").args(["user", &user, &password, "/add"]));
        let account = format!(
            r"{}\{user}",
            std::env::var("COMPUTERNAME").expect("COMPUTERNAME")
        );
        round_trip(
            &name,
            ServiceAccount::User {
                name: account.clone(),
                password,
            },
            &account,
            &cleanup,
        );
    }

    /// `irsync setup --daemon=yes` installs this user's service and starts
    /// it; `irsync show` reports it running; `--daemon=no` removes it. The
    /// service reads the test's own config and state, as a user's
    /// (ADR-0074).
    #[test]
    fn setup_installs_and_removes_the_service() {
        if !allowed("setup_installs_and_removes_the_service") {
            return;
        }
        let name = irsync_cli::service::scm::service_name();
        let home = tempfile::tempdir().unwrap();
        // A local user for --service-account=user, which stands in for
        // the runner's own account, whose password nobody knows.
        let user = format!("irsyncs{}", std::process::id());
        let cleanup = Cleanup {
            service: name.clone(),
            user: Some(user.clone()),
            dir: home.path().join("unused"),
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let password = format!("Ir!{nanos:08x}8y");
        run_cmd(Command::new("net").args(["user", &user, &password, "/add"]));
        let config = home.path().join("irsync.toml");
        std::fs::write(
            &config,
            "[daemon]\nrelay = \"disabled\"\nportmap = false\ndht = false\ndns = false\nmdns = false\n",
        )
        .unwrap();
        let cfg = config.to_str().unwrap();
        let state = home.path().join(".local").join("state").join("irsync");
        // What the daemon and the service said, for a failure.
        let logs = || {
            let read = |p: PathBuf| {
                std::fs::read_to_string(&p).unwrap_or_else(|e| format!("{}: {e}", p.display()))
            };
            format!(
                "daemon.log:\n{}\ndaemon.err:\n{}\nservice: {:?}",
                read(state.join("daemon.log")),
                read(state.join("daemon.err")),
                service_status(&name)
            )
        };
        // Without the helper's 30 s limit: installing and starting a
        // service can take longer on a busy runner.
        let run_env = |args: &[&str], env: &[(&str, &str)]| {
            let mut all = vec!["--config", cfg];
            all.extend_from_slice(args);
            // The real service manager, which test builds leave alone
            // unless told.
            let out = crate::common::irsync_command(home.path())
                .env("IRSYNC_TEST_SERVICE", "1")
                // Through the plan file and `service-admin`, as without
                // admin rights, but with no prompt.
                .env("IRSYNC_TEST_ELEVATE", "spawn")
                .envs(env.iter().copied())
                .args(&all)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(out.status.success(), "irsync {args:?}:\n{text}\n{}", logs());
            text
        };
        let run = |args: &[&str]| run_env(args, &[]);

        let said = run(&["setup", "--daemon=yes", "--client=no", "--yes"]);
        assert!(said.contains(&format!("Windows service {name}")), "{said}");
        let json = run(&["show", "--debug=json", "--redacted=no"]);
        let facts: serde_json::Value = serde_json::from_str(json.trim_end()).unwrap_or_else(|e| {
            panic!("{e}: {json}");
        });
        let service = &facts["service"];
        assert_eq!(service["name"], name.as_str(), "{service}");
        assert_eq!(service["written_by_irsync"], true, "{service}");
        assert_eq!(service["active"], true, "{service}");
        assert!(irsync_cli::service::scm::admin::has_firewall_rule(&name));
        let account = || {
            irsync_engine::platform::service::service_account_name(&name)
                .unwrap()
                .unwrap()
                .to_ascii_lowercase()
        };
        assert_eq!(
            account(),
            format!(r"nt service\{name}").to_ascii_lowercase()
        );

        // As the user's own account, which reads the user's folders: here
        // the stand-in, given the test's home as the real user has theirs.
        run_cmd(Command::new("icacls").arg(home.path()).args([
            "/grant",
            &format!("{user}:(OI)(CI)M"),
            "/T",
            "/Q",
        ]));
        let as_user = [
            ("IRSYNC_TEST_SERVICE_USER", user.as_str()),
            ("IRSYNC_TEST_SERVICE_PASSWORD", password.as_str()),
        ];
        run_env(
            &[
                "setup",
                "--daemon=yes",
                "--client=no",
                "--yes",
                "--service-account=user",
            ],
            &as_user,
        );
        assert!(
            account().ends_with(&format!(r"\{user}").to_ascii_lowercase()),
            "{}",
            account()
        );
        assert_eq!(
            service_status(&name).unwrap().map(|s| s.state),
            Some(ServiceRunState::Running),
            "{}",
            logs()
        );
        // Setup again without the flag keeps the account, and the service.
        let said = run_env(&["setup", "--daemon=yes", "--client=no", "--yes"], &as_user);
        assert!(
            account().ends_with(&format!(r"\{user}").to_ascii_lowercase()),
            "{}",
            account()
        );
        assert!(said.contains(&format!("Windows service {name}")), "{said}");

        let said = run(&["setup", "--daemon=no", "--client=no"]);
        assert!(
            said.contains(&format!("removed its Windows service {name}")),
            "{said}"
        );
        assert_eq!(service_status(&name).unwrap(), None);
        assert!(!irsync_cli::service::scm::admin::has_firewall_rule(&name));
        drop(cleanup);
    }
}
