//! The client's connection as a state machine (ADR-0062): the rows of
//! "The client's connection" in the book's protocol chapter that decide what
//! happens after a dial goes through or an attempt fails. [`ClientConn::step`]
//! makes each move from the event and the time it is given, reading no files,
//! touching no network, reading no clock and drawing no random numbers; the
//! loop in [`super::attempts`] dials, runs the session, logs and waits.

use std::time::Duration;

use tokio::time::Instant;

use super::{ConnState, Next, Outage, ReconnectOpts};

/// What the client knows about its connection between attempts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ClientConn {
    /// The session to resume on the next `Hello` (`None`: a new one).
    pub(super) session: Option<[u8; 16]>,
    /// Redials so far in this run (0: the first dial).
    pub(super) attempt: u32,
    /// A dial has gone through in this run. Until then the run gives up
    /// after `dial_retries`, and each dial is bounded by
    /// `first_dial_timeout`.
    pub(super) reached: bool,
    /// The daemon has acknowledged a session in this run (it got past both
    /// sides' relay guards): a later close for want of a direct path is
    /// then a lost connection, not final. A client's own wait passing is
    /// not enough, or a daemon that never sees a direct path would be
    /// redialled for the whole `max`.
    pub(super) acked: bool,
    outage: Outage,
}

/// What arrives or finishes, as the book's "When" column names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Event {
    /// A dial went through.
    Connected,
    /// An attempt (a dial, or a session on a connection) failed.
    Failed(Failure),
}

/// How an attempt that did not finish the session ended.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Failure {
    /// What its error means ([`super::classify`]).
    pub(super) next: Next,
    /// The session id the daemon acknowledged on this connection, if it did.
    pub(super) acked: Option<[u8; 16]>,
    /// The connection moved data or placed a file.
    pub(super) progress: bool,
}

/// What the loop must do next.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Step {
    /// Run the session on the connection (Saying hello, then Connected).
    RunSession,
    /// The daemon does not know the session: dial again at once, for a new
    /// one.
    Fresh,
    /// Wait `wait` plus a random share of up to `jitter`, then dial again
    /// (Waiting to redial, then Dialling). The two together never run past
    /// the end of the outage budget.
    Redial { wait: Duration, jitter: Duration },
    /// Give up (Failed).
    Fail(Fail),
}

/// Why the run gave up.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Fail {
    /// The daemon closed the connection with a final answer.
    ClosedByDaemon { code: u32, reason: String },
    /// The error itself is the answer: a refusal, an `Error` from the
    /// daemon, or a failure on this side.
    Error,
    /// The outage lasted `--reconnect`.
    OutageOver,
    /// The daemon never answered, and the `--dial-retries` are used up;
    /// `tries` counts the first dial too.
    RetriesUsed { tries: u32 },
}

impl ClientConn {
    /// Starting: `stored` is the session an earlier run left, if it is to be
    /// resumed.
    pub(super) fn new(stored: Option<[u8; 16]>, now: Instant) -> ClientConn {
        ClientConn {
            session: stored,
            attempt: 0,
            reached: false,
            acked: false,
            outage: Outage::new(now),
        }
    }

    /// The state to report as a dial starts.
    pub(super) fn dialling(&self) -> ConnState {
        match self.attempt {
            0 => ConnState::Connecting,
            n => ConnState::Reconnecting { attempt: n },
        }
    }

    /// How long this dial may take (`None`: iroh's own timeout).
    pub(super) fn dial_limit(&self, opts: &ReconnectOpts) -> Option<Duration> {
        opts.first_dial_timeout.filter(|_| !self.reached)
    }

    /// One move: `ev` happened at `now`. On [`Step::Redial`] the attempt
    /// count has moved on to the coming dial.
    pub(super) fn step(&mut self, ev: Event, now: Instant, opts: &ReconnectOpts) -> Step {
        match ev {
            Event::Connected => {
                self.reached = true;
                Step::RunSession
            }
            Event::Failed(f) => self.failed(f, now, opts),
        }
    }

