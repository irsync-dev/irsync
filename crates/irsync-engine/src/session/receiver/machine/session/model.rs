//! A property test of [`RecvSession`] (ADR-0062): random orders of the
//! listing's end, the planner's, a `--delete-before` pass, idle moments and
//! the end-of-session checks' frames go through the machine. Its answers are
//! checked against rules stated from the book's table ("The session on the
//! receiver" in `book/src/reference/protocol.md`), not against a second
//! machine: the checks themselves have their model in [`super::super::model`].

use proptest::prelude::*;
use proptest_state_machine::{prop_state_machine, ReferenceStateMachine, StateMachineTest};

use super::{begin, Begin, CheckEvent, Event, RecvSession, St, Step};

/// What can still happen, and the session's options.
#[derive(Debug, Clone)]
struct Plan {
    paranoid: bool,
    links: bool,
    /// `--delete-before`.
    delete_before: bool,
    resumed: bool,
    listing_ended: bool,
    planner_finished: bool,
    delete_ready: bool,
}

#[derive(Debug, Clone)]
enum Tr {
    ListingEnd,
    PlannerFinished,
    DeleteBeforeReady,
    Idle,
    Check(CheckEvent),
}

struct Gen;

impl ReferenceStateMachine for Gen {
    type State = Plan;
    type Transition = Tr;

    fn init_state() -> BoxedStrategy<Plan> {
        (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>())
            .prop_map(|(paranoid, links, delete_before, stored)| {
                // A stored plan is taken up only without --delete*.
                let resumed = begin(stored, stored, delete_before, false) == Begin::ResumePlan;
                Plan {
                    paranoid,
                    links,
                    delete_before,
                    resumed,
                    listing_ended: resumed,
                    planner_finished: resumed,
                    delete_ready: false,
                }
            })
            .boxed()
    }

    /// Only what can still happen (see `preconditions`), so that few
    /// draws are thrown away.
    fn transitions(p: &Plan) -> BoxedStrategy<Tr> {
        let mut arms: Vec<(u32, BoxedStrategy<Tr>)> = vec![
            (4, Just(Tr::Idle).boxed()),
            (1, Just(Tr::Check(CheckEvent::RecheckChanged)).boxed()),
            (2, Just(Tr::Check(CheckEvent::RecheckDone)).boxed()),
            (1, Just(Tr::Check(CheckEvent::LinkChanged)).boxed()),
            (2, Just(Tr::Check(CheckEvent::LinksChecked)).boxed()),
        ];
        let can = |t: Tr| Self::preconditions(p, &t).then_some(t);
        for (w, t) in [
            (2, Tr::ListingEnd),
            (2, Tr::PlannerFinished),
            (1, Tr::DeleteBeforeReady),
        ] {
            if let Some(t) = can(t) {
                arms.push((w, Just(t).boxed()));
            }
        }
        proptest::strategy::Union::new_weighted(arms).boxed()
    }

    /// Each happens at most once, as the listing reader and the planner
    /// make sure; a `--delete-before` pass comes from the planner, before
    /// it finishes.
    fn preconditions(p: &Plan, t: &Tr) -> bool {
        match t {
            Tr::ListingEnd => !p.listing_ended,
            Tr::PlannerFinished => !p.planner_finished,
            Tr::DeleteBeforeReady => p.delete_before && !p.delete_ready && !p.planner_finished,
            Tr::Idle | Tr::Check(_) => true,
        }
    }

    fn apply(mut p: Plan, t: &Tr) -> Plan {
        match t {
            Tr::ListingEnd => p.listing_ended = true,
            Tr::PlannerFinished => p.planner_finished = true,
            Tr::DeleteBeforeReady => p.delete_ready = true,
            Tr::Idle | Tr::Check(_) => {}
        }
        p
    }
}

