//! SIGINT and SIGTERM handling: pass SIGINT on to the current foreground
//! child and to the daemon, SIGTERM to a background filegen, then exit 130.
//!
//! On Windows the same, with console events: on Ctrl-C, Ctrl-Break or the
//! console closing, the harness sends Ctrl-Break to each child (each leads
//! a process group of its own, which Ctrl-C does not reach), waits up to
//! [`STOP_WAIT`] for them to exit, and exits 130. It waits, where Unix
//! leaves the children to finish alone, because the children are in a job
//! that ends with the harness. A second event exits at once.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, OnceLock};

#[cfg(unix)]
use nix::sys::signal::{
    pthread_sigmask, sigaction, SaFlags, SigAction, SigHandler, SigSet, SigmaskHow, Signal,
};

/// Set once a stop has begun (Windows): threads that see a child exit
/// meanwhile wait for the handler to end the process
/// ([`hold_if_stopping`]), so the harness neither reports that exit as a
/// failure nor exits before the other children have stopped.
static STOPPING: AtomicBool = AtomicBool::new(false);

/// The process-wide daemon pid slot: 0 while no daemon is running.
static DAEMON_PID: OnceLock<Arc<AtomicI32>> = OnceLock::new();

/// The process-wide foreground child slot: the pid of the child that
/// `process::status` or `process::output` is waiting for, 0 while none is.
static CHILD_PID: AtomicI32 = AtomicI32::new(0);

/// The background child slot: the pid of a filegen running alongside a
/// sync (see `filegen::spawn`), 0 while none is.
static BACKGROUND_PID: AtomicI32 = AtomicI32::new(0);

/// The foreground child slot the handler reads (see `process::status`).
pub fn child_slot() -> &'static AtomicI32 {
    &CHILD_PID
}

/// The background child slot the handler reads; it sends that child
/// SIGTERM, which filegen takes as "finish the step, save, exit".
pub fn background_slot() -> &'static AtomicI32 {
    &BACKGROUND_PID
}

#[cfg(unix)]
extern "C" fn handler(_sig: libc::c_int) {
    // Only atomic loads (`OnceLock::get` once initialised), `kill` and
    // `_exit`: all async-signal-safe.
    let child = CHILD_PID.load(Ordering::SeqCst);
    if child != 0 {
        // SAFETY: `kill` takes two integers and touches no memory of ours,
        // and POSIX lists it as safe to call from a signal handler.
        unsafe { libc::kill(child, libc::SIGINT) };
    }
    let background = BACKGROUND_PID.load(Ordering::SeqCst);
    if background != 0 {
        // SAFETY: as for the child above.
        unsafe { libc::kill(background, libc::SIGTERM) };
    }
    if let Some(slot) = DAEMON_PID.get() {
        let pid = slot.load(Ordering::SeqCst);
        if pid != 0 {
            // SAFETY: as for the child above.
            unsafe { libc::kill(pid, libc::SIGINT) };
        }
    }
    // SAFETY: `_exit` is safe to call from a signal handler: it ends the
    // process without running destructors or atexit hooks, so no Rust
    // state the interrupted thread was in the middle of is touched.
    unsafe { libc::_exit(130) };
}

/// Installs the SIGINT and SIGTERM handlers and returns the daemon pid
/// slot they read. The handler sends SIGINT to the foreground child (see
/// `child_slot`) and to the pid in the daemon slot, each if non-zero, then
/// exits the process with status 130. `run` stores the
/// pid once the daemon is up and clears it after stopping the daemon.
pub fn install() -> Arc<AtomicI32> {
    let slot = DAEMON_PID.get_or_init(|| Arc::new(AtomicI32::new(0)));
    slot.store(0, Ordering::SeqCst);
    #[cfg(unix)]
    install_handlers();
    #[cfg(windows)]
    crate::sys::on_console_event(on_console_event).expect("installing the console event handler");
    Arc::clone(slot)
}

/// How long the Windows handler waits for the children to stop before it
/// exits, which ends the ones still running.
#[cfg(windows)]
pub const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The Windows handler, on a thread of its own: Ctrl-Break to each child,
/// a wait for them, then exit 130; at once on a second event.
#[cfg(windows)]
fn on_console_event() {
    if STOPPING.swap(true, Ordering::SeqCst) {
        std::process::exit(130);
    }
    // Wait out a spawn in progress, so its pid is in its slot; never
    // released, so no child starts after this.
    let _gate = gate::lock();
    let pids: Vec<u32> = [
        CHILD_PID.load(Ordering::SeqCst),
        BACKGROUND_PID.load(Ordering::SeqCst),
        DAEMON_PID.get().map_or(0, |s| s.load(Ordering::SeqCst)),
    ]
    .into_iter()
    .filter(|&p| p != 0)
    .map(|p| p as u32)
    .collect();
    if !pids.is_empty() {
        eprintln!(
            "stopping: waiting up to {} s for the children to stop; press Ctrl-C again to stop at once",
            STOP_WAIT.as_secs()
        );
    }
    for &pid in &pids {
        let _ = crate::sys::interrupt(pid);
    }
    crate::sys::wait_for_exit(&pids, STOP_WAIT);
    std::process::exit(130);
}

