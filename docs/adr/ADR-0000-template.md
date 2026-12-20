# DRAFT: Short title, in the form of the decision

<!--
How to use this template

1. Copy this file to `docs/adr/DRAFT-N-short-title.md`, where N is the number
   of its issue. It gets its ADR number right before it is merged: see
   "Architecture decision records" in
   `book/src/contributing/design-records.md`.
2. Write the title as the decision itself, not the topic:
   "Resume sessions from the receiver's index", not "Resuming".
3. Fill in every section. If a section does not apply, write "None" and say
   why in one line, rather than deleting it.
4. Delete these comments, and the hints in each section, before you merge.

Style: short sentences, plain words, as in the book. Say what irsync does,
not what it "leverages". Name flags and config keys as the user types them
(`--partial-dir`, `relay_mode`). Name files with their path from the
repository root.

An ADR records one decision. If you find yourself writing two, split it.

Once an ADR is accepted, do not rewrite its decision. To change course,
write a new ADR that supersedes it, and update the old one's Status line
only.
-->

- **Status:** Proposed
  <!-- Proposed | Accepted | Rejected | Deprecated | Superseded by [ADR-XXXX](ADR-XXXX-short-title.md) -->
- **Date:** YYYY-MM-DD
  <!-- The date of the last change of status. -->
- **Author:** Name @github-login
- **Areas:** `irsync-engine`, `area:protocol`
  <!-- The crates and the issue labels (.github/labels.toml) this decision
       touches. -->
- **Issues:** [#N](https://github.com/irsync-dev/irsync/issues/N)
  <!-- Every issue this decision belongs to, or "none". -->
- **Pull requests:** [#N](https://github.com/irsync-dev/irsync/pull/N)
  <!-- Every pull request that carried it out. Add them as they are opened. -->
- **Supersedes:** none
  <!-- Or [ADR-XXXX](ADR-XXXX-short-title.md), when this ADR replaces an older one. -->

## Summary

<!--
Two or three sentences a reader can stop after: what was decided, and the
main reason. Write it last.
-->

## Context

<!--
What is the situation, and why does it need a decision now? Write for
someone who knows irsync but was not part of the discussion.

Cover what applies:
- The problem, in terms of what a user or a contributor runs into.
  Point to the issue, a failing test or a bug report.
- How irsync behaves today, and where in the code (`crates/...`).
- The forces that pull against each other: correctness, surviving network
  drops, no open ports, speed, simplicity, rsync compatibility, platform
  support (Linux, macOS, FreeBSD, Windows).
- Constraints that are not ours to change: the iroh API, rsync's
  behaviour, an operating system's limits, a dependency's licence.
- What we do not know yet, and any measurement that would settle it.

Keep opinions out of this section. It states facts; the decision comes
below.
-->

### Requirements

<!--
What any acceptable answer must do. Make each one testable where you can.
Mark the ones that are nice to have.
-->

- Must: ...
- Must: ...
- Should: ...

### Out of scope

<!-- What this decision deliberately does not settle, so nobody reads it in. -->

- ...

## Options considered

<!--
Every option that was seriously weighed, including "do nothing" when it is
a real choice. Give each one the same treatment, so they can be compared
fairly. Two to four options is usual.
-->

### Option 1: Name of the option

<!-- What it is, in a few sentences. A sketch of the code or the flow if it helps. -->

- **Good:** ...
- **Bad:** ...
- **Cost to build:** rough size, and which crates it touches.
- **Cost to reverse:** what undoing it later would take.

### Option 2: Name of the option

- **Good:** ...
- **Bad:** ...
- **Cost to build:** ...
- **Cost to reverse:** ...

### Option 3: Do nothing

- **Good:** ...
- **Bad:** ...

### Comparison

<!--
Optional. A table helps when there are several options and several
requirements. Use plain words in the cells, not only ticks.
-->

| Requirement | Option 1 | Option 2 | Option 3 |
| ----------- | -------- | -------- | -------- |
| ...         | ...      | ...      | ...      |

## Decision

<!--
State the choice in one sentence, in the active voice:
"We will ..." Then the reasons, tied back to the requirements and the
forces in Context. Say why the other options lost, not only why this one
won.

Be precise about where the decision applies: which crates, which commands,
which platforms, the client, the daemon or both.
-->

We will ...

## Consequences

<!--
What changes once this is done. Be honest about the costs: an ADR that lists
only upsides has not been thought through.
-->

### What gets better

- ...

### What gets worse, or harder

- ...

### Risks

<!--
What could go wrong, how likely it is, and what we would see if it did.
Say how each risk is reduced or watched.
-->

- ...

## Impact

<!--
Fill in each line, or write "None". These are the places where a change
in irsync tends to surprise people.
-->

- **Users:** new or changed flags, config keys, defaults, output or exit
  codes. Anything that now refuses to start or fails where it worked
  before.
- **Wire protocol:** changed or new messages in
  `crates/irsync-proto/proto/`. Can an older client and a newer daemon
  still talk?
- **Stored state:** the index, session files, keys, `irsync.toml`. What
  happens to state written by an older version?
- **Security:** keys, grants, paths that could reach outside an export,
  what the relay can see.
- **Platforms:** anything that differs between Linux, macOS, FreeBSD and
  Windows. Platform-specific calls belong in
  `crates/irsync-platform/src/`.
- **Dependencies:** new crates, their licences and their upkeep
  (`cargo deny`).
- **Performance:** speed, memory or disk use, with numbers if you have them.
- **Documentation:** book chapters, man pages, the landing page and
  `CHANGELOG.md`.

## Implementation

<!--
How the decision becomes code. Not a full plan: enough that a reviewer can
see it is doable and in what order.
-->

- Steps, or the sub-issues that carry them: [#N](https://github.com/irsync-dev/irsync/issues/N)
- Migration, if stored state or the protocol changes.
- Rollout: behind a flag first, or straight in?

### How we will know it works

<!--
Tests that will prove it: unit tests, the rsync comparison tests, netsim
runs on the paused clock, the stress harnesses, fuzz targets. Name what a
failure would look like.
-->

- ...

### When to revisit

<!--
The signal that would make us reopen this decision: a measurement crossing
a line, an upstream change in iroh, a platform we add.
-->

- ...

## References

<!--
Links to issues, pull requests, earlier ADRs, the book, outside articles
or specifications. Say in a few words what each one adds.
-->

- ...
