//! A property test of [`ClientConn`] (ADR-0061): random sequences of dials,
//! failures and passing time go through the machine and through a reference
//! model written from the book's table ("The client's connection" in
//! `book/src/reference/protocol.md`). After every event the two must give the
//! same answer and agree on what they keep, and the machine must keep its
//! invariants.

use std::time::Duration;

use proptest::prelude::*;
use proptest_state_machine::{prop_state_machine, ReferenceStateMachine, StateMachineTest};
use tokio::time::Instant;

use super::{ClientConn, Event, Fail, Failure, Next, ReconnectOpts, Step};

const MAX_MS: u64 = 300_000;
const DIAL_RETRIES: u32 = 3;
const STORED: [u8; 16] = [1; 16];
const ACKED: [u8; 16] = [2; 16];

fn opts() -> ReconnectOpts {
    ReconnectOpts {
        max: Duration::from_millis(MAX_MS),
        dial_retries: DIAL_RETRIES,
        ..ReconnectOpts::default()
    }
}

/// Why a session on a connection failed, as the book's rows tell them apart.
#[derive(Debug, Clone, Copy)]
enum Why {
    /// A stream failed, an idle timeout, a close with code 0 or 4.
    Lost,
    /// `Error` from the daemon, a refusal, or a failure on this side.
    Fatal,
    /// `HelloReply` with `BAD_SESSION`.
    BadSession,
    /// Close code 1, 2 or 3.
    Closed(u32),
    /// Close code 2 with the "direct path" reason.
    NoDirectPath,
}

#[derive(Debug, Clone)]
enum Tr {
    /// Time passes, in milliseconds.
    Wait(u64),
    /// The dial went through.
    Connected,
    /// The dial failed.
    DialFailed,
    /// The session on the connection failed; `acked`: the daemon sent
    /// `HelloAck` on it; `progress`: it moved data or placed a file.
    SessionFailed {
        why: Why,
        acked: bool,
        progress: bool,
    },
}

/// The book's table, kept apart from the machine: times in milliseconds
/// since the start, the outage as its start and its count of failures.
#[derive(Debug, Clone)]
struct Model {
    now: u64,
    session: Option<[u8; 16]>,
    reached: bool,
    acked: bool,
    attempt: u32,
    outage_start: u64,
    failures: u32,
    /// Connected: a session runs.
    running: bool,
    /// Done or Failed: nothing more happens.
    over: bool,
    /// The answer the last event should get.
    expected: Option<Step>,
}

fn direct_path() -> (u32, String) {
    let (code, reason) = crate::net::DIRECT_REQUIRED_CLOSE;
    (code, String::from_utf8(reason.to_vec()).unwrap())
}

impl Model {
    fn give_up(&mut self, why: Fail) -> Step {
        self.over = true;
        Step::Fail(why)
    }

    /// Waiting to redial: the three rows of the table.
    fn lost(&mut self, progress: bool) -> Step {
        // "The outage starts at the first lost connection since the
        // session last moved data or placed a file."
        if progress || self.failures == 0 {
            self.outage_start = self.now;
            self.failures = 0;
        }
        self.failures += 1;
        let elapsed = self.now - self.outage_start;
        if elapsed >= MAX_MS {
            return self.give_up(Fail::OutageOver);
        }
        if !self.reached && self.attempt >= DIAL_RETRIES {
            return self.give_up(Fail::RetriesUsed {
                tries: self.attempt + 1,
            });
        }
        self.attempt += 1;
        // "waits 1 s, doubling up to 60 s, plus up to a quarter of jitter,
        // never past the end of the outage"
        let base = 1000u64
            .checked_shl(self.failures - 1)
            .filter(|&ms| ms <= 60_000)
            .unwrap_or(60_000);
        let left = MAX_MS - elapsed;
        let wait = base.min(left);
        Step::Redial {
            wait: Duration::from_millis(wait),
            jitter: Duration::from_millis((base / 4).min(left - wait)),
        }
    }
}

struct Book;

impl ReferenceStateMachine for Book {
    type State = Model;
    type Transition = Tr;

    fn init_state() -> BoxedStrategy<Model> {
        any::<bool>()
            .prop_map(|stored| Model {
                now: 0,
                session: stored.then_some(STORED),
                reached: false,
                acked: false,
                attempt: 0,
                outage_start: 0,
                failures: 0,
                running: false,
                over: false,
                expected: None,
            })
            .boxed()
    }

    fn transitions(m: &Model) -> BoxedStrategy<Tr> {
        let wait = (0..120_000u64).prop_map(Tr::Wait);
        if m.over {
            return wait.boxed();
        }
        if !m.running {
            return prop_oneof![wait, Just(Tr::Connected), Just(Tr::DialFailed)].boxed();
        }
        let why = prop_oneof![
            4 => Just(Why::Lost),
            1 => Just(Why::Fatal),
            1 => Just(Why::BadSession),
            1 => (1..=3u32).prop_map(Why::Closed),
            1 => Just(Why::NoDirectPath),
        ];
        let failed = (why, any::<bool>(), any::<bool>()).prop_map(|(why, acked, progress)| {
            Tr::SessionFailed {
                why,
                acked,
                progress,
            }
        });
        prop_oneof![1 => wait, 4 => failed].boxed()
    }

