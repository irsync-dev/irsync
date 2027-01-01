//! Pure state behind the live progress block: what each side's listing has
//! found, which files are in flight, and the rsync-style transfer percent.
//! Nothing here touches the terminal; the renderer reads it.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use irsync_engine::fs::paths::RelPath;
use irsync_engine::net::udp_watch::UdpUse;
use irsync_engine::options::DeleteMode;
use irsync_engine::session::reconnect::ConnState;
use irsync_engine::session::{Event, Party};

/// A file that has moved no literal bytes for this long counts as stalled.
pub const STALL_AFTER: Duration = Duration::from_secs(2);
/// A shown row with no event for this long is dropped.
pub const ROW_EXPIRY: Duration = Duration::from_secs(30);
/// Minimum window over which a per-row rate is computed.
const RATE_WINDOW: Duration = Duration::from_secs(1);
/// The span the transfer line's current rates are taken over.
pub const SPEED_WINDOW: Duration = Duration::from_secs(5);
/// No current rate is shown until the samples span this much.
const SPEED_MIN_SPAN: Duration = Duration::from_secs(1);
/// How long the server's last UDP buffer figure counts as current: four
/// heartbeats.
const UDP_EXPIRY: Duration = Duration::from_secs(2);
/// Failed files kept for the block's `errors` section (the newest).
pub const RECENT_ERRORS: usize = 3;

/// One side's listing progress.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Walk {
    pub entries: u64,
    pub bytes: u64,
    pub at: Option<RelPath>,
    pub done: bool,
    /// The walk finished on a connection since lost: the next `Scanned`
    /// means the new connection walks again (a resumed one with a complete
    /// stored plan does not).
    pub stale: bool,
    /// A `Total` came for this walk in this session: `bytes` is a whole
    /// total, not only what the walk has counted so far.
    pub totalled: bool,
}

/// How full one side's UDP receive buffer is, over the whole session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UdpSide {
    /// The latest figures, with the session's peak and drops.
    pub used: UdpUse,
    /// How full the buffer is now is known: not while the server is out of
    /// reach, or idle (it sends no figures then).
    pub current: bool,
    updated: Instant,
    /// Drops on connections since lost: the daemon counts each
    /// connection's from zero.
    dropped_before: u64,
}

impl UdpSide {
    fn update(side: &mut Option<UdpSide>, new: &UdpUse, now: Instant) {
        let (peak, before) = side.map_or((0, 0), |s| (s.used.peak, s.dropped_before));
        *side = Some(UdpSide {
            used: UdpUse {
                peak: peak.max(new.peak),
                dropped: new.dropped.map(|n| n.saturating_add(before)),
                ..*new
            },
            current: true,
            updated: now,
            dropped_before: before,
        });
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowState {
    Hashing,
    Moving { literal: u64, matched: u64 },
}

/// A file currently being hashed or transferred.
#[derive(Debug, Clone)]
pub struct Row {
    pub size: u64,
    pub state: RowState,
    pub started: Instant,
    pub last_event: Instant,
    /// Literal bytes since `rate_from`, for the per-file rate.
    pub rate_from: Instant,
    pub rate_bytes: u64,
    /// Bytes per second, last computed.
    pub rate: f64,
    /// The local side is working on the file (a hash, an open stream, data
    /// coming in). A row made by an early `FileMatched`, or by the
    /// receiver's `FileOpened`, is pending until then: it counts toward
    /// the percent but is not shown.
    pub opened: bool,
    /// Every byte is written or matched, or every stream is done, and
    /// only the receiver's ack is outstanding: counts toward the percent
    /// until `FileDone`, not shown. A new stream for the file (a
    /// re-request) or a matched estimate that shrinks brings the row back.
    pub sent: bool,
    /// This file's share of [`Live::matched`]: its latest `FileMatched`.
    /// Kept when the row is hashed again, so a retry replaces it.
    pub matched_counted: u64,
}

/// The row of `p`, made with `new` if there is none. The path is cloned
/// only for a new row: every event of a file in flight looks its row up.
fn row_mut<'a>(
    rows: &'a mut HashMap<RelPath, Row>,
    p: &RelPath,
    new: impl FnOnce() -> Row,
) -> &'a mut Row {
    if !rows.contains_key(p) {
        rows.insert(p.clone(), new());
    }
    rows.get_mut(p).expect("the row was just made")
}

impl Row {
    fn new(size: u64, state: RowState, now: Instant) -> Row {
        Row {
            size,
            state,
            started: now,
            last_event: now,
            rate_from: now,
            rate_bytes: 0,
            rate: 0.0,
            opened: false,
            sent: false,
            matched_counted: 0,
        }
    }

