//! How full the UDP receive buffers are while a session runs (ADR-0058).
//!
//! One thread per process samples them, for every [`UdpWatch`] there is: a
//! thread rather than a task, so that the figures keep coming when the
//! runtime is too busy to empty the sockets, and real time passes in tests
//! on tokio's paused clock.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::udp_buffers::{BufferProbe, ProbeOs};
use crate::platform::{udp_full_drops, udp_socket_use, UdpSocketUse};

/// How often the buffers are sampled.
const INTERVAL: Duration = Duration::from_millis(100);

/// From this share on, a buffer counts as nearly full: a rise of the
/// machine's drop counter is then this side's own (ADR-0077). A buffer
/// that drops packets is emptied all the while, so a sample rarely finds
/// it at 100%.
///
/// Measured on a Mac and on FreeBSD 14 (#1385, the platform crate's
/// `measure_the_nearly_full_threshold`): a reader that stays too slow, or
/// stalls for 80 ms, has all its drops counted up to 60, and loses some
/// from 75 on. A burst the reader empties within one interval is mostly
/// missed at any value, even 1. One that takes a few intervals to empty
/// is counted more fully at 20 than at 50, at the price of taking in
/// more of other programs' drops; either value counts some of it.
const NEARLY_FULL: u8 = 50;

/// How full a side's UDP receive buffer is. With several sockets (IPv4 and
/// IPv6), the fullest one counts, and the drops of all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UdpUse {
    /// The buffer's size, in bytes.
    pub size: u64,
    /// How full it is now, 0 to 100.
    pub percent: u8,
    /// The fullest it was since the watch began, 0 to 100.
    pub peak: u8,
    /// Packets the kernel dropped because it was full, since the watch
    /// began; `None` where the system does not count them.
    pub dropped: Option<u64>,
}

impl UdpUse {
    /// As `Heartbeat.udp` carries it.
    pub fn to_wire(self) -> irsync_proto::v1::UdpBufferUse {
        irsync_proto::v1::UdpBufferUse {
            size: self.size,
            percent: self.percent.into(),
            peak: self.peak.into(),
            dropped: self.dropped,
        }
    }

    /// What a peer sent; a share above 100 counts as 100.
    pub fn from_wire(w: &irsync_proto::v1::UdpBufferUse) -> UdpUse {
        let share = |n: u32| n.min(100) as u8;
        UdpUse {
            size: w.size,
            percent: share(w.percent),
            peak: share(w.peak),
            dropped: w.dropped,
        }
    }
}

/// Turns samples into what one watch reports: its peak, and the drops
/// since its first sample.
struct Tally {
    probe: BufferProbe,
    peak: u8,
    dropped: u64,
    /// The drop count each socket had at the last sample.
    seen: HashMap<u64, u64>,
    /// The machine's drop counter at the last sample, where no socket
    /// counts its own.
    machine: Option<u64>,
    /// How full the buffer was at the last sample.
    was: u8,
    started: bool,
}

impl Tally {
    fn new(probe: BufferProbe) -> Tally {
        Tally {
            probe,
            peak: 0,
            dropped: 0,
            seen: HashMap::new(),
            machine: None,
            was: 0,
            started: false,
        }
    }

    /// `None` when no socket was found. `machine` is the drop counter of
    /// the whole machine, where it has one and no socket counts its own.
    fn add<'a>(
        &mut self,
        sockets: impl Iterator<Item = &'a UdpSocketUse>,
        machine: Option<u64>,
    ) -> Option<UdpUse> {
        // Linux counts its bookkeeping in the queue, and doubles the limit
        // to make room for it.
        let granted = match self.probe.os {
            ProbeOs::Linux => self.probe.recv.saturating_mul(2),
            _ => self.probe.recv,
        };
        let (mut found, mut size, mut percent, mut counted) = (false, self.probe.recv, 0, false);
        for s in sockets {
            found = true;
            if let Some(limit) = s.limit {
                size = limit;
            }
            let limit = u128::from(s.limit.unwrap_or(granted).max(1));
            // To the nearest percent: a full buffer is a few bytes short.
            let share = (u128::from(s.queued) * 100 + limit / 2) / limit;
            percent = percent.max(share.min(100) as u8);
            if let Some(drops) = s.drops {
                counted = true;
                // A socket that was there at the start has drops from
                // before; one made since counts from zero.
                let before = self.seen.insert(s.id, drops);
                let before = before.unwrap_or(if self.started { 0 } else { drops });
                self.dropped += drops.saturating_sub(before);
            }
        }
        if !found {
            return None;
        }
        if let (false, Some(now)) = (counted, machine) {
            counted = true;
            // Every program's drops are in it: they are this side's only
            // when its own buffer was nearly full around then. A counter
            // that went back has wrapped, and counts from there.
            let rise = now.saturating_sub(self.machine.unwrap_or(now));
            if percent.max(self.was) >= NEARLY_FULL {
                self.dropped += rise;
            }
            self.machine = Some(now);
        }
        self.was = percent;
        #[cfg(feature = "test-hooks")]
        let (counted, forced) = match test_drops() {
            Some(forced) => (forced.is_some(), forced),
            None => (counted, None),
        };
        #[cfg(feature = "test-hooks")]
        if let Some(n) = forced {
            self.dropped = n;
        }
        self.started = true;
        self.peak = self.peak.max(percent);
        Some(UdpUse {
            size,
            percent,
            peak: self.peak,
            dropped: counted.then_some(self.dropped),
        })
    }
}

