//! The receiver's end-of-session checks as a state machine (ADR-0061): the
//! rows of "The session on the receiver" in the book's protocol chapter that
//! run once nothing is in flight: `--paranoid`'s final re-check, then `-H`'s
//! link check, then Finishing. [`EndChecks::step`] decides which comes next
//! and whether a frame of either check may arrive now; the receiver sends
//! the frames, plans files again and makes the links.
//!
//! The machine needs no time: nothing in these rows waits on a clock.
//!
//! A file on the receiver is a machine of its own, in [`file`].

pub(super) mod file;

/// Where one check stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Check {
    /// Not in this session.
    Off,
    /// Asked for once nothing is in flight.
    Due,
    /// Asked; the sender's answers are to come.
    Asked,
    /// The sender's last answer is in.
    Done,
}

impl Check {
    fn new(on: bool) -> Check {
        if on {
            Check::Due
        } else {
            Check::Off
        }
    }
}

/// The receiver's two end-of-session checks: `--paranoid`'s re-check
/// (Re-checking, Re-checked) and `-H`'s link check (Checking links, Links
/// checked).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct EndChecks {
    recheck: Check,
    links: Check,
}

/// What arrives or finishes, as the book's "When" column names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Event {
    /// Every path is planned, and nothing is in flight or waiting.
    Idle,
    RecheckChanged,
    RecheckDone,
    LinkChanged,
    LinksChecked,
}

/// What the receiver must do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Step {
    /// Send `Recheck` (Re-checking).
    SendRecheck,
    /// Send a `CheckLink` for each link, then `CheckLinksEnd` (Checking
    /// links).
    AskLinks,
    /// A check is under way: wait for the sender.
    Wait,
    /// No check is due: make the links and end the session (Finishing).
    Finish,
    /// The frame belongs to the check under way: handle it.
    Take,
    /// The frame came outside its check.
    ProtocolError(&'static str),
}

impl EndChecks {
    /// `paranoid`: `--paranoid`, not on a dry run; `links`: `-H`, not on a
    /// dry run.
    pub(super) fn new(paranoid: bool, links: bool) -> EndChecks {
        EndChecks {
            recheck: Check::new(paranoid),
            links: Check::new(links),
        }
    }

    /// One move.
    pub(super) fn step(&mut self, ev: Event) -> Step {
        match ev {
            Event::Idle => self.idle(),
            Event::RecheckChanged => {
                take(self.recheck, "RecheckChanged outside the final re-check")
            }
            Event::RecheckDone => {
                finish(&mut self.recheck, "RecheckDone outside the final re-check")
            }
            Event::LinkChanged => take(self.links, "LinkChanged outside the link check"),
            Event::LinksChecked => finish(&mut self.links, "LinksChecked outside the link check"),
        }
    }

    /// [`Self::step`] for a frame of a check: `Ok` to handle it, or the
    /// protocol error.
    pub(super) fn take(&mut self, ev: Event) -> anyhow::Result<()> {
        match self.step(ev) {
            Step::ProtocolError(why) => anyhow::bail!("protocol error: {why}"),
            _ => Ok(()),
        }
    }

    fn idle(&mut self) -> Step {
        match self.recheck {
            Check::Due => {
                self.recheck = Check::Asked;
                return Step::SendRecheck;
            }
            Check::Asked => return Step::Wait,
            Check::Off | Check::Done => {}
        }
        // After the re-check: a file it sent again may be a link target.
        match self.links {
            Check::Due => {
                self.links = Check::Asked;
                Step::AskLinks
            }
            Check::Asked => Step::Wait,
            Check::Off | Check::Done => Step::Finish,
        }
    }
}

/// A frame of a check that may come any number of times while it runs.
fn take(check: Check, outside: &'static str) -> Step {
    if check == Check::Asked {
        Step::Take
    } else {
        Step::ProtocolError(outside)
    }
}

/// A check's last frame.
fn finish(check: &mut Check, outside: &'static str) -> Step {
    let step = take(*check, outside);
    if step == Step::Take {
        *check = Check::Done;
    }
    step
}

#[cfg(test)]
mod model;

/// The rows of "The session on the receiver" from Transferring on, one test
/// per row or two.
#[cfg(test)]
mod tests {
    use super::*;

    const RECHECK_OUTSIDE: Step = Step::ProtocolError("RecheckChanged outside the final re-check");
    const RECHECK_DONE_OUTSIDE: Step =
        Step::ProtocolError("RecheckDone outside the final re-check");
    const LINK_OUTSIDE: Step = Step::ProtocolError("LinkChanged outside the link check");
    const LINKS_DONE_OUTSIDE: Step = Step::ProtocolError("LinksChecked outside the link check");

    #[test]
    fn without_either_check_an_idle_session_finishes() {
        let mut c = EndChecks::new(false, false);
        assert_eq!(c.step(Event::Idle), Step::Finish);
        // Asked again, the answer stays.
        assert_eq!(c.step(Event::Idle), Step::Finish);
    }