    /// Whether the row is drawn and counted in flight.
    pub fn shown(&self) -> bool {
        self.opened && !self.sent
    }

    /// Every byte of the file is written to its streams or matched. What
    /// is left is the receiver's acknowledgement, which on a busy link can
    /// take long and brings no event: the file is waiting, not stalled,
    /// and counts as sent from here on, well before its `FileSent`.
    fn written(&self) -> bool {
        self.size > 0 && self.position() >= self.size
    }

    /// Position in the file, capped at `size` once that is known (a row
    /// made by an early `FileMatched` has none until its `FileStart`).
    pub fn position(&self) -> u64 {
        match self.state {
            RowState::Hashing => 0,
            RowState::Moving { literal, matched } => {
                let at = literal.saturating_add(matched);
                if self.size > 0 {
                    at.min(self.size)
                } else {
                    at
                }
            }
        }
    }

    /// How long a moving row has been without bytes, once that reaches
    /// [`STALL_AFTER`].
    pub fn stalled_for(&self, now: Instant) -> Option<Duration> {
        if !matches!(self.state, RowState::Moving { .. }) {
            return None;
        }
        let idle = now.saturating_duration_since(self.last_event);
        (idle >= STALL_AFTER).then_some(idle)
    }
}

#[derive(Debug, Clone)]
pub struct DeletePhase {
    pub mode: DeleteMode,
    pub done: u64,
    pub total: Option<u64>,
    pub started: bool,
    pub finished: bool,
}

