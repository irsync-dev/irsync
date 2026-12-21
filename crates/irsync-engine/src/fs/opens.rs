//! How many files and directories this process opens at once below a
//! root: the `concurrent_opens` setting (ADR-0024, decision 18).
//!
//! On macOS each open takes locks the whole process shares. A push runs
//! hundreds of opens at once on tokio's blocking threads, and the kernel
//! then spends more time waiting for those locks than opening files:
//! about 60 s of a 25 s push of 37,625 files (#1051). Letting only a few
//! through at a time cuts that to about 20 s and does not slow the push.
//! Linux has no such cost, and its default is no limit.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

/// The limit when the config sets none: `0` is no limit.
pub fn default_concurrent_opens() -> u32 {
    crate::platform::default_concurrent_opens()
}

/// A counting gate: at most `limit` holders at once, none when the limit
/// is 0. The limit can change while it is in use.
pub(crate) struct Gate {
    limit: AtomicUsize,
    held: Mutex<usize>,
    freed: Condvar,
}

impl Gate {
    pub(crate) const fn new(limit: usize) -> Gate {
        Gate {
            limit: AtomicUsize::new(limit),
            held: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    pub(crate) fn set_limit(&self, limit: usize) {
        self.limit.store(limit, Ordering::Relaxed);
        // Under the lock, so a waiter between its check and its wait sees it.
        let _held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        self.freed.notify_all();
    }

    /// Waits for a place; it is given back when the guard drops.
    pub(crate) fn enter(&self) -> Option<Held<'_>> {
        if self.limit.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let limit = self.limit.load(Ordering::Relaxed);
            if limit == 0 || *held < limit {
                break;
            }
            held = self.freed.wait(held).unwrap_or_else(|e| e.into_inner());
        }
        *held += 1;
        Some(Held(self))
    }
}

/// A place in a [`Gate`].
pub(crate) struct Held<'a>(&'a Gate);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut held = self.0.held.lock().unwrap_or_else(|e| e.into_inner());
        *held -= 1;
        self.0.freed.notify_one();
    }
}

/// The gate of this process, at the platform's default until
/// [`set_concurrent_opens`].
static OPENS: Gate = Gate::new(usize::MAX);

fn gate() -> &'static Gate {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        OPENS
            .limit
            .store(default_concurrent_opens() as usize, Ordering::Relaxed)
    });
    &OPENS
}

/// Sets how many opens below a root may run at once in this process; 0:
/// no limit. A client sets it from the config before a sync, the daemon
/// at start and on every reload.
pub fn set_concurrent_opens(n: u32) {
    gate().set_limit(n as usize);
}

/// Waits for a place for one open below a root.
pub(crate) fn enter() -> Option<Held<'static>> {
    gate().enter()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    /// Never more holders than the limit, however many threads ask.
    #[test]
    fn holds_at_most_the_limit() {
        let gate = Arc::new(Gate::new(2));
        let now = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..16)
            .map(|_| {
                let (gate, now, most) = (gate.clone(), now.clone(), most.clone());
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        let _held = gate.enter();
                        let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(n, Ordering::SeqCst);
                        std::thread::yield_now();
                        now.fetch_sub(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert!(most.load(Ordering::SeqCst) <= 2);
    }

    /// A limit of 0 lets everyone through, and raising the limit wakes
    /// those waiting.
    #[test]
    fn zero_is_no_limit_and_a_change_wakes_waiters() {
        let gate = Arc::new(Gate::new(0));
        assert!(gate.enter().is_none());
        gate.set_limit(1);
        let first = gate.enter();
        assert!(first.is_some());
        let waiter = {
            let gate = gate.clone();
            std::thread::spawn(move || drop(gate.enter()))
        };
        std::thread::sleep(Duration::from_millis(50));
        assert!(!waiter.is_finished());
        gate.set_limit(0);
        waiter.join().unwrap();
        drop(first);
    }
}
