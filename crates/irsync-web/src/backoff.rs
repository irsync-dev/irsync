//! Failed logins slow down: each failure from an address doubles the
//! wait before its next try counts, as for invites (ADR-0059).

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// The longest wait after failures.
pub const MAX_WAIT: Duration = Duration::from_secs(3600);

/// The most addresses remembered; past it the oldest go.
const MAX_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, Copy)]
struct Failures {
    count: u32,
    until: Instant,
}

/// Failures by address. After `n` failures the next try counts only once
/// `2^(n-1)` seconds have passed, up to [`MAX_WAIT`].
#[derive(Debug, Default)]
pub struct Backoff {
    addrs: HashMap<IpAddr, Failures>,
}

impl Backoff {
    /// How long `addr` must still wait, if at all.
    pub fn wait(&self, addr: IpAddr, now: Instant) -> Option<Duration> {
        self.addrs
            .get(&addr)
            .filter(|f| now < f.until)
            .map(|f| f.until - now)
    }

    /// Counts a failure from `addr`.
    pub fn failed(&mut self, addr: IpAddr, now: Instant) {
        if self.addrs.len() >= MAX_ENTRIES && !self.addrs.contains_key(&addr) {
            self.addrs.retain(|_, f| now < f.until);
            if self.addrs.len() >= MAX_ENTRIES {
                if let Some(oldest) = self
                    .addrs
                    .iter()
                    .min_by_key(|(_, f)| f.until)
                    .map(|(k, _)| *k)
                {
                    self.addrs.remove(&oldest);
                }
            }
        }
        let f = self.addrs.entry(addr).or_insert(Failures {
            count: 0,
            until: now,
        });
        f.count = f.count.saturating_add(1);
        f.until = now + Duration::from_secs(1u64 << (f.count - 1).min(12)).min(MAX_WAIT);
    }

    /// Forgets the failures of `addr`, after it got in.
    pub fn succeeded(&mut self, addr: IpAddr) {
        self.addrs.remove(&addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_failure_doubles_the_wait() {
        let mut b = Backoff::default();
        let a: IpAddr = "192.0.2.1".parse().unwrap();
        let other: IpAddr = "192.0.2.2".parse().unwrap();
        let t = Instant::now();
        assert_eq!(b.wait(a, t), None);
        b.failed(a, t);
        assert_eq!(b.wait(a, t), Some(Duration::from_secs(1)));
        assert_eq!(b.wait(other, t), None);
        b.failed(a, t);
        assert_eq!(b.wait(a, t), Some(Duration::from_secs(2)));
        b.failed(a, t);
        assert_eq!(b.wait(a, t), Some(Duration::from_secs(4)));
        assert_eq!(b.wait(a, t + Duration::from_secs(4)), None);
        for _ in 0..40 {
            b.failed(a, t);
        }
        assert_eq!(b.wait(a, t), Some(MAX_WAIT));
        b.succeeded(a);
        assert_eq!(b.wait(a, t), None);
    }
}
