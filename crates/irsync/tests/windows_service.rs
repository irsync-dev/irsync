//! The daemon as a real Windows service (ADR-0071): installed through the
//! service manager, started, found running and holding its lock, stopped
//! cleanly, and removed; once with its own virtual account and once with a
//! throwaway local user's account, who then stops and starts it without
//! admin rights. The setup test also checks that an upgrade restarts
//! another user's service that ran the old program, and that the user who
//! ran setup, and nobody else without admin rights, may stop the service.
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
        account_sid, install_service, remove_service, service_status, start_service, stop_service,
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

    /// Where a daemon that [`install_daemon`] installed keeps its state and
    /// its log.
    struct Installed {
        state: PathBuf,
        log: PathBuf,
    }

    /// A local user without admin rights, by name and password, who is to
    /// stop and start a service.
    #[derive(Clone, Copy)]
    struct User<'a> {
        name: &'a str,
        password: &'a str,
    }

    impl User<'_> {
        /// Runs `f` as this user.
        fn does<T>(&self, f: impl FnOnce() -> T) -> T {
            irsync_engine::platform::testutil::as_user(self.name, self.password, f)
                .unwrap_or_else(|e| panic!("acting as {}: {e}", self.name))
        }

        /// Their SID, as the service's security descriptor names them.
        fn sid(&self) -> String {
            let computer = std::env::var("COMPUTERNAME").expect("COMPUTERNAME");
            account_sid(&format!(r"{computer}\{}", self.name)).unwrap()
        }
    }

    /// Installs the daemon as the service `name`, which runs `program` as
    /// `account` (`grantee` is how icacls names it), with its config, key,
    /// state and log in `dir`. `controller` may start and stop it without
    /// admin rights. Does not start it.
    fn install_daemon(
        name: &str,
        program: &Path,
        account: ServiceAccount,
        grantee: &str,
        controller: Option<User>,
        dir: &Path,
    ) -> Installed {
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
            program,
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
            controller: controller.map(|u| u.sid()).as_deref(),
        })
        .unwrap();
        // Its account exists now: let it at the folder.
        run(Command::new("icacls").arg(dir).args([
            "/grant",
            &format!("{grantee}:(OI)(CI)F"),
            "/T",
            "/Q",
        ]));
        Installed { state, log }
    }

    /// The process id of the daemon that holds the lock in `state`, once
    /// it has written its record.
    fn daemon_pid(state: &Path, log: &Path) -> u32 {
        let until = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            match irsync_daemon::daemon_lock::probe(state) {
                Some(i) if i.pid != 0 => return i.pid,
                _ if std::time::Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                other => panic!(
                    "no daemon holds the lock in {}: {other:?}\nlog:\n{}",
                    state.display(),
                    std::fs::read_to_string(log).unwrap_or_default()
                ),
            }
        }
    }

    /// Removes a file when the test ends, also on a failure.
    struct RemoveFile(PathBuf);

    impl Drop for RemoveFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// Installs, starts, checks, stops and removes the daemon as the
    /// service `name`, run by `account` (`grantee` is how icacls names it).
    /// In between, `controller` stops and starts it without admin rights.
    fn round_trip(
        name: &str,
        account: ServiceAccount,
        grantee: &str,
        controller: Option<User>,
        cleanup: &Cleanup,
    ) {
        let dir = &cleanup.dir;
        // A copy of its own, as setup puts one in Program Files.
        let program = dir.join("irsync.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_irsync"), &program).unwrap();
        let Installed { state, log } =
            install_daemon(name, &program, account, grantee, controller, dir);

        let show_log = || std::fs::read_to_string(&log).unwrap_or_default();
        start_service(name).unwrap();
        let running = wait_for_service(name, ServiceRunState::Running, Duration::from_secs(60));
        assert!(running.is_ok(), "{running:?}\nlog:\n{}", show_log());
        let lock = irsync_daemon::daemon_lock::probe(&state);
        assert!(lock.is_some(), "no daemon lock\nlog:\n{}", show_log());

        if let Some(user) = controller {
            stops_and_starts(user, name);
        }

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

    /// `user`, who has no admin rights, stops the running service `name`
    /// and starts it again (ADR-0071, 2).
    fn stops_and_starts(user: User, name: &str) {
        let who = user.name;
        let code = user
            .does(|| stop_service(name, Duration::from_secs(60)))
            .unwrap_or_else(|e| panic!("{who} could not stop {name}: {e:#}"));
        assert_eq!(code, 0, "exit code after {who} stopped {name}");
        user.does(|| start_service(name))
            .unwrap_or_else(|e| panic!("{who} could not start {name}: {e:#}"));
        let running =
            user.does(|| wait_for_service(name, ServiceRunState::Running, Duration::from_secs(60)));
        assert!(running.is_ok(), "{running:?}");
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
            None,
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
                password: password.clone(),
            },
            &account,
            Some(User {
                name: &user,
                password: &password,
            }),
            &cleanup,
        );
    }

    /// `irsync setup --daemon=yes` installs this user's service and starts
    /// it; `irsync show` reports it running; `--daemon=no` removes it. The
    /// service reads the test's own config and state, as a user's
    /// (ADR-0074). In between, a setup that replaces the program restarts
    /// another user's service that ran the old one (ADR-0071, 7).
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

        // Whoever ran setup may stop the service without admin rights.
        // That was this test's own account, so the stand-in may not.
        let stand_in = User {
            name: &user,
            password: &password,
        };
        let refused = stand_in.does(|| stop_service(&name, Duration::from_secs(60)));
        assert!(
            refused.is_err(),
            "{user} stopped a service that another user set up"
        );
        assert_eq!(
            service_status(&name).unwrap().map(|s| s.state),
            Some(ServiceRunState::Running)
        );

        // Another user's service, which runs the same program. It is in
        // this test because it needs the copy in Program Files, which only
        // one test at a time can change.
        {
            let other = format!("irsync-test-o{}", std::process::id());
            let other_cleanup = Cleanup {
                service: other.clone(),
                user: None,
                dir: test_dir(&other),
            };
            let program = irsync_cli::service::scm::program_path().unwrap();
            let Installed {
                state: other_state,
                log: other_log,
            } = install_daemon(
                &other,
                &program,
                ServiceAccount::Virtual,
                &format!(r"NT SERVICE\{other}"),
                None,
                &other_cleanup.dir,
            );
            start_service(&other).unwrap();
            let running =
                wait_for_service(&other, ServiceRunState::Running, Duration::from_secs(60));
            assert!(running.is_ok(), "{running:?}");
            let before = daemon_pid(&other_state, &other_log);

            // An older build in Program Files: the same program with a few
            // bytes more. Both services run the one there now, which can
            // be renamed but not written. To `irsync.exe.old`, as an
            // earlier upgrade left it when a service was not restarted:
            // setup cannot delete it, and moves the program it replaces
            // to the next free name (#1428).
            let aside = RemoveFile(program.with_extension("exe.old"));
            let second = RemoveFile(program.with_extension("exe.old.1"));
            let _ = std::fs::remove_file(&second.0);
            let _ = std::fs::remove_file(&aside.0);
            std::fs::rename(&program, &aside.0).unwrap();
            let mut older = std::fs::read(&aside.0).unwrap();
            older.extend_from_slice(b"an older build, for the irsync tests");
            std::fs::write(&program, older).unwrap();

            let said = run(&["setup", "--daemon=yes", "--client=no", "--yes"]);
            assert!(
                said.contains(&format!("restarted the service {other},")),
                "{said}"
            );
            let running =
                wait_for_service(&other, ServiceRunState::Running, Duration::from_secs(60));
            assert!(running.is_ok(), "{running:?}\n{said}");
            let after = daemon_pid(&other_state, &other_log);
            assert_ne!(after, before, "the same process still runs {other}\n{said}");
            // This user's own service runs the new program too.
            assert_eq!(
                service_status(&name).unwrap().map(|s| s.state),
                Some(ServiceRunState::Running),
                "{}",
                logs()
            );
            assert_eq!(
                std::fs::read(&program).unwrap(),
                std::fs::read(env!("CARGO_BIN_EXE_irsync")).unwrap(),
                "setup left the older program in place"
            );
            assert!(second.0.is_file(), "setup did not keep the older program");
            drop(other_cleanup);
        }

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
        // The stand-in ran this setup: now they stop and start the service.
        stops_and_starts(stand_in, &name);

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
