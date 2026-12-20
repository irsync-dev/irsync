//! A file on the receiver as a state machine (ADR-0061): the rows of "A file
//! on the receiver" in the book's protocol chapter, from Requested to the
//! end states. [`RecvFile::step`] makes each move from the event it is
//! given, reading no files, touching no network and reading no clock; the
//! receiver opens writers, sends frames, verifies and places.
//!
//! The chunk list is a type parameter: the receiver keeps its
//! `Arc<FileDigest>` here, and the tests a plain value. The machine only
//! holds on to a newer list while the current step ends, and hands it back
//! in [`Open`].
//!
//! Planning and Up to date are the planner's, and the per-session limits on
//! chunk lists (a list for a file never planned, a fourth list, a list beyond
//! the room granted) are the receiver's: they hold for files no longer in
//! flight too.

use super::super::{MAX_MISMATCHES, MAX_REREQUESTS};

/// Where the file stands, as the book's states name it. The end states
/// (Placed, Failed, Given up) are not here: the file leaves the receiver's
/// table on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum St {
    /// `PlanItem` sent, or waiting for a new chunk list; no list yet.
    Requested,
    /// A complete chunk list is in; the `.part` is opening.
    Opening,
    /// Chunks come from data streams and local copies.
    Receiving,
    /// Every chunk is in; the whole-file hash is being checked.
    Verifying,
    /// `MayPlace` sent; waiting for `PlaceVerdict`.
    Confirming,
    /// The sender said to place it. It may no longer give the file up.
    Placing,
}

/// One file the receiver asked for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct RecvFile<L> {
    st: St,
    /// Bumped for every chunk list opened; task results and data streams
    /// for an older one carry an older value and are late.
    gen: u32,
    /// Chunk lists the sender has started for the file on this connection
    /// (`ChunkListStart`s): the number of the latest.
    lists: u32,
    /// The number of the list the current writer was opened for; `MayPlace`
    /// and `PlaceVerdict` carry it.
    list: u32,
    /// A list is arriving in parts.
    assembling: bool,
    /// A complete list that came while the `.part` was busy, with its
    /// number: the latest only.
    pending: Option<(L, u32)>,
    mismatches: u32,
    rerequests: u32,
}

/// How opening the `.part` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum OpenEnd {
    /// `DELTA`: the destination already holds the content.
    Identical,
    /// Every chunk is there already (earlier progress, or a clone).
    Complete,
    /// Chunks are missing.
    Missing,
    /// Another writer held the `.part` for 60 s.
    Busy,
    /// Any other failure.
    Failed,
}

/// How checking the whole-file hash ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum VerifyEnd {
    Verified,
    HashMismatch,
    /// Any other failure, such as `--fsync`.
    Failed,
}

/// What arrives or finishes, as the book's "When" column names it. Task
/// results carry the generation they were started for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super) enum Event<L> {
    /// A `ChunkListStart`: a new list begins.
    ListStarted,
    /// The last part of a list is in.
    ListComplete(L),
    /// A part of a list is malformed.
    ListMalformed,
    /// `WithdrawChunkList`.
    ListWithdrawn,
    Opened {
        gen: u32,
        end: OpenEnd,
    },
    /// Every chunk is written and verified.
    Ready {
        gen: u32,
    },
    /// Every data stream and local copy has ended, and chunks are missing.
    Drained {
        gen: u32,
    },
    /// Writing a chunk failed (a disk error).
    StreamFailed {
        gen: u32,
    },
    Verified {
        gen: u32,
        end: VerifyEnd,
    },
    /// `PlaceVerdict` for list `list`.
    Verdict {
        list: u32,
        changed: bool,
    },
    /// Placing ended: renamed or settled in place (`ok`), or it failed.
    Placed {
        gen: u32,
        ok: bool,
    },
    SourceError,
}

/// Open the `.part` for chunk list number `n`, as generation `gen`, after
/// retiring the current writer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct Open<L> {
    pub(in super::super) list: L,
    pub(in super::super) n: u32,
    pub(in super::super) gen: u32,
}

/// What the receiver must do next.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super) enum Step<L> {
    /// Nothing for now (a part taken, or a list kept for later).
    Wait,
    /// A late event: ignored.
    Ignore,
    Open(Open<L>),
    /// The destination holds the content: send an empty `NeedChunks` and
    /// `MayPlace` (Confirming).
    ConfirmIdentical,
    /// Every chunk is there: send an empty `NeedChunks` and verify.
    VerifyAdopted,
    /// Route the writer and request the missing chunks (Receiving).
    Receive,
    /// Every chunk is in: verify (Verifying).
    Verify,
    /// Send `NeedChunks` again for the missing chunks.
    Rerequest,
    /// Hold what is verified and send `MayPlace` (Confirming).
    Confirm,
    /// Drop what is held or verified: the source changed, or a newer list
    /// started. Then open `then`, if a newer list is complete.
    Discard {
        then: Option<Open<L>>,
    },
    /// Send `FileAck` `HASH_MISMATCH`, keeping the `.part`. Then fail the
    /// file (`give_up`), or open `then` if a newer list is complete.
    Mismatch {
        give_up: bool,
        then: Option<Open<L>>,
    },
    /// Rename the `.part` into place, or settle the destination (Placing).
    Place,
    /// Placed: record it, send `FileAck` `DONE` (Placed).
    Placed,
    /// Send `FileAck` `WRITE_ERROR` and give the file up (Failed).
    Fail,
    /// The sender gave the file up: no `FileAck` (Given up).
    GiveUp,
    /// The session fails.
    ProtocolError(&'static str),
}