/// `IRSYNC_TEST_UDP_DROPS`: the drops every watch of this process reports,
/// or `none` for a system that counts none. The outer `None`: not set.
#[cfg(feature = "test-hooks")]
fn test_drops() -> Option<Option<u64>> {
    static DROPS: std::sync::OnceLock<Option<Option<u64>>> = std::sync::OnceLock::new();
    *DROPS.get_or_init(|| {
        let v = std::env::var("IRSYNC_TEST_UDP_DROPS").ok()?;
        Some(v.trim().parse().ok())
    })
}

/// Called with each new figure.
type OnChange = Box<dyn Fn(UdpUse) + Send>;

struct Watched {
    id: u64,
    addrs: Vec<SocketAddr>,
    tally: Tally,
    last: Arc<Mutex<Option<UdpUse>>>,
    on_change: Option<OnChange>,
}

impl Watched {
    fn sample(&mut self, sockets: &[UdpSocketUse], machine: Option<u64>) {
        let same = |a: &SocketAddr, b: &SocketAddr| a.ip() == b.ip() && a.port() == b.port();
        let addrs = &self.addrs;
        let mine = sockets
            .iter()
            .filter(|s| addrs.iter().any(|a| same(a, &s.addr)));
        // With no socket (closed, or being bound again), nothing waits.
        let now = self
            .tally
            .add(mine, machine)
            .or(lock(&self.last).map(|u| UdpUse { percent: 0, ..u }));
        let was = std::mem::replace(&mut *lock(&self.last), now);
        if let (Some(f), Some(now)) = (&self.on_change, now.filter(|n| Some(*n) != was)) {
            f(now);
        }
    }
}

struct Watches {
    next_id: u64,
    list: Vec<Watched>,
    /// The sampling thread is there.
    running: bool,
}

static WATCHES: Mutex<Watches> = Mutex::new(Watches {
    next_id: 0,
    list: Vec::new(),
    running: false,
});

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Samples until no watch is left.
fn run() {
    loop {
        std::thread::sleep(INTERVAL);
        let (addrs, upto): (Vec<SocketAddr>, u64) = {
            let mut w = lock(&WATCHES);
            if w.list.is_empty() {
                w.running = false;
                return;
            }
            let addrs = w.list.iter().flat_map(|w| w.addrs.clone()).collect();
            (addrs, w.next_id)
        };
        // Read without the lock: starting or ending a session never waits
        // for the kernel's report.
        let Some(sockets) = udp_socket_use(&addrs) else {
            continue;
        };
        // After the sockets: a drop it counts was of a buffer already full.
        let machine = udp_full_drops();
        // A watch that started meanwhile has a newer sample of its own, and
        // its sockets may not be in this one.
        for w in lock(&WATCHES).list.iter_mut().filter(|w| w.id < upto) {
            w.sample(&sockets, machine);
        }
    }
}

/// Watches the receive buffers of the sockets bound to some addresses,
/// until dropped.
pub struct UdpWatch {
    id: u64,
    last: Arc<Mutex<Option<UdpUse>>>,
}

impl UdpWatch {
    /// Starts watching the sockets bound to `addrs`, whose size `probe`
    /// tells; `on_change` gets each new figure, on the sampling thread,
    /// and must not block. `None` where the system does not report them,
    /// and when there is no such socket (an in-memory network in tests).
    pub fn start(
        addrs: Vec<SocketAddr>,
        probe: BufferProbe,
        on_change: Option<OnChange>,
    ) -> Option<UdpWatch> {
        if addrs.is_empty() {
            return None;
        }
        // The first sample is taken here: drops count from now.
        let sockets = udp_socket_use(&addrs).filter(|s| !s.is_empty())?;
        let machine = udp_full_drops();
        let last = Arc::default();
        let mut w = lock(&WATCHES);
        if !w.running {
            let thread = std::thread::Builder::new().name("udp-watch".into());
            if let Err(e) = thread.spawn(run) {
                tracing::debug!("UDP buffer use: no thread: {e}");
                return None;
            }
            w.running = true;
        }
        let id = w.next_id;
        w.next_id += 1;
        let mut watched = Watched {
            id,
            addrs,
            tally: Tally::new(probe),
            last: Arc::clone(&last),
            on_change,
        };
        watched.sample(&sockets, machine);
        w.list.push(watched);
        Some(UdpWatch { id, last })
    }

    /// The last sample.
    pub fn current(&self) -> Option<UdpUse> {
        *lock(&self.last)
    }
}

