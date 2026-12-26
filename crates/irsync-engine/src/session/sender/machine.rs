//! A file on the sender as a state machine (ADR-0062): the table "A file on
//! the sender" in the book's protocol chapter. [`SendFile::step`] takes what
//! arrived or finished for the file and says what to do; the sender hashes,
//! queues and sends lists, sends chunks, runs the checks before placing and
//! sends the frames. What the session refuses before a file is in flight
//! (a `PlanItem` it cannot take, a frame without a status) is the
//! session's; a file the sender no longer holds is at an end.

use super::MAX_RETRIES;

pub(super) mod session;

/// Where a file stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum St {
    /// The file (or its `APPEND` tail) is being hashed.
    Hashing,
    /// The chunk list is ready and waits for room on the receiver.
    WaitingForRoom,
    /// The chunk list went out; chunks are sent as they are asked for.
    Listed,
    /// The checks before placing run, for chunk list `list`.
    Checking { list: u32 },
    /// `PlaceVerdict`, unchanged, went out: only the receiver's ack is left.
    Placing,
    /// End: `FileAck` `DONE`.
    Placed,
    /// End: `FileAck` `WRITE_ERROR`.
    Failed,
    /// End: `SourceError` went out.
    GivenUp,
}

/// How a hash ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum HashEnd {
    /// The list fits in the room a connection has.
    Hashed,
    /// The list is longer than all the room a connection has.
    TooLong,
    /// The file changed while it was hashed.
    Changed,
    /// Unreadable, gone, or no longer a regular file.
    Failed,
}

/// How a send failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SendEnd {
    /// It found the file changed.
    Changed,
    /// A read error, or the receiver stopped a stream with an error.
    Failed,
}

/// The receiver's `FileAck`, by its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum AckEnd {
    Done,
    HashMismatch,
    WriteError,
}

/// What arrives or finishes for the file, as the book's "When" column
/// names it. `gen` is the generation a task ran for: one of an older
/// generation (before a retry) is late.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Event {
    Hashed {
        gen: u32,
        end: HashEnd,
    },
    /// The list's start went out (`ChunkListStart`): it had room.
    ListSent,
    /// `NeedChunks` about chunk list `list`.
    Need {
        list: u32,
    },
    /// `MayPlace` about chunk list `list`.
    MayPlace {
        list: u32,
    },
    /// The checks before placing for chunk list `list` are done.
    Checked {
        list: u32,
        unchanged: bool,
    },
    SendFailed {
        gen: u32,
        end: SendEnd,
    },
    /// Chunks of chunk list `list` go out on streams that end with the
    /// mark that the source is unchanged: the receiver may place the file
    /// on those marks, without `MayPlace`.
    Marked {
        list: u32,
    },
    Ack(AckEnd),
}

/// After a change or a hash mismatch: the file's one retry, or the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Retry {
    /// Hash it again, from a fresh stat. `listed`: a list was made for
    /// the old hash; one still queued is dropped, one sent is withdrawn
    /// (`WithdrawChunkList`).
    Rehash { listed: bool },
    /// The retry is spent: send `SourceError`.
    GiveUp,
}

/// What the sender must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Step {
    /// Nothing: late, or nothing to do.
    Nothing,
    /// Queue the chunk list until the receiver has room for it.
    Queue,
    /// Send the chunks asked for.
    Serve,
    /// Drop the request (and the bases before it): it is about another list.
    Drop,
    /// Start the checks before placing.
    Check,
    /// Send `PlaceVerdict`, changed, and nothing else.
    Stale,
    /// Send `PlaceVerdict`, unchanged.
    Place,
    /// Retry, or give up (see [`Retry`]).
    Retry(Retry),
    /// Send `PlaceVerdict`, changed, then retry or give up.
    Changed(Retry),
    /// Send `SourceError`: the file cannot be read.
    GiveUp,
    /// Count the file placed and store it as done.
    Placed,
    /// Report the receiver's write error.
    Failed,
    /// Protocol error: about a chunk list never sent.
    Unsent,
    /// Protocol error: a second `MayPlace` for the same list.
    Repeated,
    /// Protocol error: `FileAck` `DONE` before `PlaceVerdict` or the
    /// streams' marks said to place the file.
    Unplaced,
}