impl<L> RecvFile<L> {
    /// Requested: `PlanItem` is sent.
    pub(in super::super) fn new() -> RecvFile<L> {
        RecvFile {
            st: St::Requested,
            gen: 0,
            lists: 0,
            list: 0,
            assembling: false,
            pending: None,
            mismatches: 0,
            rerequests: 0,
        }
    }

    pub(in super::super) fn st(&self) -> St {
        self.st
    }

    /// The generation of the current writer.
    pub(in super::super) fn gen(&self) -> u32 {
        self.gen
    }

    /// The number of the list the current writer was opened for.
    pub(in super::super) fn list(&self) -> u32 {
        self.list
    }

    /// A list is arriving in parts.
    pub(in super::super) fn assembling(&self) -> bool {
        self.assembling
    }

    /// Whether a result of generation `gen` finds the file in `st`.
    pub(in super::super) fn at(&self, gen: u32, st: St) -> bool {
        self.gen == gen && self.st == st
    }

    /// One move.
    pub(in super::super) fn step(&mut self, ev: Event<L>) -> Step<L> {
        match ev {
            Event::ListStarted => {
                self.lists += 1;
                self.assembling = true;
                Step::Wait
            }
            Event::ListWithdrawn => {
                self.assembling = false;
                Step::Wait
            }
            Event::ListMalformed => Step::Fail,
            Event::ListComplete(list) => {
                self.assembling = false;
                let n = self.lists;
                match self.st {
                    // Kept, the latest only, until the current step ends.
                    St::Opening | St::Verifying | St::Confirming | St::Placing => {
                        self.pending = Some((list, n));
                        Step::Wait
                    }
                    St::Requested | St::Receiving => Step::Open(self.open(list, n)),
                }
            }
            Event::Opened { gen, end } => {
                if !self.at(gen, St::Opening) {
                    return Step::Ignore;
                }
                // Superseded while opening: open the newer list.
                if let Some((list, n)) = self.pending.take() {
                    return Step::Open(self.open(list, n));
                }
                match end {
                    OpenEnd::Identical => {
                        self.st = St::Confirming;
                        Step::ConfirmIdentical
                    }
                    OpenEnd::Complete => {
                        self.st = St::Verifying;
                        Step::VerifyAdopted
                    }
                    OpenEnd::Missing => {
                        self.st = St::Receiving;
                        Step::Receive
                    }
                    OpenEnd::Busy | OpenEnd::Failed => Step::Fail,
                }
            }
            Event::Ready { gen } => {
                if !self.at(gen, St::Receiving) {
                    return Step::Ignore;
                }
                self.st = St::Verifying;
                Step::Verify
            }
            Event::Drained { gen } => {
                if !self.at(gen, St::Receiving) {
                    return Step::Ignore;
                }
                if self.rerequests >= MAX_REREQUESTS {
                    return Step::Fail;
                }
                self.rerequests += 1;
                Step::Rerequest
            }
            Event::StreamFailed { gen } => {
                if !self.at(gen, St::Receiving) {
                    return Step::Ignore;
                }
                Step::Fail
            }
            Event::Verified { gen, end } => {
                if !self.at(gen, St::Verifying) {
                    return Step::Ignore;
                }
                match end {
                    // A newer list has started: not worth asking about.
                    VerifyEnd::Verified if self.newer() => self.discard(),
                    VerifyEnd::Verified => {
                        self.st = St::Confirming;
                        Step::Confirm
                    }
                    VerifyEnd::HashMismatch => {
                        self.mismatches += 1;
                        self.st = St::Requested;
                        let give_up = self.mismatches >= MAX_MISMATCHES;
                        // The `.part` stays: the newer list adopts it.
                        let then = match self.pending.take() {
                            Some((list, n)) if !give_up => Some(self.open(list, n)),
                            _ => None,
                        };
                        Step::Mismatch { give_up, then }
                    }
                    VerifyEnd::Failed => Step::Fail,
                }
            }
            Event::Verdict { list, changed } => {
                if self.st != St::Confirming || list != self.list {
                    return Step::Ignore;
                }
                // A newer list started first: what is held is stale, whatever
                // the verdict says.
                if changed || self.newer() {
                    return self.discard();
                }
                self.st = St::Placing;
                Step::Place
            }
            Event::Placed { gen, ok } => {
                if !self.at(gen, St::Placing) {
                    return Step::Ignore;
                }
                if ok {
                    Step::Placed
                } else {
                    Step::Fail
                }
            }
            Event::SourceError => {
                if self.st == St::Placing {
                    Step::ProtocolError("SourceError for a file being placed")
                } else {
                    Step::GiveUp
                }
            }
        }
    }

    /// A newer list has started since the current writer was opened.
    fn newer(&self) -> bool {
        self.pending.is_some() || self.assembling
    }

    fn open(&mut self, list: L, n: u32) -> Open<L> {
        self.gen += 1;
        self.list = n;
        self.st = St::Opening;
        Open {
            list,
            n,
            gen: self.gen,
        }
    }

    fn discard(&mut self) -> Step<L> {
        self.st = St::Requested;
        let then = self.pending.take().map(|(list, n)| self.open(list, n));
        Step::Discard { then }
    }
}
