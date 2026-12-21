# How the state machines are built

The protocol's rules live in small state machines, one for each thing that
moves through states: the client's connection, the session on each side,
and each file in flight on each side. Their tables are in
[Protocol: States](../reference/protocol.md#states), and
[How a transfer moves through its states](../explanation/state-machines.md)
tells their story in order. This page says how they are written and
tested, and what to do when you change one.
[ADR-0062](../../../docs/adr/ADR-0062-state-machines-as-step-functions.md)
records why.

## The shape

Every machine has the same four parts, in a `machine.rs` next to the loop
that drives it:

- **A state type**, which derives `Debug`, `Clone`, `PartialEq`, `Eq` and
  `Hash`.
- **An `Event` enum**: everything that can arrive or finish, as the
  table's "When" column names it.
- **A `Step` enum**: what the loop must do next, as data. Send this, open
  that, wait, give up and why.
- **`fn step(&mut self, ev: Event) -> Step`**, which makes one move. The
  client's connection also takes the time (`now`), since its outage
  budget depends on it; no machine reads the clock itself.

The step reads no file, touches no network, reads no clock and draws no
random number. Where the loop needs randomness, such as a backoff's
jitter, the step returns the bound and the loop draws the number. So the
same state and event always give the same answer, which is what the
tests below need.

The loop (`sender.rs`, `receiver.rs`, `reconnect.rs`) does the work: it
reads frames, runs the hashing and writing tasks, and turns each result
into an `Event`. Then it calls `step` and acts on the `Step`. A decision
about the state belongs in the step, not in an `if` in the loop, or the
tests cannot see it.

| Machine | Type | File, under `crates/irsync-engine/src/session/` |
| --- | --- | --- |
| [The client's connection](../reference/protocol.md#the-clients-connection) | `ClientConn` | `reconnect/machine.rs` |
| [The session on the receiver](../reference/protocol.md#the-session-on-the-receiver) | `begin`, `RecvSession` | `receiver/machine/session.rs` |
| The same, once nothing is in flight: re-check and link check | `EndChecks` | `receiver/machine.rs` |
| [The session on the sender](../reference/protocol.md#the-session-on-the-sender) | `SendSession` | `sender/machine/session.rs` |
| [A file on the receiver](../reference/protocol.md#a-file-on-the-receiver) | `RecvFile` | `receiver/machine/file.rs` |
| [A file on the sender](../reference/protocol.md#a-file-on-the-sender) | `SendFile` | `sender/machine.rs` |

The daemon's connection and the stored session have tables but no step
function yet: their rules are still in `daemon.rs`, `registry.rs` and
`control.rs`.

## How they are tested

Each machine is tested three ways.

**Row tests**, in the `tests` module of its `machine.rs`. One test for each
row of the table, or for a few rows that belong together, named after what
the row says: `a_second_hash_mismatch_fails_the_file`,
`once_reached_the_dial_retries_no_longer_count`. Small helpers drive the
machine to a state first (`receiving()`, `confirming()`), so each test
reads as one row.

**A property test**, in a `model.rs` beside the machine, with
[`proptest-state-machine`](https://proptest-rs.github.io/proptest/proptest/state-machine.html).
It generates random sequences of events, of 20 to 60 by machine, and feeds each
event both to the real machine and to a small reference model. After every
event the two must give the same `Step`, and `check_invariants` checks
rules stated without the model, such as "never more than three
re-requests". A failure is shrunk to the shortest sequence that still
fails. The test is named after what it checks, as in
`a_file_follows_the_book`.

The model is written from the book's table, not from the code, and in its
own style, with the table's words in its comments. A model copied from the
machine agrees with every bug in it.

**Scripted-peer tests**, in
[`session/script.rs`](../../../crates/irsync-engine/src/session/script.rs)
and the files under `session/script/` (`sender_file.rs`,
`receiver_file.rs`, `session_end.rs`). These run a real role against a
peer whose every frame the test chooses, over netsim's in-memory network
on tokio's paused clock
([ADR-0050](../../../docs/adr/ADR-0050-scripted-peer-tests.md)). They
check that the loop really turns frames into the right events and acts on
the steps. Each test's doc comment names the row it covers. They need the
`test-hooks` and `netsim` features.

To run them:

```sh
cargo test -p irsync-engine --all-features machine   # row and property tests
cargo test -p irsync-engine --all-features script    # scripted peers
```

`PROPTEST_CASES=10000` runs more random sequences than the default 256.

## Changing a machine

A change to a machine is a change to four things, in one pull request:

1. **The table row** in `book/src/reference/protocol.md`, and its drawing
   if a state or a usual move changes. The table is the specification:
   write it first.
2. **The step**, in `machine.rs`, and the loop if it needs a new event or
   must act on a new step.
3. **The row test** for the row, failing before the change and passing
   after it.
4. **The model** in `model.rs`, written from the new row. If the property
   test passes without a change to the model, ask why: either the row
   changed nothing the model sees, or the model is too coarse.

Then break the change on purpose: undo it in the step alone, or remove the
line it added, and check that a test fails. A change no test catches when
broken is not tested. Undo the break before you commit.

Add a scripted-peer test when the row is about what crosses the wire,
such as a frame that must now be refused.
