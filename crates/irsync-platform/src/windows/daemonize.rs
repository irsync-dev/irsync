//! A daemon started in the background (`irsync setup --no-service`), and
//! told by its pid to stop. Windows has no signals, and a console event
//! reaches only the processes of one console, which a daemon in the
//! background does not share. So each daemon outside a service makes a
//! named event, `Local\irsync-stop-PID`, that [`send_stop`] sets. There is
//! no reload: the daemon is restarted to re-read its settings.

use std::fs::File;
use std::os::windows::io::AsHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::OnceLock;

use anyhow::{anyhow, Context};
use tokio::sync::watch;

use super::native;

/// Whether [`send_reload`] can tell a daemon to re-read its settings. Not
/// here: the daemon is stopped and started again instead.
pub const RELOAD: bool = false;

/// How long a daemon started in the background runs, as setup says it:
/// the system ends every process of a session when its user signs out. One
/// started over ssh is in no such session, and runs until the machine
/// restarts.
pub const BACKGROUND_UNTIL: &str = "until you sign out or the machine restarts";

/// Not on Windows: see [`RELOAD`].
pub fn send_reload(_pid: u32) -> anyhow::Result<()> {
    anyhow::bail!("a daemon on Windows cannot be told to reload its settings; restart it")
}

/// The name of the stop event of the process `pid`, NUL-terminated.
/// `Local\`: in the namespace of this session, where setup runs and the
/// daemon it started.
fn stop_event_name(pid: u32) -> Vec<u16> {
    format!(r"Local\irsync-stop-{pid}")
        .encode_utf16()
        .chain([0])
        .collect()
}

/// Tells the daemon `pid` to stop, through its stop event. Does not wait
/// for it.
pub fn send_stop(pid: u32) -> anyhow::Result<()> {
    let event = native::open_event_to_set(&stop_event_name(pid)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow!(
                "the daemon (pid {pid}) cannot be told to stop: it has exited, runs in \
                 another session, or is from an irsync that stops only with Ctrl-C; \
                 stop it yourself"
            )
        } else {
            anyhow!(e).context(format!("stopping the daemon (pid {pid})"))
        }
    })?;
    native::set_event(event.as_handle()).with_context(|| format!("stopping the daemon (pid {pid})"))
}

/// This process's stop requests ([`send_stop`]): the value turns `true`
/// at the first. The event is made on the first call, and a thread of its
/// own waits on it. `None` when it cannot be made, or when another
/// process made one of that name first, which could then stop this one at
/// will.
pub(super) fn stop_requests() -> Option<watch::Receiver<bool>> {
    static STOP: OnceLock<Option<watch::Sender<bool>>> = OnceLock::new();
    STOP.get_or_init(|| {
        let (event, existed) = native::create_event(&stop_event_name(std::process::id())).ok()?;
        if existed {
            return None;
        }
        let (tx, _) = watch::channel(false);
        let sender = tx.clone();
        std::thread::Builder::new()
            .name("irsync-stop".into())
            .spawn(move || {
                native::wait_for(event.as_handle());
                sender.send_replace(true);
            })
            .ok()?;
        Some(tx)
    })
    .as_ref()
    .map(watch::Sender::subscribe)
}

/// Opens the daemon's log `log` to append to, made if missing. Windows
/// has no modes; the file takes the folder's permissions.
pub fn open_log(log: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
}

