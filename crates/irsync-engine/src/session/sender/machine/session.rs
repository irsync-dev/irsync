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
}

/// A frame from the receiver that moves the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum Frame {
    /// Its listing: a first entry, or its `ListingEnd`.
    Listing,
    Plan,
    Recheck,
    CheckLink,
    CheckLinksEnd,
    SessionDone,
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
                Recheck::Running => Step::ProtocolError("a second Recheck"),
                Recheck::Due => {
                    self.recheck = Recheck::Running;
                    self.take()
                }
            },
            Frame::CheckLink => match self.links {
                Links::Off => Step::ProtocolError("CheckLink without -H"),
                Links::Ended => Step::ProtocolError("CheckLink after CheckLinksEnd"),
                Links::Open | Links::Checking => {
                    self.links = Links::Checking;
                    self.take()
                }
            },
            Frame::CheckLinksEnd => match self.links {
                Links::Off => Step::ProtocolError("CheckLinksEnd without -H"),
                Links::Ended => Step::ProtocolError("a second CheckLinksEnd"),
                Links::Open | Links::Checking => {
                    self.links = Links::Ended;
                    self.take()
                }
            },
            Frame::SessionDone if self.recheck == Recheck::Due => {
                Step::ProtocolError("SessionDone without the final re-check (--paranoid)")
            }
            Frame::SessionDone if matches!(self.links, Links::Open | Links::Checking) => {
                Step::ProtocolError("SessionDone without the link check (-H)")
            }
            Frame::SessionDone => {
                self.done = true;
                Step::Finish
            }
        }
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
