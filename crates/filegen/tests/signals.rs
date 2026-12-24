//! Signal and console event flag behaviour. A test binary of its own:
//! raising signals in the library's test process would interrupt its
//! concurrent runs. One test per system, so nothing else in this process
//! races the handlers.

use std::sync::atomic::Ordering;

use filegen::platform::{self, testutil};

#[cfg(unix)]
#[test]
fn first_signal_wins_install_clears_and_syscalls_restart() {
    use testutil::{SIGINT, SIGTERM};

    let flag = platform::install_interrupt();
    assert_eq!(flag.load(Ordering::SeqCst), 0);

    // SA_RESTART: a step in flight finishes instead of failing with EINTR.
    // This is the only test in this binary, so nothing else in the process
    // races the probe.
    for sig in [SIGINT, SIGTERM] {
        assert!(testutil::interrupt_restarts_syscalls(sig), "{sig}");
    }

    testutil::raise_interrupt(SIGTERM);
    assert_eq!(flag.load(Ordering::SeqCst), SIGTERM);
    testutil::raise_interrupt(SIGTERM);
    assert_eq!(flag.load(Ordering::SeqCst), SIGTERM);
    assert_eq!(platform::interrupt_name(SIGTERM), "SIGTERM");
    // Reinstalling clears the flag; the handler keeps the same flag.
    let again = platform::install_interrupt();
    assert_eq!(flag.load(Ordering::SeqCst), 0);
    testutil::raise_interrupt(SIGINT);
    assert_eq!(again.load(Ordering::SeqCst), SIGINT);
    // A second SIGINT would `_exit(130)`. The binary-level tests
    // `cli_sigint_resumable` and `cli_sigterm_resumable` cover the first
    // signal's orderly shutdown; the immediate exit on a second SIGINT is
    // not exercised (two signals sent back to back can coalesce into one).
}

#[cfg(windows)]
#[test]
fn first_console_event_wins_is_named_and_install_clears() {
    use testutil::{CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT};

    let flag = platform::install_interrupt();
    assert_eq!(flag.load(Ordering::SeqCst), 0);

    testutil::raise_interrupt(CTRL_BREAK_EVENT);
    assert_eq!(flag.load(Ordering::SeqCst), 2);
    assert_eq!(platform::interrupt_name(2), "Ctrl-Break");
    // Reinstalling clears the flag and the event; the handler keeps the
    // same flag.
    let again = platform::install_interrupt();
    assert_eq!(flag.load(Ordering::SeqCst), 0);
    testutil::raise_interrupt(CTRL_C_EVENT);
    assert_eq!(again.load(Ordering::SeqCst), 2);
    assert_eq!(platform::interrupt_name(2), "Ctrl-C");
    platform::install_interrupt();
    testutil::raise_interrupt(CTRL_CLOSE_EVENT);
    assert_eq!(platform::interrupt_name(2), "console closed");
    // A second event would `exit(130)`, ending this test binary: not
    // exercised here.
}
