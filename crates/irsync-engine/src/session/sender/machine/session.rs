//! The session on the sender as a state machine (ADR-0062): the rows of
//! "The session on the sender" in the book's protocol chapter.
//! [`SendSession::step`] takes each frame that moves the session (the
//! receiver's listing, `PlanItem`, `Recheck`, `CheckLink`, `CheckLinksEnd`,
//! `SessionDone`) and says what to do; the sender walks, hashes, re-checks
//! and checks links. Files have their own machine, in [`super`]; what a
//! frame carries (a path too long, a link check without a stat) is checked
//! where it is read.

/// Whether this side lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Mode {
    /// A resumed connection: the receiver's first word decides.
    Undecided,
    /// The walk streams the listing.
    Listing,
    /// The receiver resumes its stored plan: no walk.
    FromPlan,
}

/// `--paranoid`'s final re-check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Recheck {
    /// Without `--paranoid`.
    Off,
    /// Not asked for yet.
    Due,
    /// `Recheck` is in: Re-checking.
    Running,
    /// `RecheckDone` went out: Re-checked.
    Done,
}

/// `-H`'s link check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Links {
    /// Without `-H`.
    Off,
    /// No `CheckLink` yet.
    Open,
    /// Checking links.
    Checking,
    /// `CheckLinksEnd` is in: Links ended.
    Ended,
    /// `LinksChecked` went out: Links checked.
    Checked,
}

/// A frame from the receiver that moves the session, or one this side
/// sends that does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Frame {
    /// Its listing: a first entry, or its `ListingEnd`.
    Listing,
    Plan,
    Recheck,
    CheckLink,
    CheckLinksEnd,
    /// `idle`: no file is in flight on this side.
    SessionDone {
        idle: bool,
    },
    /// This side's `RecheckDone` goes out.
    RecheckDone,
    /// This side's `LinksChecked` goes out.
    LinksChecked,
}

/// What the sender must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Step {
    Nothing,
    /// Start the walk and stream the listing.
    List,
    /// Handle the frame. `resume`: first end the listing half empty, as
    /// the receiver resumes its stored plan.
    Take {
        resume: bool,
    },
    /// Take the receiver's totals: the session is Done.
    Finish,
    /// The session fails.
    ProtocolError(&'static str),
}

/// The sender's session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct SendSession {
    mode: Mode,
    recheck: Recheck,
    links: Links,
    done: bool,
}

impl SendSession {
    /// A new session lists at once (start with [`Step::List`]); a resumed
    /// one waits for the receiver. `paranoid` and `links`: `--paranoid`
    /// and `-H`.
    pub(in super::super) fn new(resumed: bool, paranoid: bool, links: bool) -> SendSession {
        SendSession {
            mode: if resumed {
                Mode::Undecided
            } else {
                Mode::Listing
            },
            recheck: if paranoid { Recheck::Due } else { Recheck::Off },
            links: if links { Links::Open } else { Links::Off },
            done: false,
        }
    }

    pub(in super::super) fn mode(&self) -> Mode {
        self.mode
    }

    /// One move.
    pub(in super::super) fn step(&mut self, frame: Frame) -> Step {
        if self.done {
            return Step::Nothing;
        }
        match frame {
            Frame::Listing if self.mode == Mode::Undecided => {
                self.mode = Mode::Listing;
                Step::List
            }
            Frame::Listing => Step::Nothing,
            Frame::Plan => self.take(),
            Frame::Recheck => match self.recheck {
                Recheck::Off => Step::ProtocolError("Recheck without --paranoid"),
                Recheck::Running | Recheck::Done => Step::ProtocolError("a second Recheck"),
                Recheck::Due => {
                    self.recheck = Recheck::Running;
                    self.take()
                }
            },
            Frame::CheckLink => match self.links {
                Links::Off => Step::ProtocolError("CheckLink without -H"),
                Links::Ended | Links::Checked => {
                    Step::ProtocolError("CheckLink after CheckLinksEnd")
                }
                // The receiver checks links after the re-check: a file
                // it sends again may be a link's target.
                _ if self.rechecking() => Step::ProtocolError("CheckLink before RecheckDone"),
                Links::Open | Links::Checking => {
                    self.links = Links::Checking;
                    self.take()
                }
            },
            Frame::CheckLinksEnd => match self.links {
                Links::Off => Step::ProtocolError("CheckLinksEnd without -H"),
                Links::Ended | Links::Checked => Step::ProtocolError("a second CheckLinksEnd"),
                _ if self.rechecking() => Step::ProtocolError("CheckLinksEnd before RecheckDone"),
                Links::Open | Links::Checking => {
                    self.links = Links::Ended;
                    self.take()
                }
            },
            Frame::SessionDone { .. } if self.recheck == Recheck::Due => {
                Step::ProtocolError("SessionDone without the final re-check (--paranoid)")
            }
            Frame::SessionDone { .. } if self.recheck == Recheck::Running => {
                Step::ProtocolError("SessionDone before RecheckDone (--paranoid)")
            }
            Frame::SessionDone { .. } if matches!(self.links, Links::Open | Links::Checking) => {
                Step::ProtocolError("SessionDone without the link check (-H)")
            }
            Frame::SessionDone { .. } if self.links == Links::Ended => {
                Step::ProtocolError("SessionDone before LinksChecked (-H)")
            }
            Frame::SessionDone { idle: false } => {
                Step::ProtocolError("SessionDone with files in flight")
            }
            Frame::SessionDone { idle: true } => {
                self.done = true;
                Step::Finish
            }
            Frame::RecheckDone => {
                debug_assert_eq!(self.recheck, Recheck::Running);
                self.recheck = Recheck::Done;
                Step::Nothing
            }
            Frame::LinksChecked => {
                debug_assert_eq!(self.links, Links::Ended);
                self.links = Links::Checked;
                Step::Nothing
            }
        }
    }