/// Waits for the process to end if a stop has begun (only on Windows,
/// where the handler runs beside the other threads): a thread that sees a
/// child exit during a stop must not take it for a failure, nor return
/// and end the process before the handler is done. Returns at once
/// otherwise.
pub fn hold_if_stopping() {
    while STOPPING.load(Ordering::SeqCst) {
        std::thread::park();
    }
}

#[cfg(unix)]
fn install_handlers() {
    let action = SigAction::new(
        SigHandler::Handler(handler),
        SaFlags::empty(),
        SigSet::empty(),
    );
    for sig in [Signal::SIGINT, Signal::SIGTERM] {
        // SAFETY: nix marks sigaction unsafe because the handler runs at
        // any point in any thread. `handler` only loads atomics (and
        // `DAEMON_PID`, set above before the handler can run, is read with
        // `OnceLock::get`, an atomic load), and calls `kill` and `_exit`,
        // which are safe in a signal handler. It takes no lock and does not
        // allocate.
        unsafe { sigaction(sig, &action) }.expect("installing a signal handler");
    }
}

#[cfg(unix)]
fn handled() -> SigSet {
    let mut set = SigSet::empty();
    set.add(Signal::SIGINT);
    set.add(Signal::SIGTERM);
    set
}

/// SIGINT and SIGTERM blocked on the calling thread until dropped; a signal
/// that arrives meanwhile stays pending and is delivered on drop. Threads
/// spawned meanwhile inherit the block. Child processes would too (std
/// passes the mask on), but `process::spawn`'s `pre_exec` unblocks both
/// signals in every child.
///
/// On Windows the handler runs on a thread of its own, so the guard is a
/// lock the handler takes before it reads the slots: it waits until the
/// guard drops. A thread may nest guards.
#[must_use]
pub struct Blocked {
    #[cfg(unix)]
    old: SigSet,
    #[cfg(windows)]
    _held: gate::Held,
}

/// Blocks SIGINT and SIGTERM on the calling thread until the guard drops.
/// `run` holds it from before the daemon is spawned until the daemon's pid
/// is in the slot, so the handler never misses a daemon that exists;
/// `process::status` and `process::output` do the same for their child.
#[cfg(unix)]
pub fn block() -> Blocked {
    let mut old = SigSet::empty();
    pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&handled()), Some(&mut old))
        .expect("blocking SIGINT and SIGTERM");
    Blocked { old }
}

/// Holds the console event handler off until the guard drops.
#[cfg(windows)]
pub fn block() -> Blocked {
    Blocked {
        _held: gate::Held::new(),
    }
}

/// The lock between `block` and the Windows handler. Re-entrant on one
/// thread, so a guard taken inside another does not wait for itself.
#[cfg(windows)]
mod gate {
    use std::cell::{Cell, RefCell};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    static GATE: Mutex<()> = Mutex::new(());

    thread_local! {
        static DEPTH: Cell<u32> = const { Cell::new(0) };
        static GUARD: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) };
    }

    pub fn lock() -> MutexGuard<'static, ()> {
        GATE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One level of a thread's hold on the gate.
    pub struct Held(());

    impl Held {
        pub fn new() -> Held {
            if DEPTH.get() == 0 {
                let g = lock();
                GUARD.with_borrow_mut(|slot| *slot = Some(g));
            }
            DEPTH.set(DEPTH.get() + 1);
            Held(())
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            DEPTH.set(DEPTH.get() - 1);
            if DEPTH.get() == 0 {
                GUARD.with_borrow_mut(|slot| *slot = None);
            }
        }
    }
}

#[cfg(unix)]
impl Drop for Blocked {
    fn drop(&mut self) {
        let _ = pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&self.old), None);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn current_mask() -> SigSet {
        let mut cur = SigSet::empty();
        pthread_sigmask(SigmaskHow::SIG_BLOCK, None, Some(&mut cur)).unwrap();
        cur
    }

    #[test]
    fn block_masks_both_signals_until_dropped() {
        // Each test runs on its own thread, so the mask change stays local.
        let before = current_mask();
        assert!(!before.contains(Signal::SIGINT) && !before.contains(Signal::SIGTERM));
        {
            let _blocked = block();
            let m = current_mask();
            assert!(m.contains(Signal::SIGINT) && m.contains(Signal::SIGTERM));
        }
        let after = current_mask();
        assert!(!after.contains(Signal::SIGINT) && !after.contains(Signal::SIGTERM));
    }
}
