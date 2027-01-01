//! The process as a whole: its handle window, its timer resolution, its
//! resource usage, the machine's name, and the console events that stop it.

use std::io;

use super::native;
use crate::{OsInfo, Usage};

// ---------------------------------------------------------------------------
// Limits. Windows has no open-file limit to raise: a process can hold far
// more handles than the receiver's window needs. The window is fixed.

/// What [`handle_limit`] reports: the in-flight window is sized from it as
/// on Unix (up to four handles per file in flight, a reserve of 256 for the
/// rest). Enough for the whole window of 4096 files, as on Linux, also with
/// a partial dir.
const HANDLE_WINDOW: u64 = 4 * 4096 + 256;

/// Nothing to raise on Windows: the fixed [`HANDLE_WINDOW`].
pub fn raise_handle_limit() -> io::Result<u64> {
    Ok(HANDLE_WINDOW)
}

/// The fixed [`HANDLE_WINDOW`].
pub fn handle_limit() -> u64 {
    HANDLE_WINDOW
}

// ---------------------------------------------------------------------------
// Timers.

/// Raises the system timer resolution for this process to 1 ms.
///
/// At Windows' default of ~15.6 ms, every tokio sleep lasts a whole tick,
/// however short it asked for. The QUIC library's pacer (`noq-proto`)
/// sleeps about 2 ms between bursts and drops the sending credit of a late
/// wake-up, so a Windows sender ran at a fraction of its rate, and BBR then
/// measured that as the link's speed: about 4 MB/s where Linux reached
/// 30 MB/s (#416). A kludge until the pacer copes with a coarse timer
/// (irsync-dev/noq-perf#1); a refusal is ignored, and leaves the default.
pub fn raise_timer_resolution() {
    let _ = native::time_begin_period(1);
}

// ---------------------------------------------------------------------------
// Process usage.

/// `None`: the `sysinfo` crate irsync uses gives neither the user and
/// kernel CPU times apart nor the peak resident memory on Windows, only
/// their sum and the current memory, so the figures are left out.
pub fn process_usage() -> Option<Usage> {
    None
}

// ---------------------------------------------------------------------------
// The machine's name.

/// This machine's name, from the `COMPUTERNAME` environment variable
/// (an unpaired surrogate replaced).
pub fn host_name() -> io::Result<String> {
    std::env::var_os("COMPUTERNAME")
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| io::Error::other("the COMPUTERNAME environment variable is not set"))
}

// ---------------------------------------------------------------------------
// The operating system's name.

/// What Windows calls itself, from the registry: the product name, the
/// display version (`24H2`) and the build, as `CurrentBuild.UBR`. Anything
/// not found is left empty.
pub fn os_info() -> OsInfo {
    let get = |name: &str| native::current_version_value(name).unwrap_or_default();
    let (build, ubr) = (get("CurrentBuild"), get("UBR"));
    let kernel = if ubr.is_empty() {
        build
    } else {
        format!("{build}.{ubr}")
    };
    OsInfo {
        name: get("ProductName"),
        version: get("DisplayVersion"),
        kernel,
    }
}

// ---------------------------------------------------------------------------
// Console events, through tokio. Each listener is set up once and kept, as
// on Unix: an event that arrives while it is set up is never lost.

/// What ends the wait on an open debug port: Ctrl-C or Ctrl-Break.
pub struct ExitSignals(
    tokio::signal::windows::CtrlC,
    tokio::signal::windows::CtrlBreak,
);

/// Listens for Ctrl-C and Ctrl-Break; `None` when that cannot be set up.
pub fn exit_signals() -> Option<ExitSignals> {
    use tokio::signal::windows::{ctrl_break, ctrl_c};
    Some(ExitSignals(ctrl_c().ok()?, ctrl_break().ok()?))
}

/// Returns on Ctrl-C or Ctrl-Break from `signals`; at once when there are
/// none.
pub async fn wait_for_exit_signal(signals: Option<ExitSignals>) {
    let Some(ExitSignals(mut c, mut brk)) = signals else {
        return;
    };
    tokio::select! {
        _ = c.recv() => {}
        _ = brk.recv() => {}
    }
}

/// Returns when the daemon is told to stop: Ctrl-C, Ctrl-Break, its
/// console closing, or its stop event ([`super::daemonize::send_stop`]). Where Ctrl-Break or the close cannot be listened for,
/// the others alone; at once when Ctrl-C cannot be listened for, as on
/// Unix. The listeners are set up by this call, before the future is first
/// polled, so an event that arrives right after it is not lost. Called
/// inside the runtime.
///
/// In a Windows service, only when the service manager asks it to stop
/// ([`super::service`]): no console event is listened for, since a service
/// gets the log-off event of every user who signs out.
pub fn stop_signal() -> impl std::future::Future<Output = ()> + Send + 'static {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};
    let service = super::service::stop_requested();
    let console = service.is_none().then(|| {
        (
            ctrl_c(),
            ctrl_break().ok(),
            ctrl_close().ok(),
            super::daemonize::stop_requests(),
        )
    });
    async move {
        if let Some(mut stop) = service {
            // The sender lives as long as the process.
            let _ = stop.wait_for(|stop| *stop).await;
            return;
        }
        let Some((c, brk, close, request)) = console else {
            return;
        };
        let Ok(mut c) = c else { return };
        let brk = async {
            match brk {
                Some(mut s) => {
                    s.recv().await;
                }
                None => std::future::pending().await,
            }
        };
        let close = async {
            match close {
                Some(mut s) => {
                    s.recv().await;
                }
                None => std::future::pending().await,
            }
        };
        let request = async {
            match request {
                Some(mut r) => {
                    // The sender lives as long as the process.
                    let _ = r.wait_for(|stop| *stop).await;
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = c.recv() => {}
            () = brk => {}
            () = close => {}
            () = request => {}
        }
    }
}

/// Never returns and never calls `f`: Windows has no signal to re-read the
/// settings; the daemon is restarted instead. It waits without polling.
pub async fn on_each_reload_signal(f: impl FnMut()) {
    drop(f);
    std::future::pending::<()>().await
}