/// A file the receiver asked for, from its `PlanItem` on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct SendFile {
    st: St,
    /// Bumped by every retry: what a task of an older one reports is late.
    gen: u32,
    retries: u32,
    /// Chunk lists sent for the file on this connection, counted as the
    /// receiver counts them (`MayPlace.gen`, `NeedChunks.list`): the
    /// number of the last.
    lists_sent: u32,
    /// The generation whose list went out last.
    listed_gen: Option<u32>,
    /// The last chunk list whose `MayPlace` was taken up for checks.
    answered: Option<u32>,
    /// The last chunk list whose chunks went out on marked streams.
    marked: Option<u32>,
}

impl SendFile {
    /// Hashing, for a new `PlanItem`; `spent`: planned again after
    /// `RecheckChanged`, with no retry left.
    pub(super) fn new(spent: bool) -> SendFile {
        SendFile {
            st: St::Hashing,
            gen: 0,
            retries: if spent { MAX_RETRIES } else { 0 },
            lists_sent: 0,
            listed_gen: None,
            answered: None,
            marked: None,
        }
    }

    pub(super) fn st(&self) -> St {
        self.st
    }

    /// The current generation.
    pub(super) fn gen(&self) -> u32 {
        self.gen
    }

    pub(super) fn lists_sent(&self) -> u32 {
        self.lists_sent
    }

    fn ended(&self) -> bool {
        matches!(self.st, St::Placed | St::Failed | St::GivenUp)
    }

    /// Whether chunk list `list` is the file's latest: the last sent, of
    /// the current generation (no retry under way).
    fn current(&self, list: u32) -> bool {
        list == self.lists_sent && self.listed_gen == Some(self.gen) && self.st != St::Hashing
    }

    /// One move.
    pub(super) fn step(&mut self, ev: Event) -> Step {
        if self.ended() {
            // A file at an end ignores what still arrives about it; a
            // `MayPlace` is answered, so the receiver stops waiting.
            return match ev {
                Event::MayPlace { .. } => Step::Stale,
                _ => Step::Nothing,
            };
        }
        match ev {
            Event::Hashed { gen, .. } if gen != self.gen || self.st != St::Hashing => Step::Nothing,
            Event::Hashed { end, .. } => match end {
                HashEnd::Hashed => {
                    self.st = St::WaitingForRoom;
                    Step::Queue
                }
                HashEnd::Changed => Step::Retry(self.retry()),
                HashEnd::TooLong | HashEnd::Failed => self.give_up(),
            },
            Event::ListSent => {
                // Counted in any state, as the receiver counts it; only a
                // list that waited for room moves the file on.
                self.lists_sent += 1;
                self.listed_gen = Some(self.gen);
                if self.st == St::WaitingForRoom {
                    self.st = St::Listed;
                }
                Step::Nothing
            }
            Event::Need { list } if list > self.lists_sent => Step::Unsent,
            Event::Need { list } if !self.current(list) => Step::Drop,
            Event::Need { .. } => Step::Serve,
            Event::MayPlace { list } if list > self.lists_sent => Step::Unsent,
            Event::MayPlace { list } if self.answered == Some(list) => Step::Repeated,
            Event::MayPlace { list } if !self.current(list) => Step::Stale,
            Event::MayPlace { list } => {
                self.answered = Some(list);
                self.st = St::Checking { list };
                Step::Check
            }
            Event::Checked { list, unchanged } if self.st == (St::Checking { list }) => {
                if unchanged {
                    self.st = St::Placing;
                    Step::Place
                } else {
                    Step::Changed(self.retry())
                }
            }
            // Answered already, by a retry.
            Event::Checked { .. } => Step::Nothing,
            Event::SendFailed { gen, .. } if gen != self.gen => Step::Nothing,
            // The receiver has every chunk verified.
            Event::SendFailed { .. } if self.st == St::Placing => Step::Nothing,
            Event::SendFailed { end, .. } => match end {
                SendEnd::Changed => Step::Retry(self.retry()),
                SendEnd::Failed => self.give_up(),
            },
            Event::Marked { list } => {
                if self.st == St::Listed && self.current(list) {
                    self.marked = Some(list);
                }
                Step::Nothing
            }
            // The receiver places only on our word (#823): our verdict, or
            // the marks at the end of the latest list's streams.
            Event::Ack(AckEnd::Done)
                if self.st == St::Listed && self.marked.is_some_and(|l| self.current(l)) =>
            {
                self.st = St::Placed;
                Step::Placed
            }
            Event::Ack(AckEnd::Done) if self.st != St::Placing => Step::Unplaced,
            Event::Ack(AckEnd::Done) => {
                self.st = St::Placed;
                Step::Placed
            }
            Event::Ack(AckEnd::HashMismatch) => Step::Retry(self.retry()),
            Event::Ack(AckEnd::WriteError) => {
                self.st = St::Failed;
                Step::Failed
            }
        }
    }

