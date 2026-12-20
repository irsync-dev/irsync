//! A property test of [`RecvFile`] (ADR-0062): random sequences of what can
//! happen to one file go through the machine and through a model written
//! from the book's table ("A file on the receiver" in
//! `book/src/reference/protocol.md`). Task results come for the current
//! writer or an older one; verdicts for the current list or another. After
//! every event the two must give the same answer, and the machine must keep
//! its invariants.

use proptest::prelude::*;
use proptest_state_machine::{prop_state_machine, ReferenceStateMachine, StateMachineTest};

use super::{Event, Open, OpenEnd, RecvFile, St, Step, VerifyEnd};
use crate::session::receiver::{MAX_MISMATCHES, MAX_REREQUESTS};

type Ev = Event<u32>;

/// The book's states, the end states included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Requested,
    Opening,
    Receiving,
    Verifying,
    Confirming,
    Placing,
    /// Placed, Failed, Given up, or the session failed.
    Ended,
}

#[derive(Debug, Clone)]
struct Model {
    state: State,
    /// The writer's generation: one per list opened.
    gen: u32,
    /// Lists started, and the number of the one opened.
    started: u32,
    opened: u32,
    in_parts: bool,
    /// "Keeps it, the latest only, until the current step ends."
    waiting: Option<(u32, u32)>,
    mismatches: u32,
    rerequests: u32,
    expected: Option<Step<u32>>,
}

impl Model {
    fn open(&mut self, list: u32, n: u32) -> Open<u32> {
        self.gen += 1;
        self.opened = n;
        self.state = State::Opening;
        Open {
            list,
            n,
            gen: self.gen,
        }
    }

    /// "a newer list has started"
    fn newer(&self) -> bool {
        self.waiting.is_some() || self.in_parts
    }

    /// Drops what is held; "opens for the newer list once it is complete".
    fn drop_held(&mut self) -> Step<u32> {
        self.state = State::Requested;
        let then = self.waiting.take().map(|(l, n)| self.open(l, n));
        Step::Discard { then }
    }

    fn end(&mut self, step: Step<u32>) -> Step<u32> {
        self.state = State::Ended;
        step
    }

    fn apply(&mut self, ev: Ev) -> Step<u32> {
        use State::*;
        let current = |gen: u32, m: &Model, st: State| gen == m.gen && m.state == st;
        match ev {
            Event::ListStarted => {
                self.started += 1;
                self.in_parts = true;
                Step::Wait
            }
            Event::ListWithdrawn => {
                self.in_parts = false;
                Step::Wait
            }
            Event::ListMalformed => self.end(Step::Fail),
            Event::ListComplete(list) => {
                self.in_parts = false;
                let n = self.started;
                match self.state {
                    Requested | Receiving => Step::Open(self.open(list, n)),
                    _ => {
                        self.waiting = Some((list, n));
                        Step::Wait
                    }
                }
            }
            Event::Opened { gen, end } if current(gen, self, Opening) => {
                if let Some((l, n)) = self.waiting.take() {
                    return Step::Open(self.open(l, n));
                }
                match end {
                    OpenEnd::Identical => {
                        self.state = Confirming;
                        Step::ConfirmIdentical
                    }
                    OpenEnd::Complete => {
                        self.state = Verifying;
                        Step::VerifyAdopted
                    }
                    OpenEnd::Missing => {
                        self.state = Receiving;
                        Step::Receive
                    }
                    OpenEnd::Busy | OpenEnd::Failed => self.end(Step::Fail),
                }
            }
            Event::Ready { gen } if current(gen, self, Receiving) => {
                self.state = Verifying;
                Step::Verify
            }
            Event::Drained { gen } if current(gen, self, Receiving) => {
                if self.rerequests < MAX_REREQUESTS {
                    self.rerequests += 1;
                    Step::Rerequest
                } else {
                    self.end(Step::Fail)
                }
            }
            Event::StreamFailed { gen } if current(gen, self, Receiving) => self.end(Step::Fail),
            Event::Verified { gen, end } if current(gen, self, Verifying) => match end {
                VerifyEnd::Verified if self.newer() => self.drop_held(),
                VerifyEnd::Verified => {
                    self.state = Confirming;
                    Step::Confirm
                }
                VerifyEnd::HashMismatch => {
                    self.mismatches += 1;
                    self.state = Requested;
                    if self.mismatches >= MAX_MISMATCHES {
                        self.state = Ended;
                        Step::Mismatch {
                            give_up: true,
                            then: None,
                        }
                    } else {
                        let then = self.waiting.take().map(|(l, n)| self.open(l, n));
                        Step::Mismatch {
                            give_up: false,
                            then,
                        }
                    }
                }
                VerifyEnd::Failed => self.end(Step::Fail),
            },
            Event::Verdict { list, changed } if self.state == Confirming && list == self.opened => {
                if changed || self.newer() {
                    self.drop_held()
                } else {
                    self.state = Placing;
                    Step::Place
                }
            }
            Event::Placed { gen, ok } if current(gen, self, Placing) => {
                self.end(if ok { Step::Placed } else { Step::Fail })
            }
            Event::SourceError if self.state == Placing => {
                self.end(Step::ProtocolError("SourceError for a file being placed"))
            }
            Event::SourceError => self.end(Step::GiveUp),
            // "a late event ... Ignored"
            _ => Step::Ignore,
        }
    }
}

