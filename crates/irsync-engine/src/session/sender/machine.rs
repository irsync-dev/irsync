//! A file on the sender as a state machine (ADR-0061): the table "A file on
//! the sender" in the book's protocol chapter. [`SendFile::step`] takes what
//! arrived or finished for the file and says what to do; the sender hashes,
//! queues and sends lists, sends chunks, runs the checks before placing and
//! sends the frames. What the session refuses before a file is in flight
//! (a `PlanItem` it cannot take, a frame without a status) is the
//! session's; a file the sender no longer holds is at an end.

use super::MAX_RETRIES;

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