    fn give_up(&mut self) -> Step {
        self.st = St::GivenUp;
        Step::GiveUp
    }

    /// The file's one retry: back to Hashing under a new generation, or,
    /// spent, Given up.
    fn retry(&mut self) -> Retry {
        if self.retries >= MAX_RETRIES {
            self.st = St::GivenUp;
            return Retry::GiveUp;
        }
        let listed = self.st != St::Hashing;
        self.retries += 1;
        self.gen += 1;
        self.st = St::Hashing;
        Retry::Rehash { listed }
    }
}

#[cfg(test)]
mod model;

/// The rows of "A file on the sender", one test per row or two.
#[cfg(test)]
mod tests {
    use super::*;

    fn hashed(m: &mut SendFile) -> Step {
        let gen = m.gen;
        m.step(Event::Hashed {
            gen,
            end: HashEnd::Hashed,
        })
    }

    /// List 1 sent, of generation 0.
    fn listed() -> SendFile {
        let mut m = SendFile::new(false);
        hashed(&mut m);
        m.step(Event::ListSent);
        assert_eq!(m.st(), St::Listed);
        m
    }

    fn checking() -> SendFile {
        let mut m = listed();
        assert_eq!(m.step(Event::MayPlace { list: 1 }), Step::Check);
        m
    }

    fn placing() -> SendFile {
        let mut m = checking();
        assert_eq!(
            m.step(Event::Checked {
                list: 1,
                unchanged: true
            }),
            Step::Place
        );
        m
    }

    fn changed(gen: u32) -> Event {
        Event::SendFailed {
            gen,
            end: SendEnd::Changed,
        }
    }

    #[test]
    fn a_plan_item_starts_hashing() {
        let m = SendFile::new(false);
        assert_eq!((m.st(), m.gen(), m.lists_sent()), (St::Hashing, 0, 0));
    }

    #[test]
    fn a_file_planned_again_after_recheck_changed_has_no_retry_left() {
        let mut m = SendFile::new(true);
        let ev = Event::Hashed {
            gen: 0,
            end: HashEnd::Changed,
        };
        assert_eq!(m.step(ev), Step::Retry(Retry::GiveUp));
        assert_eq!(m.st(), St::GivenUp);
    }

    #[test]
    fn a_hash_done_queues_the_list_and_room_sends_it() {
        let mut m = SendFile::new(false);
        assert_eq!(hashed(&mut m), Step::Queue);
        assert_eq!(m.st(), St::WaitingForRoom);
        assert_eq!(m.step(Event::ListSent), Step::Nothing);
        assert_eq!((m.st(), m.lists_sent()), (St::Listed, 1));
    }

    #[test]
    fn a_list_beyond_all_the_room_or_a_failed_hash_gives_up() {
        for end in [HashEnd::TooLong, HashEnd::Failed] {
            let mut m = SendFile::new(false);
            assert_eq!(m.step(Event::Hashed { gen: 0, end }), Step::GiveUp);
            assert_eq!(m.st(), St::GivenUp);
        }
    }

    #[test]
    fn a_file_changed_while_hashed_is_hashed_again_once() {
        let mut m = SendFile::new(false);
        let ev = |gen| Event::Hashed {
            gen,
            end: HashEnd::Changed,
        };
        assert_eq!(m.step(ev(0)), Step::Retry(Retry::Rehash { listed: false }));
        assert_eq!((m.st(), m.gen()), (St::Hashing, 1));
        assert_eq!(m.step(ev(1)), Step::Retry(Retry::GiveUp));
        assert_eq!(m.st(), St::GivenUp);
    }