/// Makes `cmd` start its program with a console of its own that has no
/// window (`CREATE_NO_WINDOW`), so no Ctrl-C, Ctrl-Break or closing of
/// the window it was started from reaches it, and it outlives that window.
/// It is told to stop with [`send_stop`] instead.
pub fn new_session(cmd: &mut Command) {
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

/// Starts `cmd` as a daemon that outlives this process and its session:
/// [`new_session`], and outside the job this process runs in. Windows'
/// ssh server puts each session's processes in a job that ends them all
/// when the session closes, and allows a process to leave it
/// (`CREATE_BREAKAWAY_FROM_JOB`). Where a job forbids that, the start is
/// refused, and `cmd` is started inside it instead. With whether it was:
/// such a daemon ends with the job.
///
/// First makes every handle of this process not inheritable. Windows gives
/// a child every inheritable handle of its parent, not only those `cmd`
/// names, so the daemon would hold open the pipes of whatever started this
/// process (an ssh session, a test, the shell between them), which then
/// waits for their end as long as the daemon runs. The handles `cmd`
/// names still reach it: the standard library hands on copies. Call it
/// only while no other thread of this process starts a program: the handles
/// the standard library prepares for that one would lose the flag too.
pub fn spawn_detached(cmd: &mut Command) -> std::io::Result<(Child, bool)> {
    use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW};
    native::handles_not_inherited();
    new_session(cmd);
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB);
    match cmd.spawn() {
        Ok(child) => Ok((child, false)),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            cmd.creation_flags(CREATE_NO_WINDOW);
            Ok((cmd.spawn()?, true))
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_stop_reaches_the_stop_requests_of_that_process() {
        let mut stop = stop_requests().expect("a stop event");
        assert!(!*stop.borrow());
        send_stop(std::process::id()).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), stop.wait_for(|s| *s))
                .await
                .expect("the stop request within 10 s")
                .unwrap();
        });
        // A later listener sees it too.
        assert!(*stop_requests().unwrap().borrow());
    }

    #[test]
    fn send_stop_to_a_process_without_a_stop_event_says_so() {
        // The System process, which never makes one.
        let e = send_stop(4).unwrap_err();
        assert!(format!("{e:#}").contains("cannot be told to stop"), "{e:#}");
    }

    /// Set for [`detach_helper`] by [`detached_in`].
    const HELPER: &str = "IRSYNC_TEST_DETACH_HELPER";

    /// Nothing, unless [`detached_in`] runs it: then waits for a line on
    /// stdin (by then it is in the job), starts a long `ping` with
    /// [`spawn_detached`], and prints its pid and whether it is bound to
    /// the job.
    #[test]
    fn detach_helper() {
        if std::env::var_os(HELPER).is_none() {
            return;
        }
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        let mut cmd = Command::new("ping");
        cmd.args(["-n", "60", "127.0.0.1"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let (child, bound) = spawn_detached(&mut cmd).unwrap();
        println!("detached {} {bound}", child.id());
    }

    /// What [`detached_in`] found.
    #[derive(Debug, PartialEq)]
    struct Detached {
        /// [`spawn_detached`] said the child stays in the job.
        bound: bool,
        /// The child still ran once the job was closed.
        outlived_the_job: bool,
        /// A pipe the helper inherited, though not as a standard handle,
        /// ended when the helper did: the child holds none of it.
        pipe_ended: bool,
    }

    /// Runs [`detach_helper`] in a job that ends its processes when it
    /// closes, with the write end of a pipe among the handles it inherits,
    /// as a shell in an ssh session passes on the session's pipe. Then
    /// closes the job once the helper has started its child.
    fn detached_in(breakaway: bool) -> Detached {
        use std::io::{Read, Write};
        let job = native::kill_on_close_job(breakaway).unwrap();
        let (mut reader, writer) = std::io::pipe().unwrap();
        native::make_inheritable(writer.as_handle()).unwrap();
        let mut helper = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "windows::daemonize::tests::detach_helper",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(HELPER, "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(writer);
        native::assign_to_job(job.as_handle(), helper.as_handle()).unwrap();
        writeln!(helper.stdin.take().unwrap()).unwrap();
        // Read up to the line only, not to the end: a child that held the
        // helper's stdout would keep that open. The rest is read at the end.
        let mut out = std::io::BufReader::new(helper.stdout.take().unwrap());
        let mut seen = String::new();
        let line = loop {
            let mut l = String::new();
            if std::io::BufRead::read_line(&mut out, &mut l).unwrap() == 0 {
                panic!("no line from the helper: {seen}");
            }
            if let Some((_, rest)) = l.split_once("detached ") {
                break rest.trim().to_string();
            }
            seen.push_str(&l);
        };
        assert!(helper.wait().unwrap().success());
        let mut words = line.split_whitespace();
        let pid: u32 = words.next().unwrap().parse().unwrap();
        let bound: bool = words.next().unwrap().parse().unwrap();
        assert!(native::process_running(pid), "the child did not start");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut rest = Vec::new();
            let _ = reader.read_to_end(&mut rest);
            let _ = tx.send(());
        });
        let pipe_ended = rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        drop(job);
        std::thread::sleep(std::time::Duration::from_millis(500));
        let running = native::process_running(pid);
        if running {
            let _ = Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .output();
        }
        drop(out);
        Detached {
            bound,
            outlived_the_job: running,
            pipe_ended,
        }
    }

    #[test]
    fn a_detached_daemon_leaves_a_job_that_allows_it_and_outlives_it() {
        assert_eq!(
            detached_in(true),
            Detached {
                bound: false,
                outlived_the_job: true,
                pipe_ended: true
            }
        );
    }

    #[test]
    fn a_detached_daemon_stays_in_a_job_that_forbids_leaving_and_says_so() {
        assert_eq!(
            detached_in(false),
            Detached {
                bound: true,
                outlived_the_job: false,
                pipe_ended: true
            }
        );
    }

    #[test]
    fn a_stop_event_another_process_made_first_is_not_listened_to() {
        let name = stop_event_name(u32::MAX);
        let (_first, existed) = native::create_event(&name).unwrap();
        assert!(!existed);
        let (_second, existed) = native::create_event(&name).unwrap();
        assert!(existed);
    }
}
