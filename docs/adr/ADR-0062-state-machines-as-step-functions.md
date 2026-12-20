# ADR-0062: Write each transfer state machine as a plain step function, and test it against a model

- **Status:** Accepted
- **Date:** 2026-12-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `area:protocol`, `area:tests`
- **Issues:** [#806](https://github.com/irsync-dev/irsync/issues/806), part of [#804](https://github.com/irsync-dev/irsync/issues/804); prepares [#363](https://github.com/irsync-dev/irsync/issues/363)
- **Pull requests:** [#972](https://github.com/irsync-dev/irsync/pull/972)
- **Supersedes:** none

## Summary

Each state machine that #806 pulls out of the transfer's event loops gets
the same shape: a state type, an `Event` enum and a `step` function that
takes the state, one event and the time, and returns what to do as data.
The step reads no files, touches no network, reads no clock and draws no
random numbers. Each machine is then tested two ways: one test per row of
its table in the protocol book, and a property test
(`proptest-state-machine`) that runs random event sequences through the
real machine and a small model written from the same table. The shape is
chosen so a model checker (Stateright) can run several machines together
later, for #363.

## Context

The protocol book lists the transfer's state machines one transition per
row ("States" in `book/src/reference/protocol.md`, from #340). In the
code, those transitions are spread through large async loops:
`attempts` in `crates/irsync-engine/src/session/reconnect.rs` for the
client's connection, a 2,000-line loop in `session/receiver.rs` for a
file on the receiver, and flags for the session. A loop that dials,
reads, writes, logs and sleeps can only be tested by running it, so
each row costs a network setup, and many orders of events are never
tried. The scripted-peer tests (#805, ADR-0050) now reach one row at a
time over a simulated network; they check the orders someone thought
of.

#806 proposes pulling each machine's decisions into one plain function.
Step 1, the client's connection, was first written as two methods
(`connected`, `failed`) whose answer included a random jitter. That
works for row tests, but two tools need more:

- **Property tests of one machine.** `proptest-state-machine` generates
  random sequences of events, applies each to the real machine and to a
  reference model, compares the two after every step and shrinks a
  failing sequence to the shortest one. It needs the machine's answer to
  be the same every time for the same input: no randomness, no clock.
- **Model checking several machines together.** Stateright, a model
  checker written in Rust, explores every order of events among several
  actors up to a bound and checks properties such as "a placed file
  always holds the source's bytes". Its actors can call the real step
  functions, so the model cannot drift from the code, which is the main
  worry #363 records about a separate TLA+ model. It needs states that
  can be cloned, compared and hashed, and actions it can turn into
  messages for the other actors.

### Requirements

- Must: a machine's decision can be tested with no network, no files and
  no real time.
- Must: the same state, event and time always give the same answer.
- Must: no change to how irsync behaves.
- Must: one shape for every machine, so the next one is not designed from
  scratch and the test tooling is the same for each.
- Should: the shape lets a model checker drive several machines later,
  without changing them again.
- Should: no runtime cost on the transfer's hot paths.

### Out of scope

- Writing the Stateright model. That is #363's work, once the file and
  session machines exist.
- Which machines come in which order. #806 sets that: the connection,
  the re-check and link check, a file on the receiver, then the session.
- Fixing the bugs the new tests may show. Each goes in with its own
  issue.

## Options considered

### Option 1: One plain function per machine, each in its own form

What #806 first proposed: pull each machine's decisions into a function,
in whatever form fits it.

- **Good:** least up-front design; each machine fits its own code.
- **Bad:** each machine gets its own calling style, so each needs its own
  test harness. Nothing stops randomness or a clock read from creeping
  in, which rules out property tests that compare against a model.
- **Cost to build:** small per machine.
- **Cost to reverse:** low.

### Option 2: One shape, by convention, with no shared trait (chosen)

Every machine has a state type, an `Event` enum, a `Step` (or
`Action`) enum and `fn step(&mut self, ev: Event, now: Instant) -> Step`,
in a `machine.rs` module next to the loop that drives it. Random choices
come back as bounds the loop fills in. Queries the loop needs between
events (the state to report, a dial's time limit) are plain methods.

- **Good:** every machine can be tested the same way; the rules are easy
  to review (`machine.rs` holds no I/O); a model checker can call the
  same function.
- **Bad:** the loop and the machine are two places to read instead of
  one. A convention can be broken; review has to catch it.
- **Cost to build:** a little more than option 1 per machine.
- **Cost to reverse:** low; the loops stay where they are.

### Option 3: A shared trait or a state-machine crate

A `trait Machine { type Event; type Step; fn step(..) }`, or a crate such
as `statig` or `rust-fsm`.

- **Good:** the compiler enforces the shape.
- **Bad:** the machines differ in what they need besides `step` (the
  connection's dial limit, a file's held chunk list), so the trait would
  be thin or grow special cases. A crate brings its own way of writing
  states that the book's tables do not follow. #806 asked for no generic
  state-machine library.
- **Cost to build:** more, and a dependency.
- **Cost to reverse:** every machine touches it.

### Option 4: Keep the loops; test by scripts and a separate formal model

Rely on the scripted-peer tests (ADR-0050) and write a TLA+ model for
#363.

- **Good:** no refactor.
- **Bad:** the tests reach only the orders someone wrote; the model can
  drift from the code with nothing to notice.

## Decision

We will write each machine #806 pulls out in the shape of option 2:

- **The state** is a type that derives `Debug`, `Clone`, `PartialEq`,
  `Eq` and `Hash`.
- **The events** are one `Event` enum: everything that arrives or
  finishes, as the book's "When" column names it.
- **The answer** is one `Step` enum: what the loop must do, as data
  (dial, wait, send a message, give up and why).
- **`step(&mut self, ev: Event, now: Instant) -> Step`** makes the move.
  The time is an argument. The step reads no files, touches no network,
  reads no clock and draws no random numbers. Where the loop adds
  randomness, such as a backoff's jitter, the step returns the bound and
  the loop draws the number.
- **The module** is `machine.rs` beside the loop (`session/reconnect/machine.rs`
  for the connection), so a reviewer can read the rules alone.

Each machine is tested in two ways, in its `machine.rs`:

- **Row tests:** one test per row (or a few rows) of its table in the
  protocol book, named after it.
- **A property test** with `proptest-state-machine`: random sequences of
  events go through the real machine and through a reference model
  written from the book's table; after each step the answers must match
  and the machine's invariants must hold (for the connection: a wait
  never runs past the end of the outage budget; before any dial goes
  through, the run gives up after `--dial-retries`).

`proptest` and `proptest-state-machine` are test-only dependencies of
`irsync-engine`.

Option 1 lost because each machine would need its own harness, and
nothing would keep randomness and the clock out. Option 3 lost because
the machines share too little beyond `step` to make a trait pay, and
#806 ruled out a library. Option 4 lost because neither scripts nor a
separate model reach the orders no one thought of, in the code itself.

## Consequences

### What gets better

- A machine's rules can be read in one short file with no I/O in it.
- Property tests try orders of events no one wrote down, and shrink a
  failure to a short sequence.
- The book's tables, the row tests and the model can be checked against
  each other: a disagreement shows up as a failing test.
- #363 can use Stateright on the real step functions instead of a
  separate model.

### What gets worse, or harder

- Each machine is in two places: the loop that does the work and the
  step that decides.
- The reference model repeats the machine's rules in a second form. It
  has to be kept simple, or it is only a copy that agrees with every
  bug.
- Two more test dependencies.

### Risks

- **The model copies the code.** If the reference model is written from
  the machine instead of from the book, both share the same mistakes.
  Watch: the model is written from the table, in its own style, and the
  invariants are stated without it.
- **The loop does more than it should.** A decision left in the loop
  escapes both kinds of tests. Watch: review keeps `if`s about state in
  the step; the loop only acts on `Step`.
- **Slow tests.** Property tests run 256 cases by default, which for a
  machine this size is milliseconds; keep sequences short.

## Impact

- **Users:** none. No flag, default, output or exit code changes.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** none.
- **Platforms:** none; the machines are plain Rust.
- **Dependencies:** `proptest` and `proptest-state-machine`, test-only,
  MIT or Apache-2.0, both maintained by the proptest project.
- **Performance:** none on the transfer; a step is a few comparisons.
- **Documentation:** each table in "States" of
  `book/src/reference/protocol.md` names the step that decides its rows.

## Implementation

- Step 1, the client's connection: `ClientConn` in
  `crates/irsync-engine/src/session/reconnect/machine.rs`, with row tests
  and a property test ([#972](https://github.com/irsync-dev/irsync/pull/972)).
- The `--paranoid` re-check and the `-H` link check (`Settling` and
  `LinkCheck` in `session/receiver.rs`), then a file on the receiver,
  then the session, each in its own pull request under #806.
- Stateright for #363, once the file and session machines exist.

### How we will know it works

- Every machine has row tests and a property test, run by the everyday
  `cargo test`.
- The existing reconnect, resume and netsim tests still pass unchanged:
  the loops behave as before.

### When to revisit

- A machine whose step needs I/O to decide (not only to act): the shape
  would need an event for the I/O's result instead.
- If property tests stay green but the scripted-peer or netsim tests keep
  finding bugs in the machines, the reference models are too close to
  the code.

## References

- [#806](https://github.com/irsync-dev/irsync/issues/806): make the
  transfer's state machines explicit in the code.
- [#363](https://github.com/irsync-dev/irsync/issues/363): a formal
  model of the protocol; lists Stateright as an option.
- [ADR-0050](ADR-0050-scripted-peer-tests.md): the scripted-peer tests,
  which reach single rows over a simulated network.
- "States" in `book/src/reference/protocol.md`: the tables.
- proptest-state-machine: <https://proptest-rs.github.io/proptest/proptest/state-machine.html>
- Stateright: <https://github.com/stateright/stateright>