impl Drop for UdpWatch {
    /// No `on_change` call is running or follows once this returns.
    fn drop(&mut self) {
        lock(&WATCHES).list.retain(|w| w.id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    fn probe(os: ProbeOs) -> BufferProbe {
        BufferProbe {
            recv: 7 * MIB,
            send: 7 * MIB,
            os,
        }
    }

    fn socket(id: u64, queued: u64, drops: Option<u64>) -> UdpSocketUse {
        UdpSocketUse {
            addr: "0.0.0.0:4242".parse().unwrap(),
            id,
            queued,
            limit: None,
            drops,
        }
    }

    #[test]
    fn the_fullest_socket_counts_and_the_peak_stays() {
        let mut t = Tally::new(probe(ProbeOs::Linux));
        // 7 MiB granted is 14 MiB of the kernel's accounting.
        let full = [
            socket(1, 7 * MIB, Some(0)),
            socket(2, 14 * MIB - 2048, Some(0)),
        ];
        let u = t.add(full.iter(), None).unwrap();
        assert_eq!((u.size, u.percent, u.peak), (7 * MIB, 100, 100));
        let u = t.add([socket(1, 7 * MIB, Some(0))].iter(), None).unwrap();
        assert_eq!((u.percent, u.peak), (50, 100));
        assert_eq!(t.add([].iter(), None), None);
    }

    #[test]
    fn drops_count_from_the_first_sample_and_over_a_new_socket() {
        let mut t = Tally::new(probe(ProbeOs::Linux));
        let mut dropped = |id, drops| {
            let s = [socket(id, 0, Some(drops))];
            // A socket that counts its own drops leaves the machine's alone.
            t.add(s.iter(), Some(drops * 1000)).unwrap().dropped
        };
        assert_eq!(dropped(1, 500), Some(0));
        assert_eq!(dropped(1, 520), Some(20));
        // Bound again after a network change.
        assert_eq!(dropped(2, 3), Some(23));
        assert_eq!(dropped(2, 4), Some(24));
    }

    #[test]
    fn a_socket_that_tells_its_limit_is_measured_by_it() {
        let mut t = Tally::new(probe(ProbeOs::MacOs));
        let s = UdpSocketUse {
            limit: Some(MIB),
            ..socket(1, MIB / 4, None)
        };
        let u = t.add([s].iter(), None).unwrap();
        assert_eq!((u.size, u.percent, u.dropped), (MIB, 25, None));
    }

    /// Where only the machine counts drops, a rise is this side's own when
    /// its buffer was nearly full at this sample or the one before.
    #[test]
    fn the_machines_drops_count_only_beside_a_nearly_full_buffer() {
        let mut t = Tally::new(probe(ProbeOs::MacOs));
        let mut dropped = |percent: u64, machine: u64| {
            let s = UdpSocketUse {
                limit: Some(MIB),
                ..socket(1, MIB * percent / 100, None)
            };
            t.add([s].iter(), Some(machine)).unwrap().dropped
        };
        // What the machine dropped before the watch began is not counted.
        assert_eq!(dropped(10, 9000), Some(0));
        // Another program's: this buffer is all but empty, now and before.
        assert_eq!(dropped(3, 9040), Some(0));
        assert_eq!(dropped(49, 9050), Some(0));
        assert_eq!(dropped(50, 9057), Some(7));
        // Emptied since, but full a sample ago.
        assert_eq!(dropped(0, 9060), Some(10));
        assert_eq!(dropped(0, 9100), Some(10));
        // A counter of 32 bits that wrapped counts on from there.
        assert_eq!(dropped(100, 5), Some(10));
        assert_eq!(dropped(100, 8), Some(13));
    }

    #[test]
    fn the_wire_form_round_trips_and_clamps() {
        let u = UdpUse {
            size: 7 * MIB,
            percent: 12,
            peak: 96,
            dropped: Some(0),
        };
        assert_eq!(UdpUse::from_wire(&u.to_wire()), u);
        let w = irsync_proto::v1::UdpBufferUse {
            percent: 4_000_000,
            peak: 300,
            ..u.to_wire()
        };
        let got = UdpUse::from_wire(&w);
        assert_eq!((got.percent, got.peak), (100, 100));
    }

    /// The real thread on a real socket: it sees the buffer fill up, and
    /// says nothing once the watch is dropped.
    #[test]
    fn a_watch_sees_a_socket_fill_up() {
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = sock.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let small = BufferProbe {
            recv: 4096,
            ..probe(ProbeOs::CURRENT.unwrap_or(ProbeOs::OtherUnix))
        };
        let on_change: OnChange = Box::new(move |u| tx.send(u).unwrap());
        let Some(watch) = UdpWatch::start(vec![addr], small, Some(on_change)) else {
            assert!(udp_socket_use(&[addr]).is_none(), "it can be watched here");
            return;
        };
        assert_eq!(rx.recv().unwrap().percent, 0);
        let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        for _ in 0..20_000 {
            let _ = sender.send_to(&[7; 1200], addr);
        }
        let full = std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(10)).ok())
            .find(|u| u.percent >= 90)
            .expect("a full buffer is seen");
        assert_eq!(full.peak, full.percent);
        assert!(watch.current().is_some());
        drop(watch);
        // The callback is gone, and with it the channel's other end.
        assert!(rx.iter().count() < 100);
    }
}