impl DeletePhase {
    fn new(mode: DeleteMode) -> DeletePhase {
        DeletePhase {
            mode,
            done: 0,
            total: None,
            started: false,
            finished: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Live {
    pub local: Walk,
    pub peer: Walk,
    /// Which party is the source (its total is the transfer denominator).
    pub source: Party,
    /// Wire bytes, for the rate.
    pub literal: u64,
    /// Matched bytes this session: the latest `FileMatched` of each file
    /// (an estimate until the file is done, so it can go down).
    pub matched: u64,
    /// `(time, literal, literal + matched)` at each `tick`, covering
    /// [`SPEED_WINDOW`], oldest first.
    pub samples: VecDeque<(Instant, u64, u64)>,
    /// Sum of `FileDone` sizes.
    pub done_bytes: u64,
    /// Sum of `Skipped` sizes on this connection.
    pub skipped_local: u64,
    /// The largest `skipped_local` of the earlier connections: a new
    /// connection re-reports every unchanged file, so the two are not
    /// added up; the percent counts the larger.
    pub skipped_before: u64,
    /// Latest `PeerSkipped`.
    pub skipped_peer: u64,
    /// Latest `Settled`: what a connection resuming a stored plan found
    /// dealt with before it. It takes in the skips and the files done up
    /// to then, so the percent counts it or the skips, whichever is larger.
    pub settled: u64,
    /// Latest `PlacedBefore`: what earlier connections placed, when this
    /// one lists again. It takes in the files done up to then; the skips
    /// this connection reports are the other files, so the two add up.
    pub placed_before: u64,
    pub xfr: u64,
    /// The files in flight, pending or waiting for their ack. Not sorted:
    /// the block sorts the few it draws (`render::order_rows`).
    pub rows: HashMap<RelPath, Row>,
    pub conn: ConnState,
    /// The UDP receive buffer of this machine, once known.
    pub udp_local: Option<UdpSide>,
    /// The server's.
    pub udp_peer: Option<UdpSide>,
    pub delete: Option<DeletePhase>,
    pub transfer_done: bool,
    /// The session ended with an error (`SessionEnd`): its closing lines
    /// say `failed`, not `done`.
    pub session_failed: bool,
    /// (index, of)
    pub session: (usize, usize),
    /// The session's source and destination operands as typed, once it
    /// has started.
    pub operands: Option<(String, String)>,
    pub start: Instant,
    /// `Failed` events over the whole run (every session).
    pub failed: u64,
    /// The last [`RECENT_ERRORS`] of them, oldest first.
    pub recent_errors: VecDeque<(RelPath, String)>,
}

impl Live {
    pub fn new(source: Party, delete: DeleteMode, start: Instant) -> Live {
        Live {
            local: Walk::default(),
            peer: Walk::default(),
            source,
            literal: 0,
            matched: 0,
            samples: VecDeque::new(),
            done_bytes: 0,
            skipped_local: 0,
            skipped_before: 0,
            skipped_peer: 0,
            settled: 0,
            placed_before: 0,
            xfr: 0,
            rows: HashMap::new(),
            conn: ConnState::Connecting,
            udp_local: None,
            udp_peer: None,
            delete: (delete != DeleteMode::Off).then(|| DeletePhase::new(delete)),
            transfer_done: false,
            session_failed: false,
            session: (0, 1),
            operands: None,
            start,
            failed: 0,
            recent_errors: VecDeque::new(),
        }
    }

    fn walk_mut(&mut self, party: Party) -> &mut Walk {
        match party {
            Party::Local => &mut self.local,
            Party::Peer => &mut self.peer,
        }
    }

    /// Applies one event at `now`.
    pub fn apply(&mut self, ev: &Event, now: Instant) {
        match ev {
            Event::Failed(p, msg) => {
                self.failed += 1;
                if self.recent_errors.len() == RECENT_ERRORS {
                    self.recent_errors.pop_front();
                }
                self.recent_errors.push_back((p.clone(), msg.clone()));
            }
            Event::FileHashing(p, size) => {
                let row = self
                    .rows
                    .entry(p.clone())
                    .or_insert_with(|| Row::new(*size, RowState::Hashing, now));
                row.size = *size;
                row.state = RowState::Hashing;
                row.opened = true;
                row.last_event = now;
            }
            Event::FileHashed(p) => {
                if self
                    .rows
                    .get(p)
                    .is_some_and(|r| r.state == RowState::Hashing)
                {
                    self.rows.remove(p);
                }
            }
            Event::FileStart(p, size) => {
                let moving = RowState::Moving {
                    literal: 0,
                    matched: 0,
                };
                let row = self
                    .rows
                    .entry(p.clone())
                    .or_insert_with(|| Row::new(*size, moving.clone(), now));
                row.size = *size;
                // A re-request (another stream for the same file) or a
                // `FileMatched` that came first keeps what the row has.
                if row.state == RowState::Hashing {
                    row.state = moving;
                }
                row.opened = true;
                row.sent = false;
                row.last_event = now;
                row.rate_from = now;
                row.rate_bytes = 0;
                row.rate = 0.0;
            }
            Event::FileOpened(p, size) => {
                // The receiver is ready, the sender has yet to get to the
                // file: pending until its first bytes, however long that
                // takes. What the row has (a file planned again on a new
                // connection) is kept.
                let row = row_mut(&mut self.rows, p, || {
                    Row::new(
                        *size,
                        RowState::Moving {
                            literal: 0,
                            matched: 0,
                        },
                        now,
                    )
                });
                row.size = *size;
                if row.state == RowState::Hashing {
                    row.state = RowState::Moving {
                        literal: 0,
                        matched: 0,
                    };
                }
                row.opened = false;
                row.sent = false;
                row.last_event = now;
            }
            Event::FileBytes(p, n) => {
                self.literal = self.literal.saturating_add(*n);
                let row = row_mut(&mut self.rows, p, || {
                    Row::new(
                        0,
                        RowState::Moving {
                            literal: 0,
                            matched: 0,
                        },
                        now,
                    )
                });
                match &mut row.state {
                    RowState::Moving { literal, .. } => *literal = literal.saturating_add(*n),
                    state @ RowState::Hashing => {
                        *state = RowState::Moving {
                            literal: *n,
                            matched: 0,
                        }
                    }
                }
                if !row.opened {
                    // The first bytes of a row that was pending: its rate
                    // starts here, not when the wait began.
                    row.opened = true;
                    row.rate_from = now;
                    row.rate_bytes = 0;
                }
                row.rate_bytes = row.rate_bytes.saturating_add(*n);
                row.sent = row.written();
                row.last_event = now;
            }
            Event::FileMatched(p, n) => {
                // The sender knows the match before its first stream opens:
                // the row starts here, sized by the `FileStart` to come.
                let row = row_mut(&mut self.rows, p, || {
                    Row::new(
                        0,
                        RowState::Moving {
                            literal: 0,
                            matched: 0,
                        },
                        now,
                    )
                });
                // Each report is the file's latest estimate, which shrinks
                // as more chunks are requested: it replaces the last one.
                let was_written = row.written();
                self.matched = self
                    .matched
                    .saturating_add(*n)
                    .saturating_sub(row.matched_counted);
                row.matched_counted = *n;
                match &mut row.state {
                    RowState::Moving { matched, .. } => *matched = *n,
                    state @ RowState::Hashing => {
                        *state = RowState::Moving {
                            literal: 0,
                            matched: *n,
                        }
                    }
                }
                // Only a change either way: a late estimate for a file whose
                // streams are done (`FileSent`) leaves it sent.
                if row.written() != was_written {
                    row.sent = row.written();
                }
                row.last_event = now;
            }
            Event::FileSent(p) => {
                if let Some(row) = self.rows.get_mut(p) {
                    row.sent = true;
                    row.last_event = now;
                }
            }
            Event::FileDone(p, size) => {
                self.rows.remove(p);
                self.xfr += 1;
                self.done_bytes = self.done_bytes.saturating_add(*size);
            }
            // Counted with the peer's skipped bytes, not as a transfer.
            Event::FileInPlace(p) => {
                self.rows.remove(p);
            }
            Event::WouldTransfer(_) | Event::WouldLink(..) | Event::Linked(..) => {}
            Event::Skipped(_, size) => {
                self.skipped_local = self.skipped_local.saturating_add(*size);
            }
            Event::PeerSkipped(n) => self.skipped_peer = self.skipped_peer.max(*n),
            Event::Settled(n) => {
                // The files done so far are part of `n`, and every other
                // file is requested again.
                self.settled = *n;
                self.placed_before = 0;
                self.restart_files();
            }
            Event::PlacedBefore(n) => {
                // The same for a connection that lists again; its skips
                // come anew, so an earlier `Settled` is out of date too.
                self.placed_before = *n;
                self.settled = 0;
                self.restart_files();
            }
            Event::Scanned {
                party,
                entries,
                bytes,
                at,
            } => {
                let w = self.walk_mut(*party);
                if w.stale {
                    // Walking again: shown as `walking` with the larger
                    // count until the new walk's `Total`.
                    w.done = false;
                    w.stale = false;
                }
                w.entries = w.entries.max(*entries);
                w.bytes = w.bytes.max(*bytes);
                if at.is_some() {
                    w.at = at.clone();
                }
            }
            Event::Total {
                party,
                files,
                bytes,
            } => {
                let w = self.walk_mut(*party);
                w.done = true;
                w.stale = false;
                w.totalled = true;
                w.entries = w.entries.max(*files);
                w.bytes = *bytes;
            }
            Event::Delete { done, total, .. } => {
                if let Some(d) = &mut self.delete {
                    d.started = true;
                    d.done = *done;
                    if total.is_some() {
                        d.total = *total;
                    }
                }
            }
            Event::UdpBuffers { party, used } => {
                let side = match party {
                    Party::Local => &mut self.udp_local,
                    Party::Peer => &mut self.udp_peer,
                };
                UdpSide::update(side, used, now);
            }
            Event::SessionEnd(s) => self.session_failed = s.failed,
            Event::SessionStart {
                index,
                of,
                from,
                to,
            } => {
                if *index > 0 {
                    self.reset(now);
                }
                self.session = (*index, *of);
                self.operands = Some((from.clone(), to.clone()));
            }
            Event::Conn(c) => {
                if matches!(c, ConnState::Reconnecting { .. }) {
                    // The next connection may list and plan again: its
                    // skips start from zero, and a finished walk that
                    // restarts shows as walking (see `Walk::stale`).
                    self.skipped_before = self.skipped_before.max(self.skipped_local);
                    self.skipped_local = 0;
                    for w in [&mut self.local, &mut self.peer] {
                        w.stale = w.done;
                    }
                    // The server's figures stop until it is back, and its
                    // drops then start from zero.
                    if let Some(u) = &mut self.udp_peer {
                        u.current = false;
                        u.dropped_before = u.used.dropped.unwrap_or(u.dropped_before);
                    }
                }
                self.conn = *c;
            }
            _ => {}
        }
    }

    /// Drops shown rows idle for [`ROW_EXPIRY`]; recomputes rates; marks the
    /// delete phase finished. Called each redraw. A sent row (waiting for
    /// a slow receiver's ack) or a pending one is not drawn and its bytes
    /// belong in the percent, so it stays until its `FileDone` or the end
    /// of the session.
    pub fn tick(&mut self, now: Instant) {
        self.rows
            .retain(|_, r| !r.shown() || now.saturating_duration_since(r.last_event) < ROW_EXPIRY);
        for row in self.rows.values_mut() {
            if !matches!(row.state, RowState::Moving { .. }) {
                continue;
            }
            let window = now.saturating_duration_since(row.rate_from);
            if window >= RATE_WINDOW {
                row.rate = row.rate_bytes as f64 / window.as_secs_f64();
                row.rate_from = now;
                row.rate_bytes = 0;
            }
        }
        self.samples
            .push_back((now, self.literal, self.literal.saturating_add(self.matched)));
        // Keep the newest sample at or before the window's start, so a
        // late tick still has one to measure from.
        while self
            .samples
            .get(1)
            .is_some_and(|s| now.saturating_duration_since(s.0) >= SPEED_WINDOW)
        {
            self.samples.pop_front();
        }
        // This machine reports only changes; the server with each heartbeat.
        if let Some(u) = &mut self.udp_peer {
            u.current &= now.saturating_duration_since(u.updated) < UDP_EXPIRY;
        }
        if let Some(d) = &mut self.delete {
            if d.started && d.total == Some(d.done) {
                d.finished = true;
            }
        }
    }

    /// `(sent, synced)` bytes per second over the samples, `None` until
    /// they span `SPEED_MIN_SPAN`.
    pub fn current_rates(&self) -> Option<(f64, f64)> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let span = last.0.saturating_duration_since(first.0);
        if span < SPEED_MIN_SPAN {
            return None;
        }
        let secs = span.as_secs_f64();
        let sent = last.1.saturating_sub(first.1);
        // Matched estimates can shrink, but what was sent was synced.
        let synced = last.2.saturating_sub(first.2).max(sent);
        Some((sent as f64 / secs, synced as f64 / secs))
    }

    /// Synced bytes per wire byte this session; `None` before any wire byte.
    pub fn goodput(&self) -> Option<f64> {
        (self.literal > 0)
            .then(|| self.literal.saturating_add(self.matched) as f64 / self.literal as f64)
    }

    /// (numerator, denominator) for the transfer percent, with rsync's
    /// `--info=progress2` meaning: bytes accounted for over the source's
    /// total. The numerator is capped at the denominator.
    pub fn transfer_fraction(&self) -> (u64, u64) {
        let total = match self.source {
            Party::Local => self.local.bytes,
            Party::Peer => self.peer.bytes,
        };
        let in_flight: u64 = self.rows.values().map(Row::position).sum();
        let skipped = self
            .skipped_before
            .max(self.skipped_local)
            .saturating_add(self.skipped_peer);
        let done = self
            .done_bytes
            .saturating_add(self.placed_before)
            .saturating_add(skipped.max(self.settled))
            .saturating_add(in_flight);
        (done.min(total), total)
    }

    /// A new connection's credit replaces the files done so far, and every
    /// file not placed is requested again: its row starts over, and its
    /// matched estimate is reported anew.
    fn restart_files(&mut self) {
        self.done_bytes = 0;
        let estimates: u64 = self.rows.values().map(|r| r.matched_counted).sum();
        self.matched = self.matched.saturating_sub(estimates);
        self.rows.clear();
    }

    /// 0..=100, `None` when the denominator is 0, or while it is not yet a
    /// whole total but earlier runs' credit is counted ([`Live::total_pending`]).
    pub fn transfer_percent(&self) -> Option<u8> {
        if self.total_pending() {
            return None;
        }
        let (num, den) = self.transfer_fraction();
        (den > 0).then(|| (num as u128 * 100 / den as u128) as u8)
    }

    /// A run that resumes the work of an earlier one (`Settled` or
    /// `PlacedBefore`) and has no total yet: the credit counts from the
    /// start, but the denominator is only what the listing has counted so
    /// far. The percent would read far too high, even 100%, and fall back
    /// once the listing ends (#392), so it is not shown until the total is in.
    pub fn total_pending(&self) -> bool {
        let source = match self.source {
            Party::Local => &self.local,
            Party::Peer => &self.peer,
        };
        (self.settled > 0 || self.placed_before > 0) && !source.totalled
    }

    /// Rows shown: hashing or with a stream open, not yet sent in full.
    pub fn in_flight(&self) -> usize {
        self.rows.values().filter(|r| r.shown()).count()
    }

    /// The session is over: the transfer line closes, and the delete line
    /// too unless the session failed (a failed one keeps it as it stood).
    pub fn close(&mut self) {
        self.transfer_done = true;
        if !self.session_failed {
            if let Some(d) = &mut self.delete {
                d.finished = true;
            }
        }
    }

    /// Clears per-session state for a new session; keeps `conn`, the source
    /// party, the delete mode and the errors so far.
    pub fn reset(&mut self, now: Instant) {
        let mode = self.delete.as_ref().map(|d| d.mode);
        *self = Live {
            conn: self.conn,
            delete: mode.map(DeletePhase::new),
            failed: self.failed,
            recent_errors: std::mem::take(&mut self.recent_errors),
            ..Live::new(self.source, DeleteMode::Off, now)
        };
    }
}