    fn preconditions(m: &Model, t: &Tr) -> bool {
        match t {
            Tr::Wait(_) => true,
            Tr::Connected | Tr::DialFailed => !m.over && !m.running,
            Tr::SessionFailed { .. } => !m.over && m.running,
        }
    }

    fn apply(mut m: Model, t: &Tr) -> Model {
        m.expected = match *t {
            Tr::Wait(ms) => {
                m.now += ms;
                None
            }
            Tr::Connected => {
                m.reached = true;
                m.running = true;
                Some(Step::RunSession)
            }
            Tr::DialFailed => Some(m.lost(false)),
            Tr::SessionFailed {
                why,
                acked,
                progress,
            } => {
                m.running = false;
                if acked {
                    m.session = Some(ACKED);
                    m.acked = true;
                }
                Some(match why {
                    Why::Lost => m.lost(progress),
                    Why::NoDirectPath if m.acked => m.lost(progress),
                    Why::NoDirectPath => {
                        let (code, reason) = direct_path();
                        m.give_up(Fail::ClosedByDaemon { code, reason })
                    }
                    Why::Closed(code) => m.give_up(Fail::ClosedByDaemon {
                        code,
                        reason: "why".into(),
                    }),
                    Why::Fatal => m.give_up(Fail::Error),
                    Why::BadSession if m.session.is_some() => {
                        m.session = None;
                        Step::Fresh
                    }
                    Why::BadSession => m.give_up(Fail::Error),
                })
            }
        };
        m
    }
}

struct Sut {
    conn: ClientConn,
    t0: Instant,
    now: u64,
    last: Option<Step>,
}

impl Sut {
    fn at(&self) -> Instant {
        self.t0 + Duration::from_millis(self.now)
    }
}

impl StateMachineTest for Book {
    type SystemUnderTest = Sut;
    type Reference = Book;

    fn init_test(m: &Model) -> Sut {
        let t0 = Instant::now();
        Sut {
            conn: ClientConn::new(m.session, t0),
            t0,
            now: 0,
            last: None,
        }
    }

    fn apply(mut s: Sut, m: &Model, t: Tr) -> Sut {
        let ev = match t {
            Tr::Wait(ms) => {
                s.now += ms;
                s.last = None;
                return s;
            }
            Tr::Connected => Event::Connected,
            Tr::DialFailed => Event::Failed(Failure {
                next: Next::Retry,
                acked: None,
                progress: false,
            }),
            Tr::SessionFailed {
                why,
                acked,
                progress,
            } => Event::Failed(Failure {
                next: match why {
                    Why::Lost => Next::Retry,
                    Why::Fatal => Next::Fatal,
                    Why::BadSession => Next::Fresh,
                    Why::Closed(code) => Next::ClosedByDaemon {
                        code,
                        reason: "why".into(),
                    },
                    Why::NoDirectPath => {
                        let (code, reason) = direct_path();
                        Next::ClosedByDaemon { code, reason }
                    }
                },
                acked: acked.then_some(ACKED),
                progress,
            }),
        };
        let at = s.at();
        s.last = Some(s.conn.step(ev, at, &opts()));
        assert_eq!(s.last, m.expected, "the machine and the book disagree");
        let c = &s.conn;
        assert_eq!(
            (c.session, c.reached, c.acked, c.attempt),
            (m.session, m.reached, m.acked, m.attempt),
            "session, reached, acked, attempt"
        );
        s
    }

    /// Stated without the model.
    fn check_invariants(s: &Sut, _: &Model) {
        let c = &s.conn;
        // Before any dial goes through, at most `--dial-retries` redials.
        if !c.reached {
            assert!(c.attempt <= DIAL_RETRIES, "{c:?}");
        }
        match &s.last {
            // A wait, jitter and all, never runs past the end of the outage.
            Some(Step::Redial { wait, jitter }) => {
                let left = c.outage.remaining(s.at(), opts().max);
                assert!(*wait + *jitter <= left, "{wait:?} + {jitter:?} > {left:?}");
                assert!(
                    *jitter <= *wait / 4 + Duration::from_millis(1),
                    "{jitter:?}"
                );
            }
            // A new session: nothing to resume.
            Some(Step::Fresh) => assert_eq!(c.session, None),
            // Out of retries only while the daemon never answered.
            Some(Step::Fail(Fail::RetriesUsed { tries })) => {
                assert!(!c.reached);
                assert_eq!(*tries, DIAL_RETRIES + 1);
            }
            _ => {}
        }
    }
}

prop_state_machine! {
    #[test]
    fn the_connection_follows_the_book(sequential 1..40 => Book);
}
