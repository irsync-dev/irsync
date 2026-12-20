//! A property test of [`SendSession`] (ADR-0062): random sequences of the
//! receiver's frames go through the machine and through a model of the
//! rows of "The session on the sender" in `book/src/reference/protocol.md`,
//! written from the table, and the two must agree on every step.
//! Invariants on what the machine said are checked without the model.

use proptest::prelude::*;
use proptest_state_machine::{prop_state_machine, ReferenceStateMachine, StateMachineTest};

use super::{Frame, Mode, SendSession, Step};

/// The book's view of the session.
#[derive(Debug, Clone)]
struct Book {
    paranoid: bool,
    hard_links: bool,
    resumed: bool,
    /// Undecided, listing (the walk started), or from the plan.
    decided: Option<bool>,
    rechecked: bool,
    /// Our `RecheckDone` went out.
    recheck_done: bool,
    links_asked: bool,
    links_ended: bool,
    /// Our `LinksChecked` went out.
    links_checked: bool,
    done: bool,
    failed: bool,
    expect: Step,
}

impl Book {
    /// The table, row by row.
    fn row(&mut self, f: Frame) -> Step {
        if self.done || self.failed {
            return Step::Nothing;
        }
        // "Any state": the protocol errors, before anything moves.
        let error = match f {
            Frame::Recheck if !self.paranoid => Some("Recheck without --paranoid"),
            Frame::Recheck if self.rechecked => Some("a second Recheck"),
            Frame::CheckLink if !self.hard_links => Some("CheckLink without -H"),
            Frame::CheckLink if self.links_ended => Some("CheckLink after CheckLinksEnd"),
            Frame::CheckLink if self.paranoid && !self.recheck_done => {
                Some("CheckLink before RecheckDone")
            }
            Frame::CheckLinksEnd if !self.hard_links => Some("CheckLinksEnd without -H"),
            Frame::CheckLinksEnd if self.links_ended => Some("a second CheckLinksEnd"),
            Frame::CheckLinksEnd if self.paranoid && !self.recheck_done => {
                Some("CheckLinksEnd before RecheckDone")
            }
            Frame::SessionDone { .. } if self.paranoid && !self.rechecked => {
                Some("SessionDone without the final re-check (--paranoid)")
            }
            Frame::SessionDone { .. } if self.paranoid && !self.recheck_done => {
                Some("SessionDone before RecheckDone (--paranoid)")
            }
            Frame::SessionDone { .. } if self.hard_links && !self.links_ended => {
                Some("SessionDone without the link check (-H)")
            }
            Frame::SessionDone { .. } if self.hard_links && !self.links_checked => {
                Some("SessionDone before LinksChecked (-H)")
            }
            Frame::SessionDone { idle: false } => Some("SessionDone with files in flight"),
            _ => None,
        };
        if let Some(why) = error {
            self.failed = true;
            return Step::ProtocolError(why);
        }
        match f {
            // "Undecided: the receiver's first listing frame: starts its walk".
            Frame::Listing if self.decided.is_none() => {
                self.decided = Some(true);
                Step::List
            }
            Frame::Listing => Step::Nothing,
            // What this side sends: generated only once its check is over.
            Frame::RecheckDone => {
                self.recheck_done = true;
                Step::Nothing
            }
            Frame::LinksChecked => {
                self.links_checked = true;
                Step::Nothing
            }
            Frame::SessionDone { .. } => {
                self.done = true;
                Step::Finish
            }
            // "Undecided: PlanItem, Recheck, CheckLink or CheckLinksEnd
            // comes first: ends its listing half empty, then handles the
            // frame".
            f => {
                let resume = self.decided.is_none();
                if resume {
                    self.decided = Some(false);
                }
                match f {
                    Frame::Recheck => self.rechecked = true,
                    Frame::CheckLink => self.links_asked = true,
                    Frame::CheckLinksEnd => self.links_ended = true,
                    _ => {}
                }
                Step::Take { resume }
            }
        }
    }

