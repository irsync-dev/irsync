//! The session on the receiver as a state machine (ADR-0061): the rows of
//! "The session on the receiver" in the book's protocol chapter that decide
//! where the session stands. [`begin`] makes the Starting decision;
//! [`RecvSession::step`] moves from Planning to Transferring, runs a waiting
//! `--delete-before` pass, and from Transferring on hands over to the
//! end-of-session checks ([`EndChecks`]) until Finishing. The receiver walks,
//! plans, deletes, stores and sends.
//!
//! The planner's own rows (a file that needs data, `--delete-during`) and the
//! listing stream's (a listing out of order, a stream that ends early) are
//! theirs; the files in flight are counted by the receiver, which says when
//! none is left ([`Event::Idle`]).

use super::{EndChecks, Event as CheckEvent, Step as CheckStep};

/// How the session starts (Starting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Begin {
    /// Resumed, and the stored plan is complete: no listings; the files not
    /// done are asked for (Transferring).
    ResumePlan,
    /// Both sides list, and the planner plans (Planning). A resumed session
    /// skips the files placed earlier.
    Plan,
}

/// The Starting decision: `resumed` a stored session whose plan is
/// `stored_complete`. A stored plan holds no deletion candidates
/// (`--delete*`), and a dry run stores nothing worth resuming: both list
/// afresh.
pub(in super::super) fn begin(
    resumed: bool,
    stored_complete: bool,
    delete: bool,
    dry_run: bool,
) -> Begin {
    if resumed && stored_complete && !delete && !dry_run {
        Begin::ResumePlan
    } else {
        Begin::Plan
    }
}

/// Where the session stands. Starting is [`begin`]; the end-of-session checks
/// (Re-checking to Links checked) are in [`EndChecks`], from Transferring on;
/// Done and Failed end the receiver's loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum St {
    Planning,
    Transferring,
    Finishing,
}

/// The receiver's session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct RecvSession {
    st: St,
    /// The planner has finished (or a stored plan stands in for it).
    planner_done: bool,
    /// The sender's `ListingEnd` is in (or no listing comes).
    listed: bool,
    /// A `--delete-before` pass waits for the sender's `ListingEnd`.
    delete_before: bool,
    checks: EndChecks,
}

/// What arrives or finishes, as the book's "When" column names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Event {
    /// A complete stored plan was taken up ([`Begin::ResumePlan`]).
    Resumed,
    /// The sender's `ListingEnd`.
    ListingEnd,
    /// The planner has finished.
    PlannerFinished,
    /// `--delete-before`: both listings are merged; the pass is ready.
    DeleteBeforeReady,
    /// Nothing is in flight or waiting.
    Idle,
    /// A frame of the end-of-session checks.
    Check(CheckEvent),
}

/// What the receiver must do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Step {
    Nothing,
    /// Run the waiting `--delete-before` pass (`delete_before`), then store
    /// the plan as complete (`mark_complete`, Transferring).
    Run {
        delete_before: bool,
        mark_complete: bool,
    },
    /// Send `Recheck` (Re-checking).
    SendRecheck,
    /// Send the `CheckLink`s (Checking links).
    AskLinks,
    /// Make the links, run the last passes and send `SessionDone`
    /// (Finishing).
    Finish,
    /// The frame belongs to the check under way: handle it.
    Take,
    /// The session fails.
    ProtocolError(&'static str),
}

impl RecvSession {
    /// Planning; `paranoid` and `links` as for [`EndChecks::new`].
    pub(in super::super) fn new(paranoid: bool, links: bool) -> RecvSession {
        RecvSession {
            st: St::Planning,
            planner_done: false,
            listed: false,
            delete_before: false,
            checks: EndChecks::new(paranoid, links),
        }
    }

    pub(in super::super) fn st(&self) -> St {
        self.st
    }

    /// The sender's `ListingEnd` is in.
    pub(in super::super) fn listed(&self) -> bool {
        self.listed
    }

    /// One move.
    pub(in super::super) fn step(&mut self, ev: Event) -> Step {
        match ev {
            Event::Resumed => {
                self.planner_done = true;
                self.listed = true;
                self.st = St::Transferring;
                Step::Nothing
            }
            Event::ListingEnd => {
                self.listed = true;
                let delete_before = std::mem::take(&mut self.delete_before);
                self.run(delete_before)
            }
            Event::PlannerFinished => {
                self.planner_done = true;
                self.run(false)
            }
            Event::DeleteBeforeReady if self.listed => self.run(true),
            Event::DeleteBeforeReady => {
                self.delete_before = true;
                Step::Nothing
            }
            Event::Idle if self.st == St::Transferring => {
                match self.checks.step(CheckEvent::Idle) {
                    CheckStep::SendRecheck => Step::SendRecheck,
                    CheckStep::AskLinks => Step::AskLinks,
                    CheckStep::Finish => {
                        self.st = St::Finishing;
                        Step::Finish
                    }
                    _ => Step::Nothing,
                }
            }
            // Still planning, or finishing already.
            Event::Idle => Step::Nothing,
            Event::Check(ev) => match self.checks.step(ev) {
                CheckStep::ProtocolError(why) => Step::ProtocolError(why),
                _ => Step::Take,
            },
        }
    }

    /// [`Self::step`] for a frame of the end-of-session checks: `Ok` to
    /// handle it, or the protocol error.
    pub(in super::super) fn take(&mut self, ev: CheckEvent) -> anyhow::Result<()> {
        match self.step(Event::Check(ev)) {
            Step::ProtocolError(why) => anyhow::bail!("protocol error: {why}"),
            _ => Ok(()),
        }
    }

    /// "`ListingEnd` and the planner has finished, in either order: stores
    /// the plan as complete": Transferring.
    fn run(&mut self, delete_before: bool) -> Step {
        let mark_complete = self.st == St::Planning && self.planner_done && self.listed;
        if mark_complete {
            self.st = St::Transferring;
        }
        if delete_before || mark_complete {
            Step::Run {
                delete_before,
                mark_complete,
            }
        } else {
            Step::Nothing
        }
    }
}