    /// `Recheck` is due or running: its `RecheckDone` has not gone out.
    fn rechecking(&self) -> bool {
        matches!(self.recheck, Recheck::Due | Recheck::Running)
    }

    /// Handle the frame; undecided, the receiver resumes its stored plan.
    fn take(&mut self) -> Step {
        let resume = self.mode == Mode::Undecided;
        if resume {
            self.mode = Mode::FromPlan;
        }
        Step::Take { resume }
    }
}

#[cfg(test)]
mod model;

/// The rows of "The session on the sender", one test per row or two.
#[cfg(test)]
mod tests {
    use super::*;

    const DONE: Frame = Frame::SessionDone { idle: true };

    #[test]
    fn a_new_session_lists_and_a_resumed_one_waits() {
        assert_eq!(SendSession::new(false, false, false).mode(), Mode::Listing);
        assert_eq!(SendSession::new(true, false, false).mode(), Mode::Undecided);
    }

    #[test]
    fn the_receivers_listing_first_starts_the_walk() {
        let mut s = SendSession::new(true, false, false);
        assert_eq!(s.step(Frame::Listing), Step::List);
        assert_eq!(s.mode(), Mode::Listing);
        // Once: its ListingEnd later changes nothing.
        assert_eq!(s.step(Frame::Listing), Step::Nothing);
    }

    #[test]
    fn a_plan_item_or_a_check_first_resumes_the_stored_plan() {
        for frame in [
            Frame::Plan,
            Frame::Recheck,
            Frame::CheckLink,
            Frame::CheckLinksEnd,
        ] {
            // With --paranoid, links come after the re-check.
            let paranoid = frame == Frame::Recheck;
            let mut s = SendSession::new(true, paranoid, true);
            assert_eq!(s.step(frame), Step::Take { resume: true }, "{frame:?}");
            assert_eq!(s.mode(), Mode::FromPlan);
            assert_eq!(s.step(Frame::Plan), Step::Take { resume: false });
            // A listing frame after that decides nothing.
            assert_eq!(s.step(Frame::Listing), Step::Nothing);
            assert_eq!(s.mode(), Mode::FromPlan);
        }
    }

    #[test]
    fn plan_items_are_taken_while_listing() {
        let mut s = SendSession::new(false, false, false);
        assert_eq!(s.step(Frame::Plan), Step::Take { resume: false });
        assert_eq!(s.mode(), Mode::Listing);
    }

    #[test]
    fn the_first_recheck_with_paranoid_starts_the_final_recheck() {
        let mut s = SendSession::new(false, true, false);
        assert_eq!(s.step(Frame::Recheck), Step::Take { resume: false });
        assert_eq!(s.recheck, Recheck::Running);
        // Files are still served.
        assert_eq!(s.step(Frame::Plan), Step::Take { resume: false });
    }

    #[test]
    fn check_link_with_h_checks_links_and_check_links_end_ends_them() {
        let mut s = SendSession::new(false, false, true);
        assert_eq!(s.step(Frame::CheckLink), Step::Take { resume: false });
        assert_eq!(s.links, Links::Checking);
        assert_eq!(s.step(Frame::CheckLink), Step::Take { resume: false });
        assert_eq!(s.step(Frame::CheckLinksEnd), Step::Take { resume: false });
        assert_eq!(s.links, Links::Ended);
        // Links ended needs no CheckLink first.
        let mut s = SendSession::new(false, false, true);
        assert_eq!(s.step(Frame::CheckLinksEnd), Step::Take { resume: false });
    }