    fn mode(&self) -> Mode {
        match self.decided {
            None => Mode::Undecided,
            Some(true) => Mode::Listing,
            Some(false) => Mode::FromPlan,
        }
    }
}

/// The receiver's frames, and this side's `RecheckDone` and
/// `LinksChecked` once the check they end runs.
fn frame(b: &Book) -> BoxedStrategy<Frame> {
    let mut arms: Vec<(u32, BoxedStrategy<Frame>)> = vec![
        (3, Just(Frame::Listing).boxed()),
        (4, Just(Frame::Plan).boxed()),
        (2, Just(Frame::Recheck).boxed()),
        (3, Just(Frame::CheckLink).boxed()),
        (2, Just(Frame::CheckLinksEnd).boxed()),
        (
            2,
            any::<bool>()
                .prop_map(|idle| Frame::SessionDone { idle })
                .boxed(),
        ),
    ];
    let live = !b.done && !b.failed;
    if live && b.rechecked && !b.recheck_done {
        arms.push((3, Just(Frame::RecheckDone).boxed()));
    }
    if live && b.links_ended && !b.links_checked {
        arms.push((3, Just(Frame::LinksChecked).boxed()));
    }
    proptest::strategy::Union::new_weighted(arms).boxed()
}

impl ReferenceStateMachine for Book {
    type State = Book;
    type Transition = Frame;

    fn init_state() -> BoxedStrategy<Book> {
        (any::<bool>(), any::<bool>(), any::<bool>())
            .prop_map(|(paranoid, hard_links, resumed)| Book {
                paranoid,
                hard_links,
                resumed,
                decided: (!resumed).then_some(true),
                rechecked: false,
                recheck_done: false,
                links_asked: false,
                links_ended: false,
                links_checked: false,
                done: false,
                failed: false,
                expect: Step::Nothing,
            })
            .boxed()
    }

    fn transitions(b: &Book) -> BoxedStrategy<Frame> {
        frame(b)
    }

    fn preconditions(b: &Book, f: &Frame) -> bool {
        let live = !b.done && !b.failed;
        match f {
            Frame::RecheckDone => live && b.rechecked && !b.recheck_done,
            Frame::LinksChecked => live && b.links_ended && !b.links_checked,
            _ => true,
        }
    }

    fn apply(mut b: Book, f: &Frame) -> Book {
        b.expect = b.row(*f);
        b
    }
}

/// The machine, and what it said so far.
struct Sut {
    s: SendSession,
    over: bool,
    lists: u32,
    resumes: u32,
    finished: u32,
}

impl StateMachineTest for Book {
    type SystemUnderTest = Sut;
    type Reference = Book;

    fn init_test(b: &Book) -> Sut {
        Sut {
            s: SendSession::new(b.resumed, b.paranoid, b.hard_links),
            over: false,
            lists: u32::from(!b.resumed),
            resumes: 0,
            finished: 0,
        }
    }

    fn apply(mut s: Sut, b: &Book, f: Frame) -> Sut {
        if s.over {
            return s;
        }
        let before = s.s.clone();
        let step = s.s.step(f);
        assert_eq!(step, b.expect, "{f:?} in {before:?}");
        assert_eq!(s.s.mode(), b.mode(), "{f:?} in {before:?}");
        match step {
            Step::List => s.lists += 1,
            Step::Take { resume: true } => s.resumes += 1,
            Step::Finish => s.finished += 1,
            Step::ProtocolError(_) => {
                // Nothing moved; the session ends.
                assert_eq!(s.s, before);
                s.over = true;
            }
            _ => {}
        }
        s
    }

    fn check_invariants(s: &Sut, _: &Book) {
        // The sender decides once: it walks, or it follows the plan.
        assert!(s.lists + s.resumes <= 1);
        if s.s.mode() == Mode::Undecided {
            assert_eq!(s.lists + s.resumes, 0);
        }
        assert!(s.finished <= 1);
    }
}

prop_state_machine! {
    #[test]
    fn the_session_follows_the_book(sequential 1..20 => Book);
}