    #[test]
    fn a_need_about_the_latest_list_is_served() {
        let mut m = listed();
        assert_eq!(m.step(Event::Need { list: 1 }), Step::Serve);
        assert_eq!(m.st(), St::Listed);
    }

    #[test]
    fn a_send_that_finds_the_file_changed_or_a_hash_mismatch_retries_once() {
        for ev in [changed(0), Event::Ack(AckEnd::HashMismatch)] {
            let mut m = listed();
            assert_eq!(m.step(ev), Step::Retry(Retry::Rehash { listed: true }));
            assert_eq!((m.st(), m.gen()), (St::Hashing, 1));
            hashed(&mut m);
            m.step(Event::ListSent);
            let again = match ev {
                Event::SendFailed { end, .. } => Event::SendFailed { gen: 1, end },
                ev => ev,
            };
            assert_eq!(m.step(again), Step::Retry(Retry::GiveUp));
            assert_eq!(m.st(), St::GivenUp);
        }
    }

    #[test]
    fn a_send_that_fails_otherwise_gives_up() {
        let mut m = listed();
        let ev = Event::SendFailed {
            gen: 0,
            end: SendEnd::Failed,
        };
        assert_eq!(m.step(ev), Step::GiveUp);
        assert_eq!(m.st(), St::GivenUp);
    }

    #[test]
    fn may_place_about_the_latest_list_starts_the_checks() {
        let m = checking();
        assert_eq!(m.st(), St::Checking { list: 1 });
    }

    #[test]
    fn the_checks_place_an_unchanged_source() {
        assert_eq!(placing().st(), St::Placing);
    }

    #[test]
    fn the_checks_find_the_source_changed_retry_left_or_spent() {
        let mut m = checking();
        let ev = |list| Event::Checked {
            list,
            unchanged: false,
        };
        assert_eq!(m.step(ev(1)), Step::Changed(Retry::Rehash { listed: true }));
        assert_eq!(m.st(), St::Hashing);
        hashed(&mut m);
        m.step(Event::ListSent);
        assert_eq!(m.step(Event::MayPlace { list: 2 }), Step::Check);
        assert_eq!(m.step(ev(2)), Step::Changed(Retry::GiveUp));
        assert_eq!(m.st(), St::GivenUp);
    }

    #[test]
    fn a_send_that_finds_the_file_changed_while_checking_retries() {
        let mut m = checking();
        assert_eq!(
            m.step(changed(0)),
            Step::Retry(Retry::Rehash { listed: true })
        );
        // The checks' own result is late now.
        let ev = Event::Checked {
            list: 1,
            unchanged: true,
        };
        assert_eq!(m.step(ev), Step::Nothing);
        assert_eq!(m.st(), St::Hashing);
    }

    #[test]
    fn a_second_may_place_for_the_same_list_is_a_protocol_error() {
        for mut m in [checking(), placing()] {
            let st = m.st();
            assert_eq!(m.step(Event::MayPlace { list: 1 }), Step::Repeated);
            assert_eq!(m.st(), st);
        }
    }

    #[test]
    fn placing_ends_at_file_ack_done() {
        let mut m = placing();
        assert_eq!(m.step(Event::Ack(AckEnd::Done)), Step::Placed);
        assert_eq!(m.st(), St::Placed);
    }

    #[test]
    fn a_send_failing_while_placing_changes_nothing() {
        let mut m = placing();
        for end in [SendEnd::Changed, SendEnd::Failed] {
            assert_eq!(m.step(Event::SendFailed { gen: 0, end }), Step::Nothing);
        }
        assert_eq!(m.st(), St::Placing);
    }

