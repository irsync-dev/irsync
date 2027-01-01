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
use std::process::Command;
use std::sync::OnceLock;

use anyhow::{anyhow, Context};
use tokio::sync::watch;

use super::native;

/// Whether [`send_reload`] can tell a daemon to re-read its settings. Not
/// here: the daemon is stopped and started again instead.
pub const RELOAD: bool = false;

/// How long a daemon started in the background runs, as setup says it:
/// the system ends every process of a session when its user signs out.
pub const BACKGROUND_UNTIL: &str = "until you sign out";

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
///
/// Also makes this process's own standard handles not inheritable. Windows
/// gives a child every inheritable handle of its parent, not only those
/// `cmd` names, so a daemon would hold open the pipes of whatever started
/// this process (an ssh session, a test), which then waits for their end
/// as long as the daemon runs. A child that is to inherit one still gets
/// it: the standard library hands on a copy.
pub fn new_session(cmd: &mut Command) {
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    native::std_handles_not_inherited();
    cmd.creation_flags(CREATE_NO_WINDOW);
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

    #[test]
    fn a_stop_event_another_process_made_first_is_not_listened_to() {
        let name = stop_event_name(u32::MAX);
        let (_first, existed) = native::create_event(&name).unwrap();
        assert!(!existed);
        let (_second, existed) = native::create_event(&name).unwrap();
        assert!(existed);
    }
}