    fn failed(&mut self, f: Failure, now: Instant, opts: &ReconnectOpts) -> Step {
        if f.acked.is_some() {
            self.session = f.acked;
            self.acked = true;
        }
        let next = match f.next {
            Next::ClosedByDaemon { code, reason } => after_daemon_close(code, reason, self.acked),
            other => other,
        };
        match next {
            Next::Fresh if self.session.is_some() => {
                self.session = None;
                return Step::Fresh;
            }
            Next::Retry => {}
            Next::ClosedByDaemon { code, reason } => {
                return Step::Fail(Fail::ClosedByDaemon { code, reason })
            }
            Next::Fresh | Next::Fatal => return Step::Fail(Fail::Error),
        }
        self.outage.failed(now, f.progress);
        if self.outage.expired(now, opts.max) {
            return Step::Fail(Fail::OutageOver);
        }
        if !self.reached && self.attempt >= opts.dial_retries {
            return Step::Fail(Fail::RetriesUsed {
                tries: self.attempt + 1,
            });
        }
        self.attempt += 1;
        // Never wait past the end of the outage budget: one last try then.
        let left = self.outage.remaining(now, opts.max);
        let base = opts.backoff(self.outage.failures);
        let wait = base.min(left);
        Step::Redial {
            wait,
            jitter: (base / 4).min(left - wait),
        }
    }
}

/// What a daemon's final close means for this run: a refusal for want of a
/// direct path, once the daemon has acknowledged a session in this run
/// (`acked`), is a path that moved onto n0's relay, so the run redials;
/// before that, or for any other close, it stays final.
fn after_daemon_close(code: u32, reason: String, acked: bool) -> Next {
    let (direct_code, direct_reason) = crate::net::DIRECT_REQUIRED_CLOSE;
    if acked && code == direct_code && reason.as_bytes() == direct_reason {
        Next::Retry
    } else {
        Next::ClosedByDaemon { code, reason }
    }
}

#[cfg(test)]
mod model;

/// The rows of "The client's connection" that follow a failed attempt, one
/// test per row or two, on a clock that does not move unless a test moves
/// it.
#[cfg(test)]
mod tests {
    use super::*;

    const ID: [u8; 16] = [1; 16];
    const OTHER: [u8; 16] = [2; 16];

    fn opts() -> ReconnectOpts {
        ReconnectOpts {
            max: Duration::from_secs(600),
            dial_retries: 3,
            ..ReconnectOpts::default()
        }
    }

    fn lost() -> Failure {
        Failure {
            next: Next::Retry,
            acked: None,
            progress: false,
        }
    }

    fn because(next: Next) -> Failure {
        Failure { next, ..lost() }
    }

    fn direct_required() -> Next {
        let (code, reason) = crate::net::DIRECT_REQUIRED_CLOSE;
        Next::ClosedByDaemon {
            code,
            reason: String::from_utf8(reason.to_vec()).unwrap(),
        }
    }

    /// A connection that was made, so the dial retries no longer count.
    fn reached(stored: Option<[u8; 16]>, t0: Instant) -> ClientConn {
        let mut c = ClientConn::new(stored, t0);
        connect(&mut c);
        c
    }

    fn fail(c: &mut ClientConn, f: Failure, now: Instant, o: &ReconnectOpts) -> Step {
        c.step(Event::Failed(f), now, o)
    }

    fn connect(c: &mut ClientConn) {
        assert_eq!(
            c.step(Event::Connected, Instant::now(), &opts()),
            Step::RunSession
        );
    }

    fn redials(step: &Step) -> bool {
        matches!(step, Step::Redial { .. })
    }

    #[test]
    fn starting_resumes_a_stored_session_or_starts_a_new_one() {
        let t0 = Instant::now();
        assert_eq!(ClientConn::new(Some(ID), t0).session, Some(ID));
        assert_eq!(ClientConn::new(None, t0).session, None);
        assert_eq!(ClientConn::new(None, t0).dialling(), ConnState::Connecting);
    }