    #[test]
    fn need_or_may_place_about_an_older_list_or_during_a_retry_is_dropped() {
        // During a retry: list 1 is the latest sent, of generation 0.
        let mut m = listed();
        m.step(changed(0));
        assert_eq!(m.step(Event::Need { list: 1 }), Step::Drop);
        assert_eq!(m.step(Event::MayPlace { list: 1 }), Step::Stale);
        hashed(&mut m);
        assert_eq!(m.step(Event::Need { list: 1 }), Step::Drop);
        assert_eq!(m.step(Event::MayPlace { list: 1 }), Step::Stale);
        // List 2 went out: list 1 is older.
        m.step(Event::ListSent);
        assert_eq!(m.step(Event::Need { list: 1 }), Step::Drop);
        assert_eq!(m.step(Event::MayPlace { list: 1 }), Step::Stale);
        // No new retry.
        assert_eq!((m.st(), m.gen()), (St::Listed, 1));
    }

    #[test]
    fn a_write_error_fails_the_file_in_any_state() {
        let hashing = SendFile::new(false);
        let mut waiting = SendFile::new(false);
        hashed(&mut waiting);
        for mut m in [hashing, waiting, listed(), checking(), placing()] {
            assert_eq!(m.step(Event::Ack(AckEnd::WriteError)), Step::Failed);
            assert_eq!(m.st(), St::Failed);
        }
    }

    #[test]
    fn a_list_never_sent_is_a_protocol_error() {
        let mut m = SendFile::new(false);
        assert_eq!(m.step(Event::Need { list: 1 }), Step::Unsent);
        assert_eq!(m.step(Event::MayPlace { list: 1 }), Step::Unsent);
        let mut m = listed();
        assert_eq!(m.step(Event::Need { list: 2 }), Step::Unsent);
        assert_eq!(m.step(Event::MayPlace { list: 2 }), Step::Unsent);
    }

    #[test]
    fn may_place_for_a_file_at_an_end_is_answered_changed() {
        let mut m = SendFile::new(false);
        m.step(Event::Hashed {
            gen: 0,
            end: HashEnd::Failed,
        });
        assert_eq!(m.step(Event::MayPlace { list: 1 }), Step::Stale);
    }

    #[test]
    fn anything_else_about_a_file_at_an_end_is_ignored() {
        let mut ended = Vec::new();
        let mut m = placing();
        m.step(Event::Ack(AckEnd::Done));
        ended.push(m);
        let mut m = listed();
        m.step(Event::Ack(AckEnd::WriteError));
        ended.push(m);
        let mut m = listed();
        m.step(Event::SendFailed {
            gen: 0,
            end: SendEnd::Failed,
        });
        ended.push(m);
        for mut m in ended {
            let before = m.clone();
            for ev in [
                Event::Need { list: 1 },
                Event::Ack(AckEnd::Done),
                Event::Ack(AckEnd::HashMismatch),
                Event::Ack(AckEnd::WriteError),
                Event::Hashed {
                    gen: 0,
                    end: HashEnd::Hashed,
                },
                changed(0),
                Event::Checked {
                    list: 1,
                    unchanged: true,
                },
            ] {
                assert_eq!(m.step(ev), Step::Nothing, "{ev:?}");
                assert_eq!(m, before);
            }
        }
    }

    #[test]
    fn a_task_of_an_older_generation_is_late() {
        let mut m = listed();
        m.step(changed(0));
        let late_hash = Event::Hashed {
            gen: 0,
            end: HashEnd::Failed,
        };
        assert_eq!(m.step(late_hash), Step::Nothing);
        assert_eq!(m.step(changed(0)), Step::Nothing);
        assert_eq!((m.st(), m.gen()), (St::Hashing, 1));
    }

    #[test]
    fn a_retry_while_the_list_waits_for_room_drops_it() {
        let mut m = SendFile::new(false);
        hashed(&mut m);
        assert_eq!(
            m.step(Event::Ack(AckEnd::HashMismatch)),
            Step::Retry(Retry::Rehash { listed: true })
        );
    }
    /// #823: the receiver places only on our word, so `FileAck DONE`
    /// before `PlaceVerdict` is a protocol error, and moves nothing.
    #[test]
    fn file_ack_done_before_the_verdict_is_a_protocol_error() {
        for mut m in [SendFile::new(false), listed()] {
            let before = m.clone();
            assert_eq!(m.step(Event::Ack(AckEnd::Done)), Step::Unplaced);
            assert_eq!(m, before);
        }
    }
}
