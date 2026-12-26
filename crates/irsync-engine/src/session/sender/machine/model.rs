//! A property test of [`SendFile`] (ADR-0062): random sequences of what can
//! arrive or finish for a file on the sender go through the machine and
//! through a model of the rows of "A file on the sender" in
//! `book/src/reference/protocol.md`, written from the table rather than from
//! the machine, and the two must agree on every step. Invariants on what
//! the machine said so far are checked without the model.

use proptest::prelude::*;
use proptest_state_machine::{prop_state_machine, ReferenceStateMachine, StateMachineTest};

use super::{AckEnd, Event, HashEnd, Retry, SendEnd, SendFile, St, Step};
use crate::session::sender::MAX_RETRIES;

/// The book's view of a file: its state, and what it has to go by.
#[derive(Debug, Clone)]
struct Book {
    st: St,
    gen: u32,
    /// Retries left.
    left: u32,
    /// Lists sent; the generation of the last.
    sent: u32,
    sent_gen: Option<u32>,
    /// The last list whose `MayPlace` was taken up for checks. A second
    /// `MayPlace` for it is refused; one for an older list is answered as
    /// any older list's (the two rows overlap there, and the sender keeps
    /// only the last).
    asked: Option<u32>,
    /// The last list whose chunks went out on marked streams, while it was
    /// the latest and the file listed.
    marked: Option<u32>,
    /// What the model says the machine must answer to the last event.
    expect: Step,
}

impl Book {
    fn end(&self) -> bool {
        matches!(self.st, St::Placed | St::Failed | St::GivenUp)
    }

    /// "About the latest list": the last sent, and no retry under way.
    fn latest(&self, list: u32) -> bool {
        list == self.sent && self.sent_gen == Some(self.gen) && !matches!(self.st, St::Hashing)
    }

    /// "Retry left": hash again; "retry spent": give up.
    fn again(&mut self) -> Retry {
        if self.left == 0 {
            self.st = St::GivenUp;
            Retry::GiveUp
        } else {
            let listed = !matches!(self.st, St::Hashing);
            self.left -= 1;
            self.gen += 1;
            self.st = St::Hashing;
            Retry::Rehash { listed }
        }
    }

    /// The table, row by row.
    fn row(&mut self, ev: Event) -> Step {
        use Event as E;
        // "Any end": MayPlace is answered changed; anything else ignored.
        if self.end() {
            return match ev {
                E::MayPlace { .. } => Step::Stale,
                _ => Step::Nothing,
            };
        }
        // "Any but an end": about a list never sent.
        if let E::Need { list } | E::MayPlace { list } = ev {
            if list > self.sent {
                return Step::Unsent;
            }
        }
        match (self.st, ev) {
            // A late hash or send: of an older generation.
            (_, E::Hashed { gen, .. } | E::SendFailed { gen, .. }) if gen != self.gen => {
                Step::Nothing
            }
            (St::Hashing, E::Hashed { end, .. }) => match end {
                HashEnd::Hashed => {
                    self.st = St::WaitingForRoom;
                    Step::Queue
                }
                HashEnd::TooLong | HashEnd::Failed => {
                    self.st = St::GivenUp;
                    Step::GiveUp
                }
                HashEnd::Changed => Step::Retry(self.again()),
            },
            (_, E::Hashed { .. }) => Step::Nothing,
            (st, E::ListSent) => {
                self.sent += 1;
                self.sent_gen = Some(self.gen);
                if st == St::WaitingForRoom {
                    self.st = St::Listed;
                }
                Step::Nothing
            }
            // "Checking, Placing: a second MayPlace for the same list".
            (_, E::MayPlace { list }) if self.asked == Some(list) => Step::Repeated,
            // "Any but an end": about an older list, or during a retry.
            (_, E::Need { list }) if !self.latest(list) => Step::Drop,
            (_, E::MayPlace { list }) if !self.latest(list) => Step::Stale,
            (_, E::Need { .. }) => Step::Serve,
            (_, E::MayPlace { list }) => {
                self.asked = Some(list);
                self.st = St::Checking { list };
                Step::Check
            }
            (St::Checking { list: l }, E::Checked { list, unchanged }) if l == list => {
                if unchanged {
                    self.st = St::Placing;
                    Step::Place
                } else {
                    Step::Changed(self.again())
                }
            }
            (_, E::Checked { .. }) => Step::Nothing,
            // "Listed: chunks of the latest list go out on marked streams".
            (st, E::Marked { list }) => {
                if st == St::Listed && self.latest(list) {
                    self.marked = Some(list);
                }
                Step::Nothing
            }
            // "Placing: a send fails: nothing".
            (St::Placing, E::SendFailed { .. }) => Step::Nothing,
            (_, E::SendFailed { end, .. }) => match end {
                SendEnd::Changed => Step::Retry(self.again()),
                SendEnd::Failed => {
                    self.st = St::GivenUp;
                    Step::GiveUp
                }
            },
            // "Placing: FileAck DONE".
            (St::Placing, E::Ack(AckEnd::Done)) => {
                self.st = St::Placed;
                Step::Placed
            }
            // "Listed: FileAck DONE after the latest list's marked streams".
            (St::Listed, E::Ack(AckEnd::Done)) if self.marked.is_some_and(|l| self.latest(l)) => {
                self.st = St::Placed;
                Step::Placed
            }
            // "Any but an end: FileAck DONE before PlaceVerdict said to place".
            (_, E::Ack(AckEnd::Done)) => Step::Unplaced,
            (_, E::Ack(AckEnd::HashMismatch)) => Step::Retry(self.again()),
            (_, E::Ack(AckEnd::WriteError)) => {
                self.st = St::Failed;
                Step::Failed
            }
        }
    }
}