    #[test]
    fn a_recheck_without_paranoid_or_a_second_is_a_protocol_error() {
        let mut s = SendSession::new(false, false, false);
        assert_eq!(
            s.step(Frame::Recheck),
            Step::ProtocolError("Recheck without --paranoid")
        );
        let mut s = SendSession::new(false, true, false);
        s.step(Frame::Recheck);
        let before = s.clone();
        assert_eq!(
            s.step(Frame::Recheck),
            Step::ProtocolError("a second Recheck")
        );
        assert_eq!(s, before);
    }

    #[test]
    fn link_frames_without_h_after_the_end_or_twice_are_protocol_errors() {
        let mut s = SendSession::new(false, false, false);
        assert_eq!(
            s.step(Frame::CheckLink),
            Step::ProtocolError("CheckLink without -H")
        );
        assert_eq!(
            s.step(Frame::CheckLinksEnd),
            Step::ProtocolError("CheckLinksEnd without -H")
        );
        let mut s = SendSession::new(false, false, true);
        s.step(Frame::CheckLinksEnd);
        assert_eq!(
            s.step(Frame::CheckLink),
            Step::ProtocolError("CheckLink after CheckLinksEnd")
        );
        assert_eq!(
            s.step(Frame::CheckLinksEnd),
            Step::ProtocolError("a second CheckLinksEnd")
        );
    }

    #[test]
    fn a_protocol_error_while_undecided_decides_nothing() {
        let mut s = SendSession::new(true, false, false);
        assert!(matches!(s.step(Frame::Recheck), Step::ProtocolError(_)));
        assert_eq!(s.mode(), Mode::Undecided);
    }

    #[test]
    fn session_done_before_the_recheck_or_the_link_check_is_a_protocol_error() {
        let mut s = SendSession::new(false, true, false);
        assert_eq!(
            s.step(DONE),
            Step::ProtocolError("SessionDone without the final re-check (--paranoid)")
        );
        for checks in [&[][..], &[Frame::CheckLink][..]] {
            let mut s = SendSession::new(false, false, true);
            for f in checks {
                s.step(*f);
            }
            assert_eq!(
                s.step(DONE),
                Step::ProtocolError("SessionDone without the link check (-H)")
            );
        }
    }

    #[test]
    fn session_done_ends_the_session_in_any_state() {
        for resumed in [false, true] {
            let mut s = SendSession::new(resumed, false, false);
            assert_eq!(s.step(DONE), Step::Finish);
        }
        let mut s = SendSession::new(false, true, true);
        for f in [
            Frame::Recheck,
            Frame::RecheckDone,
            Frame::CheckLinksEnd,
            Frame::LinksChecked,
        ] {
            s.step(f);
        }
        assert_eq!(s.step(DONE), Step::Finish);
        // Done: nothing more moves.
        assert_eq!(s.step(Frame::Plan), Step::Nothing);
    }

    /// #823: the receiver asks about links once `RecheckDone` is in.
    #[test]
    fn link_frames_before_recheck_done_are_protocol_errors() {
        for checks in [&[][..], &[Frame::Recheck][..]] {
            let mut s = SendSession::new(false, true, true);
            for f in checks {
                s.step(*f);
            }
            assert_eq!(
                s.step(Frame::CheckLink),
                Step::ProtocolError("CheckLink before RecheckDone")
            );
            assert_eq!(
                s.step(Frame::CheckLinksEnd),
                Step::ProtocolError("CheckLinksEnd before RecheckDone")
            );
        }
        let mut s = SendSession::new(false, true, true);
        s.step(Frame::Recheck);
        s.step(Frame::RecheckDone);
        assert_eq!(s.step(Frame::CheckLink), Step::Take { resume: false });
    }

    /// #823: the receiver ends the session once it has every answer and
    /// nothing is in flight.
    #[test]
    fn session_done_before_the_answers_or_with_files_in_flight_is_a_protocol_error() {
        let mut s = SendSession::new(false, true, false);
        s.step(Frame::Recheck);
        assert_eq!(
            s.step(DONE),
            Step::ProtocolError("SessionDone before RecheckDone (--paranoid)")
        );
        let mut s = SendSession::new(false, false, true);
        s.step(Frame::CheckLinksEnd);
        assert_eq!(
            s.step(DONE),
            Step::ProtocolError("SessionDone before LinksChecked (-H)")
        );
        let mut s = SendSession::new(false, false, false);
        let before = s.clone();
        assert_eq!(
            s.step(Frame::SessionDone { idle: false }),
            Step::ProtocolError("SessionDone with files in flight")
        );
        assert_eq!(s, before);
    }
}