    #[test]
    fn the_first_dials_are_bounded_until_one_goes_through() {
        let o = ReconnectOpts {
            first_dial_timeout: Some(Duration::from_secs(15)),
            ..opts()
        };
        let mut c = ClientConn::new(None, Instant::now());
        assert_eq!(c.dial_limit(&o), Some(Duration::from_secs(15)));
        connect(&mut c);
        assert_eq!(c.dial_limit(&o), None);
    }

    #[test]
    fn a_lost_connection_is_redialled_with_a_growing_wait() {
        let t0 = Instant::now();
        let mut c = reached(None, t0);
        let o = opts();
        for n in 1..=8u32 {
            // 1 s doubling up to 60 s, plus up to a quarter of jitter.
            let base = Duration::from_secs((1u64 << (n - 1)).min(60));
            assert_eq!(
                fail(&mut c, lost(), t0, &o),
                Step::Redial {
                    wait: base,
                    jitter: base / 4
                },
                "failure {n}"
            );
            assert_eq!(c.dialling(), ConnState::Reconnecting { attempt: n });
        }
    }

    #[test]
    fn the_wait_never_runs_past_the_end_of_the_outage() {
        let t0 = Instant::now();
        let mut c = reached(None, t0);
        let o = ReconnectOpts {
            max: Duration::from_secs(10),
            ..opts()
        };
        assert!(redials(&fail(&mut c, lost(), t0, &o)));
        // 8 s into the outage the next wait (2 s) and its jitter fit
        // exactly; after that only the 2 s that are left.
        let at8 = t0 + Duration::from_secs(8);
        assert_eq!(
            fail(&mut c, lost(), at8, &o),
            Step::Redial {
                wait: Duration::from_secs(2),
                jitter: Duration::ZERO
            }
        );
        let at9 = t0 + Duration::from_millis(9_700);
        assert_eq!(
            fail(&mut c, lost(), at9, &o),
            Step::Redial {
                wait: Duration::from_millis(300),
                jitter: Duration::ZERO
            }
        );
    }

    #[test]
    fn a_long_outage_gives_up() {
        let t0 = Instant::now();
        let mut c = reached(None, t0);
        let o = opts();
        assert!(redials(&fail(&mut c, lost(), t0, &o)));
        let late = t0 + o.max;
        assert_eq!(fail(&mut c, lost(), late, &o), Step::Fail(Fail::OutageOver));
    }

    #[test]
    fn reconnect_zero_gives_up_at_the_first_loss() {
        let t0 = Instant::now();
        let mut c = reached(Some(ID), t0);
        let o = ReconnectOpts {
            max: Duration::ZERO,
            ..opts()
        };
        assert_eq!(fail(&mut c, lost(), t0, &o), Step::Fail(Fail::OutageOver));
    }

    #[test]
    fn progress_starts_the_outage_again() {
        let t0 = Instant::now();
        let mut c = reached(None, t0);
        let o = opts();
        assert!(redials(&fail(&mut c, lost(), t0, &o)));
        // Past the outage budget, but this connection moved data.
        let later = t0 + o.max + Duration::from_secs(1);
        let moved = Failure {
            progress: true,
            ..lost()
        };
        // The backoff starts over at 1 s too.
        assert_eq!(
            fail(&mut c, moved, later, &o),
            Step::Redial {
                wait: Duration::from_secs(1),
                jitter: Duration::from_millis(250)
            }
        );
    }

    #[test]
    fn a_daemon_that_never_answers_uses_up_the_dial_retries() {
        let t0 = Instant::now();
        let mut c = ClientConn::new(None, t0);
        let o = opts();
        for n in 1..=o.dial_retries {
            assert!(redials(&fail(&mut c, lost(), t0, &o)), "retry {n}");
        }
        assert_eq!(
            fail(&mut c, lost(), t0, &o),
            Step::Fail(Fail::RetriesUsed {
                tries: o.dial_retries + 1
            })
        );
    }