fn hash_end() -> impl Strategy<Value = HashEnd> {
    prop_oneof![
        6 => Just(HashEnd::Hashed),
        1 => Just(HashEnd::TooLong),
        2 => Just(HashEnd::Changed),
        1 => Just(HashEnd::Failed),
    ]
}

fn send_end() -> impl Strategy<Value = SendEnd> {
    prop_oneof![Just(SendEnd::Changed), Just(SendEnd::Failed)]
}

fn ack_end() -> impl Strategy<Value = AckEnd> {
    prop_oneof![
        Just(AckEnd::Done),
        Just(AckEnd::HashMismatch),
        Just(AckEnd::WriteError)
    ]
}

impl ReferenceStateMachine for Book {
    type State = Book;
    type Transition = Event;

    fn init_state() -> BoxedStrategy<Book> {
        any::<bool>()
            .prop_map(|spent| Book {
                st: St::Hashing,
                gen: 0,
                left: if spent { 0 } else { MAX_RETRIES },
                sent: 0,
                sent_gen: None,
                asked: None,
                marked: None,
                expect: Step::Nothing,
            })
            .boxed()
    }

    /// Each event, and more often those that fit the state: the hash of
    /// the current generation while hashing, the list's room while it
    /// waits, a request or `MayPlace` about the latest list once it is
    /// out, the checks' result while they run, the ack once placing.
    fn transitions(b: &Book) -> BoxedStrategy<Event> {
        let (gen, sent) = (b.gen, b.sent);
        let older_gen = 0..=gen;
        let lists = 0..=sent + 1;
        let fit: BoxedStrategy<Event> = match b.st {
            St::Hashing => hash_end()
                .prop_map(move |end| Event::Hashed { gen, end })
                .boxed(),
            St::WaitingForRoom => Just(Event::ListSent).boxed(),
            St::Listed => prop_oneof![
                Just(Event::Need { list: sent }),
                Just(Event::MayPlace { list: sent }),
                Just(Event::Marked { list: sent }),
                Just(Event::Ack(AckEnd::Done)),
            ]
            .boxed(),
            St::Checking { list } => any::<bool>()
                .prop_map(move |unchanged| Event::Checked { list, unchanged })
                .boxed(),
            St::Placing => Just(Event::Ack(AckEnd::Done)).boxed(),
            St::Placed | St::Failed | St::GivenUp => Just(Event::Need { list: sent }).boxed(),
        };
        prop_oneof![
            12 => fit,
            1 => (older_gen.clone(), hash_end()).prop_map(|(gen, end)| Event::Hashed { gen, end }),
            1 => lists.clone().prop_map(|list| Event::Need { list }),
            1 => lists.clone().prop_map(|list| Event::MayPlace { list }),
            1 => lists.clone().prop_map(|list| Event::Marked { list }),
            1 => (lists, any::<bool>()).prop_map(|(list, unchanged)| Event::Checked { list, unchanged }),
            2 => (older_gen, send_end()).prop_map(|(gen, end)| Event::SendFailed { gen, end }),
            1 => ack_end().prop_map(Event::Ack),
        ]
        .boxed()
    }