    #[test]
    fn paranoid_sends_recheck_once_and_waits_for_recheck_done() {
        let mut c = EndChecks::new(true, false);
        assert_eq!(c.step(Event::Idle), Step::SendRecheck);
        // Re-checking: files it plans again run, and the session waits.
        assert_eq!(c.step(Event::Idle), Step::Wait);
        assert_eq!(c.step(Event::RecheckChanged), Step::Take);
        assert_eq!(c.step(Event::RecheckChanged), Step::Take);
        assert_eq!(c.step(Event::Idle), Step::Wait);
        assert_eq!(c.step(Event::RecheckDone), Step::Take);
        // Re-checked: once the files it sent again are done.
        assert_eq!(c.step(Event::Idle), Step::Finish);
    }

    #[test]
    fn hard_links_send_check_links_once_and_wait_for_links_checked() {
        let mut c = EndChecks::new(false, true);
        assert_eq!(c.step(Event::Idle), Step::AskLinks);
        assert_eq!(c.step(Event::Idle), Step::Wait);
        assert_eq!(c.step(Event::LinkChanged), Step::Take);
        assert_eq!(c.step(Event::LinksChecked), Step::Take);
        assert_eq!(c.step(Event::Idle), Step::Finish);
    }

    #[test]
    fn the_link_check_comes_after_the_recheck() {
        let mut c = EndChecks::new(true, true);
        assert_eq!(c.step(Event::Idle), Step::SendRecheck);
        assert_eq!(c.step(Event::RecheckDone), Step::Take);
        // Re-checked, links not checked yet.
        assert_eq!(c.step(Event::Idle), Step::AskLinks);
        assert_eq!(c.step(Event::LinksChecked), Step::Take);
        assert_eq!(c.step(Event::Idle), Step::Finish);
    }

    #[test]
    fn recheck_frames_outside_re_checking_are_protocol_errors() {
        // Without --paranoid, before Recheck, and after RecheckDone.
        for paranoid in [false, true] {
            let mut c = EndChecks::new(paranoid, true);
            assert_eq!(c.step(Event::RecheckChanged), RECHECK_OUTSIDE);
            assert_eq!(c.step(Event::RecheckDone), RECHECK_DONE_OUTSIDE);
        }
        let mut c = EndChecks::new(true, true);
        c.step(Event::Idle);
        assert_eq!(c.step(Event::RecheckDone), Step::Take);
        assert_eq!(c.step(Event::RecheckChanged), RECHECK_OUTSIDE);
        assert_eq!(c.step(Event::RecheckDone), RECHECK_DONE_OUTSIDE);
        // In Checking links too.
        assert_eq!(c.step(Event::Idle), Step::AskLinks);
        assert_eq!(c.step(Event::RecheckChanged), RECHECK_OUTSIDE);
    }

    #[test]
    fn link_frames_outside_checking_links_are_protocol_errors() {
        // Without -H, before the link check, in Re-checking, and after
        // LinksChecked.
        let mut c = EndChecks::new(false, false);
        assert_eq!(c.step(Event::LinkChanged), LINK_OUTSIDE);
        assert_eq!(c.step(Event::LinksChecked), LINKS_DONE_OUTSIDE);
        let mut c = EndChecks::new(true, true);
        assert_eq!(c.step(Event::LinkChanged), LINK_OUTSIDE);
        assert_eq!(c.step(Event::Idle), Step::SendRecheck);
        assert_eq!(c.step(Event::LinkChanged), LINK_OUTSIDE);
        assert_eq!(c.step(Event::LinksChecked), LINKS_DONE_OUTSIDE);
        c.step(Event::RecheckDone);
        assert_eq!(c.step(Event::Idle), Step::AskLinks);
        assert_eq!(c.step(Event::LinksChecked), Step::Take);
        assert_eq!(c.step(Event::LinkChanged), LINK_OUTSIDE);
        assert_eq!(c.step(Event::LinksChecked), LINKS_DONE_OUTSIDE);
    }

    #[test]
    fn a_protocol_error_changes_nothing() {
        let mut c = EndChecks::new(true, true);
        let before = c.clone();
        assert_eq!(c.step(Event::LinksChecked), LINKS_DONE_OUTSIDE);
        assert_eq!(c, before);
    }

    #[test]
    fn take_turns_a_protocol_error_into_an_error() {
        let mut c = EndChecks::new(false, false);
        let e = c.take(Event::RecheckDone).unwrap_err();
        assert_eq!(
            e.to_string(),
            "protocol error: RecheckDone outside the final re-check"
        );
        let mut c = EndChecks::new(false, true);
        c.step(Event::Idle);
        assert!(c.take(Event::LinkChanged).is_ok());
    }
}