struct Book;

impl ReferenceStateMachine for Book {
    type State = Model;
    type Transition = Ev;

    fn init_state() -> BoxedStrategy<Model> {
        Just(Model {
            state: State::Requested,
            gen: 0,
            started: 0,
            opened: 0,
            in_parts: false,
            waiting: None,
            mismatches: 0,
            rerequests: 0,
            expected: None,
        })
        .boxed()
    }

    fn transitions(m: &Model) -> BoxedStrategy<Ev> {
        if m.state == State::Ended {
            // Nothing happens to a file that has left; only so the strategy
            // has something to draw.
            return Just(Event::ListWithdrawn).boxed();
        }
        // The current writer, or an older one.
        let gen = prop_oneof![3 => Just(m.gen), 1 => Just(m.gen.saturating_sub(1))];
        // A list number: the one opened, or the next.
        let list = prop_oneof![3 => Just(m.opened), 1 => Just(m.opened + 1)];
        let open_end = prop_oneof![
            1 => Just(OpenEnd::Identical),
            2 => Just(OpenEnd::Complete),
            4 => Just(OpenEnd::Missing),
            1 => Just(OpenEnd::Busy),
            1 => Just(OpenEnd::Failed),
        ];
        let verify_end = prop_oneof![
            4 => Just(VerifyEnd::Verified),
            2 => Just(VerifyEnd::HashMismatch),
            1 => Just(VerifyEnd::Failed),
        ];
        // What the current writer's state waits for, for the current
        // writer: drawn often, so sequences get deep into each state.
        let g = m.gen;
        let fitting: BoxedStrategy<Ev> = match m.state {
            State::Opening => open_end
                .clone()
                .prop_map(move |end| Event::Opened { gen: g, end })
                .boxed(),
            State::Receiving => prop_oneof![
                3 => Just(Event::Drained { gen: g }),
                1 => Just(Event::Ready { gen: g }),
            ]
            .boxed(),
            State::Verifying => verify_end
                .clone()
                .prop_map(move |end| Event::Verified { gen: g, end })
                .boxed(),
            State::Confirming => {
                let list = m.opened;
                prop::bool::weighted(0.3)
                    .prop_map(move |changed| Event::Verdict { list, changed })
                    .boxed()
            }
            State::Placing => prop::bool::weighted(0.8)
                .prop_map(move |ok| Event::Placed { gen: g, ok })
                .boxed(),
            State::Requested | State::Ended => Just(Event::ListStarted).boxed(),
        };
        // Each list gets its own value, so a test can tell them apart.
        let next_list = 100 + m.started;
        let in_parts = m.in_parts;
        prop_oneof![
            12 => fitting,
            2 => Just(Event::ListStarted),
            3 => Just(if in_parts { Event::ListComplete(next_list) } else { Event::ListStarted }),
            1 => Just(if in_parts { Event::ListMalformed } else { Event::ListWithdrawn }),
            1 => Just(Event::ListWithdrawn),
            3 => (gen.clone(), open_end).prop_map(|(gen, end)| Event::Opened { gen, end }),
            2 => gen.clone().prop_map(|gen| Event::Ready { gen }),
            2 => gen.clone().prop_map(|gen| Event::Drained { gen }),
            1 => gen.clone().prop_map(|gen| Event::StreamFailed { gen }),
            3 => (gen.clone(), verify_end).prop_map(|(gen, end)| Event::Verified { gen, end }),
            3 => (list, prop::bool::weighted(0.3))
                .prop_map(|(list, changed)| Event::Verdict { list, changed }),
            2 => (gen, prop::bool::weighted(0.8)).prop_map(|(gen, ok)| Event::Placed { gen, ok }),
            1 => Just(Event::SourceError),
        ]
        .boxed()
    }

