//! What a session did so far, over every connection, for the metrics that
//! count each entry once however many connections dealt with it: the
//! entries listed, the files skipped, the entries created (#1203) and the
//! files transferred (#1267).
//!
//! The receiver keeps the counts as they grow ([`LiveCounts`] in
//! [`Busy`](super::Busy)) and tells the sender in its heartbeats. When a
//! connection ends, finished or failed, each side adds to its metrics what
//! goes beyond what earlier connections counted, and stores the new mark
//! with the session (`SessionProgress.counted`).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use irsync_proto::v1::{file_entry::Kind, FileEntry, SessionCounts};

use crate::scan::ListStats;

const REG: usize = 0;
const DIR: usize = 1;
const LINK: usize = 2;
const SPECIAL: usize = 3;
const SKIPPED: usize = 4;
const CREATED: usize = 5;
const TRANSFERRED: usize = 6;
const FIELDS: usize = 7;

/// A session's counts at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts([u64; FIELDS]);

impl Counts {
    /// The counts of a session whose listing held `listed`.
    pub fn new(listed: &ListStats, skipped: u64, created: u64) -> Counts {
        Counts([
            listed.reg,
            listed.dir,
            listed.link,
            listed.special,
            skipped,
            created,
            0,
        ])
    }

    /// These counts with `n` files transferred.
    pub fn with_transferred(mut self, n: u64) -> Counts {
        self.0[TRANSFERRED] = n;
        self
    }

    /// Source entries listed, by kind: regular, directory, symlink, special.
    pub fn listed(&self) -> [u64; 4] {
        [self.0[REG], self.0[DIR], self.0[LINK], self.0[SPECIAL]]
    }

    /// Regular files found up to date.
    pub fn skipped(&self) -> u64 {
        self.0[SKIPPED]
    }

    /// Entries created new at the destination.
    pub fn created(&self) -> u64 {
        self.0[CREATED]
    }

    /// Regular files transferred and placed, without those left in place.
    pub fn transferred(&self) -> u64 {
        self.0[TRANSFERRED]
    }

    /// Each count the larger of the two.
    pub fn max(self, o: Counts) -> Counts {
        Counts(std::array::from_fn(|i| self.0[i].max(o.0[i])))
    }

    /// What each count has beyond `o`'s, or 0.
    pub fn beyond(self, o: Counts) -> Counts {
        Counts(std::array::from_fn(|i| self.0[i].saturating_sub(o.0[i])))
    }

    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|&n| n == 0)
    }

    pub fn to_wire(self) -> SessionCounts {
        SessionCounts {
            listed: Some(irsync_proto::v1::ListTotals {
                reg: self.0[REG],
                dir: self.0[DIR],
                link: self.0[LINK],
                special: self.0[SPECIAL],
                ..Default::default()
            }),
            skipped: self.0[SKIPPED],
            created: self.0[CREATED],
            transferred: self.0[TRANSFERRED],
        }
    }

    pub fn from_wire(c: &SessionCounts) -> Counts {
        let l = c.listed.unwrap_or_default();
        Counts([
            l.reg,
            l.dir,
            l.link,
            l.special,
            c.skipped,
            c.created,
            c.transferred,
        ])
    }
}

/// The counts as they grow, shared between the tasks that grow them.
#[derive(Debug, Default)]
pub(crate) struct LiveCounts([AtomicU64; FIELDS]);

impl LiveCounts {
    /// A source entry listed, counted by kind as `ListStats::count` does.
    pub fn list(&self, e: &FileEntry) {
        let i = match e.kind() {
            Kind::Regular | Kind::Hardlink => REG,
            Kind::Directory => DIR,
            Kind::Symlink => LINK,
            _ => SPECIAL,
        };
        self.0[i].fetch_add(1, Relaxed);
    }

    /// A regular file found up to date.
    pub fn skip(&self) {
        self.0[SKIPPED].fetch_add(1, Relaxed);
    }

    /// The session has created `n` entries so far.
    pub fn created(&self, n: u64) {
        self.0[CREATED].fetch_max(n, Relaxed);
    }

    /// The session has transferred `n` files so far.
    pub fn transferred(&self, n: u64) {
        self.0[TRANSFERRED].fetch_max(n, Relaxed);
    }

    /// Raises each count to `c`'s where that is larger.
    pub fn raise(&self, c: &Counts) {
        for (a, &n) in self.0.iter().zip(&c.0) {
            a.fetch_max(n, Relaxed);
        }
    }

    pub fn get(&self) -> Counts {
        Counts(std::array::from_fn(|i| self.0[i].load(Relaxed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: Kind) -> FileEntry {
        let mut e = FileEntry::default();
        e.set_kind(kind);
        e
    }

    /// Listed entries are counted by kind as `ListStats` counts them.
    #[test]
    fn counts_entries_as_the_listing_does() {
        let live = LiveCounts::default();
        let mut stats = ListStats::default();
        for k in [
            Kind::Regular,
            Kind::Hardlink,
            Kind::Directory,
            Kind::Symlink,
            Kind::Fifo,
        ] {
            live.list(&entry(k));
            stats.count(&entry(k));
        }
        live.skip();
        live.created(4);
        live.created(2);
        live.transferred(3);
        assert_eq!(live.get(), Counts::new(&stats, 1, 4).with_transferred(3));
        assert_eq!(live.get().listed(), [2, 1, 1, 1]);
    }

    /// A later connection adds only what goes beyond the mark, and the
    /// mark never goes back.
    #[test]
    fn adds_only_what_goes_beyond_the_mark() {
        let l = |reg| ListStats {
            reg,
            ..ListStats::default()
        };
        let mark = Counts::new(&l(600), 300, 50);
        let now = Counts::new(&l(1000), 200, 80).with_transferred(9);
        assert_eq!(
            now.beyond(mark),
            Counts::new(&l(400), 0, 30).with_transferred(9)
        );
        assert_eq!(
            now.max(mark),
            Counts::new(&l(1000), 300, 80).with_transferred(9)
        );
        assert_eq!(Counts::from_wire(&now.to_wire()), now);
        assert!(Counts::default().is_zero());
        assert!(!now.is_zero());
    }
}
