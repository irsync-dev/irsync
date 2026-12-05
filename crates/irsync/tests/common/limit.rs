//! A time limit for a test that restarts each time the test finishes a
//! step, so a test of six syncs gets 30 s for each sync, not 30 s for all
//! six. A busy CI runner can make one tiny sync over loopback take ten
//! seconds, and a test that only adds up slow syncs is not hung (#501).
//! When the limit hits, the panic names the step under way and what it was
//! doing.
//!
//! The steps are the ones the [`Harness`](super::Harness) helpers mark with
//! [`step`]: setting up a harness and each sync. A test without steps gets
//! 30 s in all, as before.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::time::Instant;

/// How long a test may go without finishing a step.
pub const LIMIT: Duration = Duration::from_secs(30);

struct Progress {
    /// When the clock last restarted: the start of the test or the end of
    /// its last step.
    since: Instant,
    /// Steps finished so far.
    done: usize,
    /// The step under way: what it is, what it is doing, since when.
    current: Option<(String, &'static str, Instant)>,
}

impl Progress {
    fn report(&self) -> String {
        let now = Instant::now();
        match &self.current {
            Some((what, doing, at)) => format!(
                "test timed out: step {} ({what}) has run for {:.1} s and is {doing}; \
                 {} steps finished before it",
                self.done + 1,
                (now - *at).as_secs_f64(),
                self.done,
            ),
            None => format!(
                "test timed out: {:.0} s without a step under way, after {} steps",
                (now - self.since).as_secs_f64(),
                self.done,
            ),
        }
    }
}

tokio::task_local! {
    static PROGRESS: Arc<Mutex<Progress>>;
}

/// The lock, also after a panic elsewhere poisoned it: a step that ends
/// while the test unwinds must not panic again.
fn lock(p: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

/// Awaits `f`, panicking when 30 s pass without a step finishing.
pub async fn within30<F: Future>(f: F) -> F::Output {
    let p = Arc::new(Mutex::new(Progress {
        since: Instant::now(),
        done: 0,
        current: None,
    }));
    let fut = PROGRESS.scope(p.clone(), f);
    tokio::pin!(fut);
    loop {
        let deadline = lock(&p).since + LIMIT;
        tokio::select! {
            out = &mut fut => return out,
            () = tokio::time::sleep_until(deadline) => {
                let report = {
                    let p = lock(&p);
                    (p.since + LIMIT <= Instant::now()).then(|| p.report())
                };
                if let Some(report) = report {
                    panic!("{report}");
                }
            }
        }
    }
}

/// Awaits `f` as one step of the test, named `what`. Outside [`within30`]
/// it only awaits `f`.
pub async fn step<F: Future>(what: String, f: F) -> F::Output {
    let Ok(p) = PROGRESS.try_with(Arc::clone) else {
        return f.await;
    };
    lock(&p).current = Some((what, "starting", Instant::now()));
    let out = f.await;
    let mut g = lock(&p);
    g.done += 1;
    g.current = None;
    g.since = Instant::now();
    out
}

/// Records what the step under way is doing now, for the report.
pub fn doing(what: &'static str) {
    let _ = PROGRESS.try_with(|p| {
        if let Some(c) = &mut lock(p).current {
            c.1 = what;
        }
    });
}