    fn apply(mut m: Model, ev: &Ev) -> Model {
        if m.state != State::Ended {
            m.expected = Some(m.apply(ev.clone()));
        }
        m
    }
}

struct Sut {
    file: RecvFile<u32>,
    over: bool,
    /// Opened lists' numbers, in order.
    opened: Vec<u32>,
}

impl StateMachineTest for Book {
    type SystemUnderTest = Sut;
    type Reference = Book;

    fn init_test(_: &Model) -> Sut {
        Sut {
            file: RecvFile::new(),
            over: false,
            opened: Vec::new(),
        }
    }

    fn apply(mut s: Sut, m: &Model, ev: Ev) -> Sut {
        if s.over {
            return s;
        }
        let before = s.file.clone();
        let step = s.file.step(ev.clone());
        assert_eq!(
            Some(&step),
            m.expected.as_ref(),
            "the machine and the book disagree"
        );
        let opened = match &step {
            Step::Open(o) => Some(o),
            Step::Discard { then } | Step::Mismatch { then, .. } => then.as_ref(),
            _ => None,
        };
        if let Some(o) = opened {
            // Each open is a new writer, for a list no older than the last.
            assert_eq!(o.gen, before.gen + 1, "{ev:?}");
            if let Some(&last) = s.opened.last() {
                assert!(o.n > last, "list {} opened after {last}", o.n);
            }
            assert!(o.n <= s.file.lists, "list {} of {}", o.n, s.file.lists);
            s.opened.push(o.n);
        } else {
            assert_eq!(s.file.gen, before.gen, "{ev:?}");
        }
        match step {
            // A late event changes nothing.
            Step::Ignore => assert_eq!(s.file, before, "{ev:?}"),
            // Placed only on the word that the current list's source is
            // unchanged, with no newer list started.
            Step::Place => {
                assert_eq!(before.st, St::Confirming);
                assert_eq!(
                    ev,
                    Event::Verdict {
                        list: before.list,
                        changed: false
                    }
                );
                assert!(before.pending.is_none() && !before.assembling);
            }
            Step::GiveUp => {
                assert_ne!(before.st, St::Placing);
                s.over = true;
            }
            Step::Placed
            | Step::Fail
            | Step::ProtocolError(_)
            | Step::Mismatch { give_up: true, .. } => s.over = true,
            _ => {}
        }
        s
    }

    /// Stated without the model.
    fn check_invariants(s: &Sut, _: &Model) {
        let f = &s.file;
        assert!(f.rerequests <= MAX_REREQUESTS, "{f:?}");
        assert!(f.mismatches <= MAX_MISMATCHES, "{f:?}");
        assert!(f.list <= f.lists, "{f:?}");
        // A list kept for later is newer than the one opened.
        if let Some((_, n)) = f.pending {
            assert!(n > f.list && n <= f.lists, "{f:?}");
        }
        // Only a writer that is busy keeps a list for later.
        if f.pending.is_some() {
            assert!(
                matches!(
                    f.st,
                    St::Opening | St::Verifying | St::Confirming | St::Placing
                ),
                "{f:?}"
            );
        }
    }
}

prop_state_machine! {
    #[test]
    fn a_file_follows_the_book(sequential 1..60 => Book);
}