    /// A list goes out only after it waited for room: the sender drops a
    /// queued list when it retries, and withdraws one already sent.
    fn preconditions(b: &Book, ev: &Event) -> bool {
        match ev {
            Event::ListSent => b.st == St::WaitingForRoom,
            _ => true,
        }
    }

    fn apply(mut b: Book, ev: &Event) -> Book {
        b.expect = b.row(*ev);
        b
    }
}

/// The machine, and what it has said so far.
struct Sut {
    m: SendFile,
    /// The session ended on a protocol error: nothing more is stepped.
    over: bool,
    rehashes: u32,
    queued_for: Vec<u32>,
    served: u32,
    places: u32,
    placed: bool,
    last: Step,
}

impl StateMachineTest for Book {
    type SystemUnderTest = Sut;
    type Reference = Book;

    fn init_test(b: &Book) -> Sut {
        Sut {
            m: SendFile::new(b.left == 0),
            over: false,
            rehashes: 0,
            queued_for: Vec::new(),
            served: 0,
            places: 0,
            placed: false,
            last: Step::Nothing,
        }
    }

    fn apply(mut s: Sut, b: &Book, ev: Event) -> Sut {
        if s.over {
            return s;
        }
        let before = s.m.clone();
        let step = s.m.step(ev);
        assert_eq!(step, b.expect, "{ev:?} in {before:?}");
        assert_eq!(s.m.st(), b.st, "{ev:?} in {before:?}");
        match step {
            Step::Retry(Retry::Rehash { .. }) | Step::Changed(Retry::Rehash { .. }) => {
                s.rehashes += 1;
            }
            Step::Queue => s.queued_for.push(s.m.gen()),
            Step::Serve => s.served += 1,
            Step::Place => s.places += 1,
            Step::Placed => s.placed = true,
            Step::Unsent | Step::Repeated | Step::Unplaced => {
                // A protocol error moves nothing; the session ends.
                assert_eq!(s.m, before);
                s.over = true;
            }
            _ => {}
        }
        s.last = step;
        s
    }

    fn check_invariants(s: &Sut, _: &Book) {
        // One retry at most, and each a new generation.
        assert!(s.rehashes <= MAX_RETRIES);
        assert_eq!(s.m.gen(), s.rehashes);
        // A list is queued once per generation.
        let mut q = s.queued_for.clone();
        q.dedup();
        assert_eq!(q, s.queued_for, "a generation queued twice");
        // The receiver is let place a file at most once per generation, and
        // never more often than it was listed.
        assert!(s.places <= s.m.lists_sent());
        // A file placed stays placed.
        if s.placed {
            assert_eq!(s.m.st(), St::Placed);
        }
        // Nothing is served before a list went out.
        if s.m.lists_sent() == 0 {
            assert_eq!(s.served, 0);
        }
        // Checking is always about the last list sent.
        if let St::Checking { list } = s.m.st() {
            assert_eq!(list, s.m.lists_sent());
        }
    }
}

prop_state_machine! {
    #[test]
    fn a_file_follows_the_book(sequential 1..40 => Book);
}