/// The machine, and what it has said so far.
struct Sut {
    s: RecvSession,
    failed: bool,
    listed: bool,
    planned: bool,
    ready: bool,
    deleted: u32,
    completed: u32,
    rechecks: u32,
    recheck_done: bool,
    link_asks: u32,
    links_done: bool,
    finished: u32,
}

impl StateMachineTest for Gen {
    type SystemUnderTest = Sut;
    type Reference = Gen;

    fn init_test(p: &Plan) -> Sut {
        let mut s = RecvSession::new(p.paranoid, p.links);
        if p.resumed {
            assert_eq!(s.step(Event::Resumed), Step::Nothing);
        }
        Sut {
            s,
            failed: false,
            listed: p.resumed,
            planned: p.resumed,
            ready: false,
            deleted: 0,
            completed: u32::from(p.resumed),
            rechecks: 0,
            recheck_done: false,
            link_asks: 0,
            links_done: false,
            finished: 0,
        }
    }

    fn apply(mut s: Sut, _: &Plan, t: Tr) -> Sut {
        if s.failed {
            return s;
        }
        let ev = match t {
            Tr::ListingEnd => {
                s.listed = true;
                Event::ListingEnd
            }
            Tr::PlannerFinished => {
                s.planned = true;
                Event::PlannerFinished
            }
            Tr::DeleteBeforeReady => {
                s.ready = true;
                Event::DeleteBeforeReady
            }
            Tr::Idle => Event::Idle,
            Tr::Check(c) => Event::Check(c),
        };
        let before = s.s.clone();
        let step = s.s.step(ev);
        match step {
            Step::Run {
                delete_before,
                mark_complete,
            } => {
                assert!(delete_before || mark_complete, "an empty Run");
                if delete_before {
                    // "Waits for the sender's ListingEnd, then deletes."
                    assert!(s.listed && s.ready, "deleted before ListingEnd");
                    s.deleted += 1;
                }
                if mark_complete {
                    // "ListingEnd and the planner has finished, in either
                    // order."
                    assert!(s.listed && s.planned, "complete too early");
                    s.completed += 1;
                }
            }
            Step::SendRecheck => s.rechecks += 1,
            Step::AskLinks => s.link_asks += 1,
            Step::Finish => s.finished += 1,
            Step::Take => {
                if let Event::Check(CheckEvent::RecheckDone) = ev {
                    s.recheck_done = true;
                }
                if let Event::Check(CheckEvent::LinksChecked) = ev {
                    s.links_done = true;
                }
            }
            Step::ProtocolError(_) => {
                // The session fails; nothing moved.
                assert_eq!(s.s, before);
                s.failed = true;
            }
            Step::Nothing => {}
        }
        s
    }

    fn check_invariants(s: &Sut, p: &Plan) {
        // The plan is stored as complete once, and only once both are in.
        assert!(s.completed <= 1);
        if s.listed && s.planned {
            assert_eq!(s.completed, 1, "both in, plan not complete");
            assert_ne!(s.s.st(), St::Planning);
        } else {
            assert_eq!(s.s.st(), St::Planning);
        }
        // A --delete-before pass runs once, after ListingEnd.
        assert!(s.deleted <= 1);
        if p.delete_before && s.ready && s.listed {
            assert_eq!(s.deleted, 1, "the pass never ran");
        }
        // Each check at most once, in order, and only when it is on.
        assert!(s.rechecks <= u32::from(p.paranoid));
        assert!(s.link_asks <= u32::from(p.links));
        if s.link_asks > 0 && p.paranoid {
            assert!(s.recheck_done);
        }
        // Finishing once, only when every path is planned and every check
        // it runs is over.
        assert!(s.finished <= 1);
        if s.finished == 1 {
            assert!(s.listed && s.planned);
            assert!(!p.paranoid || s.recheck_done);
            assert!(!p.links || s.links_done);
            assert_eq!(s.s.st(), St::Finishing);
        }
    }
}

prop_state_machine! {
    #[test]
    fn the_session_follows_the_book(sequential 1..30 => Gen);
}
