//! A property test of [`EndChecks`] (ADR-0062): random sequences of the
//! events at the end of a session go through the machine and through a model
//! written from the book's rows ("The session on the receiver" in
//! `book/src/reference/protocol.md`, from Transferring on). After every event
//! the two must give the same answer, and the machine must keep its
//! invariants.

use proptest::prelude::*;
use proptest_state_machine::{prop_state_machine, ReferenceStateMachine, StateMachineTest};

use super::{EndChecks, Event, Step};

/// The book's states from Transferring on, as the table names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Transferring,
    Rechecking,
    Rechecked,
    CheckingLinks,
    LinksChecked,
    Finishing,
}

#[derive(Debug, Clone)]
struct Model {
    paranoid: bool,
    hard_links: bool,
    state: State,
    expected: Option<Step>,
}

impl Model {
    /// "Nothing in flight or waiting": the rows that send `Recheck`, the
    /// `CheckLink`s, or move on to Finishing.
    fn idle(&mut self) -> Step {
        use State::*;
        match self.state {
            Transferring if self.paranoid => {
                self.state = Rechecking;
                Step::SendRecheck
            }
            Transferring | Rechecked if self.hard_links => {
                self.state = CheckingLinks;
                Step::AskLinks
            }
            Transferring | Rechecked | LinksChecked | Finishing => {
                self.state = Finishing;
                Step::Finish
            }
            Rechecking | CheckingLinks => Step::Wait,
        }
    }

    fn frame(&mut self, ev: Event) -> Step {
        use State::*;
        // "RecheckChanged or RecheckDone outside Re-checking; LinkChanged or
        // LinksChecked outside Checking links: protocol error."
        match (self.state, ev) {
            (Rechecking, Event::RecheckChanged) | (CheckingLinks, Event::LinkChanged) => Step::Take,
            (Rechecking, Event::RecheckDone) => {
                self.state = Rechecked;
                Step::Take
            }
            (CheckingLinks, Event::LinksChecked) => {
                self.state = LinksChecked;
                Step::Take
            }
            (_, Event::RecheckChanged) => {
                Step::ProtocolError("RecheckChanged outside the final re-check")
            }
            (_, Event::RecheckDone) => {
                Step::ProtocolError("RecheckDone outside the final re-check")
            }
            (_, Event::LinkChanged) => Step::ProtocolError("LinkChanged outside the link check"),
            (_, Event::LinksChecked) => Step::ProtocolError("LinksChecked outside the link check"),
            (_, Event::Idle) => unreachable!("not a frame"),
        }
    }
}

struct Book;

impl ReferenceStateMachine for Book {
    type State = Model;
    type Transition = Event;

    fn init_state() -> BoxedStrategy<Model> {
        (any::<bool>(), any::<bool>())
            .prop_map(|(paranoid, hard_links)| Model {
                paranoid,
                hard_links,
                state: State::Transferring,
                expected: None,
            })
            .boxed()
    }

    fn transitions(_: &Model) -> BoxedStrategy<Event> {
        prop_oneof![
            3 => Just(Event::Idle),
            1 => Just(Event::RecheckChanged),
            1 => Just(Event::RecheckDone),
            1 => Just(Event::LinkChanged),
            1 => Just(Event::LinksChecked),
        ]
        .boxed()
    }

    fn apply(mut m: Model, ev: &Event) -> Model {
        m.expected = Some(match ev {
            Event::Idle => m.idle(),
            frame => m.frame(*frame),
        });
        m
    }
}

/// The machine, and what it has answered so far.
struct Sut {
    checks: EndChecks,
    paranoid: bool,
    hard_links: bool,
    rechecks: u32,
    link_asks: u32,
    recheck_done: bool,
    links_done: bool,
    last: Option<Step>,
}

impl StateMachineTest for Book {
    type SystemUnderTest = Sut;
    type Reference = Book;

    fn init_test(m: &Model) -> Sut {
        Sut {
            checks: EndChecks::new(m.paranoid, m.hard_links),
            paranoid: m.paranoid,
            hard_links: m.hard_links,
            rechecks: 0,
            link_asks: 0,
            recheck_done: false,
            links_done: false,
            last: None,
        }
    }

    fn apply(mut s: Sut, m: &Model, ev: Event) -> Sut {
        let before = s.checks.clone();
        let step = s.checks.step(ev);
        assert_eq!(Some(step), m.expected, "the machine and the book disagree");
        match (ev, step) {
            (_, Step::SendRecheck) => s.rechecks += 1,
            (_, Step::AskLinks) => s.link_asks += 1,
            (Event::RecheckDone, Step::Take) => s.recheck_done = true,
            (Event::LinksChecked, Step::Take) => s.links_done = true,
            // A protocol error ends the session; it moves nothing.
            (_, Step::ProtocolError(_)) => assert_eq!(s.checks, before),
            _ => {}
        }
        s.last = Some(step);
        s
    }

    /// Stated without the model.
    fn check_invariants(s: &Sut, _: &Model) {
        // Each check is asked for at most once, and only when it is on.
        assert!(
            s.rechecks <= u32::from(s.paranoid),
            "Recheck sent {} times",
            s.rechecks
        );
        assert!(
            s.link_asks <= u32::from(s.hard_links),
            "links asked {} times",
            s.link_asks
        );
        // The link check comes after the re-check is over.
        if s.link_asks > 0 && s.paranoid {
            assert!(s.recheck_done, "links asked before RecheckDone");
        }
        // The session finishes only once every check it runs is over.
        if s.last == Some(Step::Finish) {
            assert!(!s.paranoid || s.recheck_done, "finished before RecheckDone");
            assert!(
                !s.hard_links || s.links_done,
                "finished before LinksChecked"
            );
        }
    }
}

prop_state_machine! {
    #[test]
    fn the_end_checks_follow_the_book(sequential 1..30 => Book);
}
