//! A file on the receiver as a state machine (ADR-0062): the rows of "A file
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
    /// started. After a hash mismatch, nothing is held and the `.part`
    /// stays. Then open `then`, if a newer list is complete.
    Discard {
        then: Option<Open<L>>,
    },
    /// Send `FileAck` `HASH_MISMATCH`, keeping the `.part` for the next
    /// list to adopt. Then fail the file (`give_up`), or wait for that list.
    Mismatch {
        give_up: bool,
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
    /// Whether chunks of the current writer were asked for again.
    pub(in super::super) fn rerequested(&self) -> bool {
        self.rerequests > 0
    }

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
                    // The same for a mismatch: the sender has retried the
                    // file already, and `FileAck` names no list, so it would
                    // take this as a mismatch of the newer one (#811). Not
                    // counted; the newer list adopts the `.part`.
                    VerifyEnd::HashMismatch if self.newer() => self.discard(),
                    VerifyEnd::HashMismatch => {
                        self.mismatches += 1;
                        self.st = St::Requested;
                        let give_up = self.mismatches >= MAX_MISMATCHES;
                        Step::Mismatch { give_up }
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

#[cfg(test)]
mod model;

/// The rows of "A file on the receiver" from Requested on, one test per row
/// or two. Chunk lists are plain numbers here.
#[cfg(test)]
mod tests {
    use super::*;

    type F = RecvFile<u32>;

    fn open(list: u32, n: u32, gen: u32) -> Step<u32> {
        Step::Open(Open { list, n, gen })
    }

    /// A file whose list number `n` (of `n` started) is complete: Opening.
    fn opening() -> F {
        let mut f = F::new();
        f.step(Event::ListStarted);
        assert_eq!(f.step(Event::ListComplete(10)), open(10, 1, 1));
        f
    }

    fn receiving() -> F {
        let mut f = opening();
        let end = OpenEnd::Missing;
        assert_eq!(f.step(Event::Opened { gen: 1, end }), Step::Receive);
        f
    }

    fn verifying() -> F {
        let mut f = receiving();
        assert_eq!(f.step(Event::Ready { gen: 1 }), Step::Verify);
        f
    }

    fn confirming() -> F {
        let mut f = verifying();
        let end = VerifyEnd::Verified;
        assert_eq!(f.step(Event::Verified { gen: 1, end }), Step::Confirm);
        f
    }

    fn placing() -> F {
        let mut f = confirming();
        let v = Event::Verdict {
            list: 1,
            changed: false,
        };
        assert_eq!(f.step(v), Step::Place);
        f
    }

    /// A newer list, number 2, is complete.
    fn newer_list(f: &mut F) -> Step<u32> {
        f.step(Event::ListStarted);
        f.step(Event::ListComplete(20))
    }

    #[test]
    fn requested_opens_the_complete_list() {
        let mut f = F::new();
        assert_eq!(f.st(), St::Requested);
        assert_eq!(f.step(Event::ListStarted), Step::Wait);
        assert!(f.assembling());
        assert_eq!(f.step(Event::ListComplete(10)), open(10, 1, 1));
        assert_eq!((f.st(), f.list(), f.assembling()), (St::Opening, 1, false));
    }

    #[test]
    fn a_malformed_list_fails_the_file() {
        let mut f = F::new();
        f.step(Event::ListStarted);
        assert_eq!(f.step(Event::ListMalformed), Step::Fail);
    }

    #[test]
    fn opening_ends_as_the_open_says() {
        let cases = [
            (
                OpenEnd::Identical,
                Step::ConfirmIdentical,
                Some(St::Confirming),
            ),
            (OpenEnd::Complete, Step::VerifyAdopted, Some(St::Verifying)),
            (OpenEnd::Missing, Step::Receive, Some(St::Receiving)),
            (OpenEnd::Busy, Step::Fail, None),
            (OpenEnd::Failed, Step::Fail, None),
        ];
        for (end, step, st) in cases {
            let mut f = opening();
            assert_eq!(f.step(Event::Opened { gen: 1, end }), step, "{end:?}");
            if let Some(st) = st {
                assert_eq!(f.st(), st, "{end:?}");
            }
        }
    }

    #[test]
    fn an_open_superseded_by_a_newer_list_opens_that() {
        let mut f = opening();
        assert_eq!(newer_list(&mut f), Step::Wait);
        let end = OpenEnd::Missing;
        assert_eq!(f.step(Event::Opened { gen: 1, end }), open(20, 2, 2));
        assert_eq!((f.st(), f.list()), (St::Opening, 2));
    }

    #[test]
    fn receiving_verifies_once_every_chunk_is_in() {
        let mut f = receiving();
        assert_eq!(f.step(Event::Ready { gen: 1 }), Step::Verify);
        assert_eq!(f.st(), St::Verifying);
    }

    #[test]
    fn missing_chunks_are_asked_for_three_times_then_the_file_fails() {
        let mut f = receiving();
        for _ in 0..MAX_REREQUESTS {
            assert_eq!(f.step(Event::Drained { gen: 1 }), Step::Rerequest);
        }
        assert_eq!(f.step(Event::Drained { gen: 1 }), Step::Fail);
    }

    #[test]
    fn a_write_error_while_receiving_fails_the_file() {
        let mut f = receiving();
        assert_eq!(f.step(Event::StreamFailed { gen: 1 }), Step::Fail);
    }

    #[test]
    fn a_new_list_while_receiving_opens_it() {
        let mut f = receiving();
        assert_eq!(newer_list(&mut f), open(20, 2, 2));
        // The old writer's results are late now.
        assert_eq!(f.step(Event::Ready { gen: 1 }), Step::Ignore);
    }

    #[test]
    fn a_verified_part_is_confirmed() {
        let mut f = verifying();
        let end = VerifyEnd::Verified;
        assert_eq!(f.step(Event::Verified { gen: 1, end }), Step::Confirm);
        assert_eq!(f.st(), St::Confirming);
    }

    #[test]
    fn a_verified_part_behind_a_newer_list_is_discarded() {
        let end = VerifyEnd::Verified;
        // The newer list still arriving: back to Requested.
        let mut f = verifying();
        f.step(Event::ListStarted);
        let step = f.step(Event::Verified { gen: 1, end });
        assert_eq!(step, Step::Discard { then: None });
        assert_eq!(f.st(), St::Requested);
        // Complete already: it is opened.
        let mut f = verifying();
        assert_eq!(newer_list(&mut f), Step::Wait);
        let step = f.step(Event::Verified { gen: 1, end });
        assert_eq!(
            step,
            Step::Discard {
                then: Some(Open {
                    list: 20,
                    n: 2,
                    gen: 2
                })
            }
        );
        assert_eq!(f.st(), St::Opening);
    }

    #[test]
    fn a_first_hash_mismatch_waits_for_a_new_list() {
        let end = VerifyEnd::HashMismatch;
        let mut f = verifying();
        let step = f.step(Event::Verified { gen: 1, end });
        assert_eq!(step, Step::Mismatch { give_up: false });
        assert_eq!(f.st(), St::Requested);
    }

    /// #811: a newer list has started, so the sender has retried already.
    /// The mismatch is dropped like a stale verified `.part`: no
    /// `HASH_MISMATCH`, not counted, and the newer list goes on.
    #[test]
    fn a_hash_mismatch_with_a_newer_list_is_not_sent() {
        let end = VerifyEnd::HashMismatch;
        let mut f = verifying();
        newer_list(&mut f);
        let step = f.step(Event::Verified { gen: 1, end });
        assert_eq!(
            step,
            Step::Discard {
                then: Some(Open {
                    list: 20,
                    n: 2,
                    gen: 2
                })
            }
        );
        // Still being assembled: wait for it.
        let mut f = verifying();
        f.step(Event::ListStarted);
        assert_eq!(
            f.step(Event::Verified { gen: 1, end }),
            Step::Discard { then: None }
        );
        assert_eq!(f.st(), St::Requested);
        assert_eq!(f.step(Event::ListComplete(20)), open(20, 2, 2));
        // The newer list's own mismatch is the first one.
        f.step(Event::Opened {
            gen: 2,
            end: OpenEnd::Complete,
        });
        assert_eq!(
            f.step(Event::Verified { gen: 2, end }),
            Step::Mismatch { give_up: false }
        );
    }

    #[test]
    fn a_second_hash_mismatch_fails_the_file() {
        let end = VerifyEnd::HashMismatch;
        let mut f = verifying();
        f.step(Event::Verified { gen: 1, end });
        assert_eq!(newer_list(&mut f), open(20, 2, 2));
        f.step(Event::Opened {
            gen: 2,
            end: OpenEnd::Missing,
        });
        f.step(Event::Ready { gen: 2 });
        let step = f.step(Event::Verified { gen: 2, end });
        assert_eq!(step, Step::Mismatch { give_up: true });
    }

    #[test]
    fn another_verify_failure_fails_the_file() {
        let mut f = verifying();
        let end = VerifyEnd::Failed;
        assert_eq!(f.step(Event::Verified { gen: 1, end }), Step::Fail);
    }

    #[test]
    fn an_unchanged_verdict_about_the_current_list_places_the_file() {
        let mut f = confirming();
        let v = Event::Verdict {
            list: 1,
            changed: false,
        };
        assert_eq!(f.step(v), Step::Place);
        assert_eq!(f.st(), St::Placing);
    }

    #[test]
    fn a_changed_verdict_drops_what_is_held() {
        let mut f = confirming();
        let v = Event::Verdict {
            list: 1,
            changed: true,
        };
        assert_eq!(f.step(v), Step::Discard { then: None });
        assert_eq!(f.st(), St::Requested);
    }

    #[test]
    fn either_verdict_behind_a_newer_list_drops_what_is_held() {
        for changed in [false, true] {
            let mut f = confirming();
            assert_eq!(newer_list(&mut f), Step::Wait);
            let step = f.step(Event::Verdict { list: 1, changed });
            assert_eq!(
                step,
                Step::Discard {
                    then: Some(Open {
                        list: 20,
                        n: 2,
                        gen: 2
                    })
                }
            );
        }
    }

    #[test]
    fn placing_ends_placed_or_failed() {
        let mut f = placing();
        assert_eq!(f.step(Event::Placed { gen: 1, ok: true }), Step::Placed);
        let mut f = placing();
        assert_eq!(f.step(Event::Placed { gen: 1, ok: false }), Step::Fail);
    }

    #[test]
    fn a_list_that_comes_while_busy_waits_the_latest_only() {
        for mut f in [opening(), verifying(), confirming(), placing()] {
            let st = f.st();
            assert_eq!(newer_list(&mut f), Step::Wait, "{st:?}");
            f.step(Event::ListStarted);
            assert_eq!(f.step(Event::ListComplete(30)), Step::Wait, "{st:?}");
            assert_eq!(f.st(), st);
            assert_eq!(f.pending, Some((30, 3)), "{st:?}");
        }
    }

    #[test]
    fn a_withdrawn_list_is_no_longer_assembling() {
        for mut f in [F::new(), receiving(), confirming(), placing()] {
            let st = f.st();
            f.step(Event::ListStarted);
            assert_eq!(f.step(Event::ListWithdrawn), Step::Wait);
            assert!(!f.assembling());
            assert_eq!(f.st(), st);
        }
    }

    #[test]
    fn source_error_gives_the_file_up_until_it_is_being_placed() {
        for mut f in [F::new(), opening(), receiving(), verifying(), confirming()] {
            assert_eq!(f.step(Event::SourceError), Step::GiveUp);
        }
        let mut f = placing();
        assert!(matches!(f.step(Event::SourceError), Step::ProtocolError(_)));
    }

    #[test]
    fn late_events_are_ignored() {
        let mut f = receiving();
        newer_list(&mut f);
        let before = f.clone();
        for ev in [
            Event::Opened {
                gen: 1,
                end: OpenEnd::Missing,
            },
            Event::Ready { gen: 1 },
            Event::Drained { gen: 1 },
            Event::StreamFailed { gen: 1 },
            Event::Verified {
                gen: 1,
                end: VerifyEnd::Verified,
            },
            Event::Placed { gen: 1, ok: true },
            // Not waiting for a verdict.
            Event::Verdict {
                list: 2,
                changed: false,
            },
        ] {
            assert_eq!(f.step(ev.clone()), Step::Ignore, "{ev:?}");
            assert_eq!(f, before, "{ev:?}");
        }
        // A verdict about another list.
        let mut f = confirming();
        let v = Event::Verdict {
            list: 7,
            changed: false,
        };
        assert_eq!(f.step(v), Step::Ignore);
        assert_eq!(f.st(), St::Confirming);
    }
}