    #[test]
    fn once_reached_the_dial_retries_no_longer_count() {
        let t0 = Instant::now();
        let mut c = ClientConn::new(None, t0);
        let o = opts();
        assert!(redials(&fail(&mut c, lost(), t0, &o)));
        connect(&mut c);
        for n in 0..3 * o.dial_retries {
            assert!(redials(&fail(&mut c, lost(), t0, &o)), "redial {n}");
        }
    }

    #[test]
    fn bad_session_for_a_resumed_session_starts_a_new_one_at_once() {
        let t0 = Instant::now();
        let mut c = reached(Some(ID), t0);
        let o = opts();
        assert_eq!(fail(&mut c, because(Next::Fresh), t0, &o), Step::Fresh);
        assert_eq!(c.session, None);
        // No wait, and no redial counted.
        assert_eq!(c.attempt, 0);
        // A new session the daemon does not know is not retried again.
        assert_eq!(
            fail(&mut c, because(Next::Fresh), t0, &o),
            Step::Fail(Fail::Error)
        );
    }

    #[test]
    fn an_error_or_a_refusal_fails() {
        let t0 = Instant::now();
        let mut c = reached(Some(ID), t0);
        assert_eq!(
            fail(&mut c, because(Next::Fatal), t0, &opts()),
            Step::Fail(Fail::Error)
        );
    }

    #[test]
    fn a_final_close_fails_with_its_reason() {
        let t0 = Instant::now();
        for code in [1, 2, 3] {
            let mut c = reached(Some(ID), t0);
            let next = Next::ClosedByDaemon {
                code,
                reason: "why".into(),
            };
            assert_eq!(
                fail(&mut c, because(next), t0, &opts()),
                Step::Fail(Fail::ClosedByDaemon {
                    code,
                    reason: "why".into()
                })
            );
        }
    }

    #[test]
    fn no_direct_path_before_any_hello_ack_fails() {
        let t0 = Instant::now();
        let mut c = reached(None, t0);
        let step = fail(&mut c, because(direct_required()), t0, &opts());
        assert!(
            matches!(step, Step::Fail(Fail::ClosedByDaemon { code: 2, .. })),
            "{step:?}"
        );
    }

    #[test]
    fn no_direct_path_after_a_hello_ack_redials() {
        let t0 = Instant::now();
        // Acknowledged on an earlier connection.
        let mut c = reached(None, t0);
        let acked = Failure {
            acked: Some(ID),
            ..lost()
        };
        assert!(redials(&fail(&mut c, acked, t0, &opts())));
        assert!(redials(&fail(
            &mut c,
            because(direct_required()),
            t0,
            &opts()
        )));
        // Acknowledged on the very connection the daemon closed.
        let mut c = reached(None, t0);
        let both = Failure {
            next: direct_required(),
            acked: Some(ID),
            progress: false,
        };
        assert!(redials(&fail(&mut c, both, t0, &opts())));
        // Any other final close stays final after an ack.
        let rejected = Next::ClosedByDaemon {
            code: 2,
            reason: "rejected".into(),
        };
        assert!(matches!(
            fail(&mut c, because(rejected), t0, &opts()),
            Step::Fail(Fail::ClosedByDaemon { .. })
        ));
    }

    #[test]
    fn the_acknowledged_session_is_the_one_resumed() {
        let t0 = Instant::now();
        let mut c = reached(Some(ID), t0);
        let acked = Failure {
            acked: Some(OTHER),
            ..lost()
        };
        assert!(redials(&fail(&mut c, acked, t0, &opts())));
        assert_eq!(c.session, Some(OTHER));
        assert!(c.acked);
        // A connection the daemon did not acknowledge keeps it.
        assert!(redials(&fail(&mut c, lost(), t0, &opts())));
        assert_eq!(c.session, Some(OTHER));
    }
}
