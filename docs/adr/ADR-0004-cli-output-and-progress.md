# ADR-0004: Keep output like rsync: silent by default, with a live progress block on a terminal

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync-tui`, `area:client`
- **Issues:** [#24](https://github.com/irsync-dev/irsync/issues/24),
  [#25](https://github.com/irsync-dev/irsync/issues/25),
  [#26](https://github.com/irsync-dev/irsync/issues/26),
  [#27](https://github.com/irsync-dev/irsync/issues/27),
  [#103](https://github.com/irsync-dev/irsync/issues/103),
  [#112](https://github.com/irsync-dev/irsync/issues/112),
  [#114](https://github.com/irsync-dev/irsync/issues/114),
  [#116](https://github.com/irsync-dev/irsync/issues/116),
  [#120](https://github.com/irsync-dev/irsync/issues/120),
  [#121](https://github.com/irsync-dev/irsync/issues/121),
  [#133](https://github.com/irsync-dev/irsync/issues/133),
  [#139](https://github.com/irsync-dev/irsync/issues/139),
  [#310](https://github.com/irsync-dev/irsync/issues/310),
  [#328](https://github.com/irsync-dev/irsync/issues/328),
  [#365](https://github.com/irsync-dev/irsync/issues/365),
  [#375](https://github.com/irsync-dev/irsync/issues/375),
  [#382](https://github.com/irsync-dev/irsync/issues/382),
  [#392](https://github.com/irsync-dev/irsync/issues/392),
  [#440](https://github.com/irsync-dev/irsync/issues/440),
  [#463](https://github.com/irsync-dev/irsync/issues/463),
  [#520](https://github.com/irsync-dev/irsync/issues/520)
- **Pull requests:** [#69](https://github.com/irsync-dev/irsync/pull/69),
  [#81](https://github.com/irsync-dev/irsync/pull/81),
  [#110](https://github.com/irsync-dev/irsync/pull/110),
  [#115](https://github.com/irsync-dev/irsync/pull/115),
  [#130](https://github.com/irsync-dev/irsync/pull/130),
  [#138](https://github.com/irsync-dev/irsync/pull/138),
  [#140](https://github.com/irsync-dev/irsync/pull/140),
  [#143](https://github.com/irsync-dev/irsync/pull/143),
  [#144](https://github.com/irsync-dev/irsync/pull/144),
  [#146](https://github.com/irsync-dev/irsync/pull/146),
  [#153](https://github.com/irsync-dev/irsync/pull/153),
  [#156](https://github.com/irsync-dev/irsync/pull/156),
  [#157](https://github.com/irsync-dev/irsync/pull/157),
  [#324](https://github.com/irsync-dev/irsync/pull/324),
  [#347](https://github.com/irsync-dev/irsync/pull/347),
  [#379](https://github.com/irsync-dev/irsync/pull/379),
  [#464](https://github.com/irsync-dev/irsync/pull/464),
  [#477](https://github.com/irsync-dev/irsync/pull/477),
  [#527](https://github.com/irsync-dev/irsync/pull/527)
- **Supersedes:** none

This ADR is written after the fact. It gathers what the project decided
about the output of a sync, from three kinds of sources that no longer
exist: the "Command line" section of the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`), the rulings in
`docs/IRSYNC_DECISIONS.md`, and two later designs
(`docs/superpowers/specs/2026-10-24-tty-progress-design.md` and
`docs/superpowers/specs/2026-11-17-progress-rate-design.md`). It covers
the rsync flags and output shapes, the live progress block, what the
block learns from the far side, and its transfer rates. The decisions were
made between 2026-10-17 and 2026-11-20; the text tells them in that order
and says what the code does today.

## Summary

A sync prints what rsync would print: nothing by default, the file list
and trailer with `-v`, itemize codes with `-i`, a statistics block with
`--stats`. With `--progress` (or `-P`) on a terminal, irsync draws a live
block at the bottom of the screen instead of rsync's progress line: one
line per phase, one row per file in flight, and labelled rates for now.
The block is a lossy reader of the engine's events, so it can never slow
a sync or change its result.

## Context

irsync is meant to feel like rsync
([#24](https://github.com/irsync-dev/irsync/issues/24), [ADR-0001](ADR-0001-sessions-that-outlive-connections.md)):
people type `rsync -a` from memory and read its output in scripts. So the
flags and the lines on stdout have to mean what they mean in rsync.

But an irsync run is not shaped like an rsync run. Up to `--parallel`
data streams are open at once, both sides list their tree while files
already move, a connection can drop and come back, and a delta transfer
can put far more data in place than it sends. rsync's one progress line
has no room for that. The user's words when the block was designed
(2026-10-24): "I would like to see what operations are going on so I get
an understanding of progress." With 32 files in flight and a scan running
next to the transfer, one line hid what was slow and why the percentage
moved as it did.

Forces that pull against each other:

- rsync compatibility (same flags, same lines, silence by default)
  against showing what a parallel, resumable sync is doing.
- A rich display against the rule that the display must never cost the
  engine anything.
- Knowing what the far side does against the wish for a small protocol.

Constraints at the time:

- The reporter was driven by `session::Event` values over a
  `tokio::sync::broadcast` channel. That shape was to stay.
- No backward compatibility was needed (no users yet), but the user's
  rule for the block was: no new protocol message types. New fields on
  existing messages were fine.
- The client sees the far side's listing only as `ListingEntry` frames.
  A busy side sends a `Heartbeat` every 500 ms when nothing else moves
  (`HEARTBEAT_INTERVAL` in `crates/irsync-engine/src/session/engine.rs`).

### Requirements

- Must: flags with rsync's spelling keep rsync's meaning, or the book
  lists them as different.
- Must: output that is not on a terminal is plain lines, with no block,
  no progress line and no control characters. `TERM=dumb` counts as not
  a terminal.
- Must: the display never slows the engine and never changes the outcome
  of a sync. The reporter stays a lossy subscriber.
- Must: every line that existed before the block (`-v`, `-i`, `--stats`,
  the trailer, errors on stderr) stays, and scrolls above the block.
- Must: no flicker and no runaway scrolling. Redraws are rate limited and
  the block is never taller than half the terminal. (Today a floor of 3
  rows wins over this on a very short terminal; see section 4.)
- Must: no new protocol message types for progress.
- Should: show the far side's work where it can be learned cheaply.
- Should: every number on the transfer line has a label.

### Out of scope

- The shape of the command line itself (the `sync` and `list` commands,
  the management nouns, global flags, operand syntax):
  [ADR-0021](ADR-0021-command-grammar-and-operands.md). The first
  design's synopsis (`irsync daemon --show-id --foreground`,
  `irsync keygen`) was replaced there and in
  [ADR-0003](ADR-0003-zero-config-single-config-file.md).
- How options travel to the daemon in `Hello`:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- What the deletion flags do:
  [ADR-0008](ADR-0008-deletion-during-transfer.md).
- Heartbeats as a sign of life, reconnects and resume:
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- The `-vv` session summary's figures and the metrics behind them:
  [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md).
- The warning about capped UDP buffers, which the reporter prints:
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- A progress display for the daemon or the management commands. The
  block is for the sync client only.
- A full-screen TUI. It is planned in [#365](https://github.com/irsync-dev/irsync/issues/365); see "Open points".

## Options considered

### For the default output (2026-10-17, 2026-10-24, 2026-11-13)

Two answers were tried, the first one twice. They are told under
"Decision"; in short:

- **Progress by default on a terminal** (first design, then the block of
  2026-10-24). Good: the user sees what happens without a flag. Bad: it
  is not what rsync does.
- **Silent by default, the block behind `--progress`** (R48, 2026-11-13).
  Good: the same as rsync. Bad, as recorded: "users who liked the block
  by default type `-P`."

No other option was recorded.

### For the block (2026-10-24)

The design named its choices as "open calls" rather than as options with
losers. Alternatives that the text itself ruled out:

- **A full-screen TUI.** A non-goal then: the block is a few lines at the
  bottom and the rest of the terminal behaves as usual.
- **Byte-exact rsync `--progress` / `--info=progress2` lines on a
  terminal.** A non-goal: the flags stay accepted, the block replaces the
  line.
- **New protocol messages for far-side progress.** Ruled out by the
  user's rule; fields on `Heartbeat` carry it instead.
- **Hashing as a phase of its own.** Not chosen: it shows per file, as
  the word `hashing` in a row.
- **Counting planned-and-queued files as "in flight".** Not chosen: a
  row means the local side is working on the file now.
- **Making `--progress` and `--info=progress*` errors** once the block
  was always on. Not chosen: they became no-ops (until R48 gave them
  their job back).

Reasons beyond these were not recorded at the time.

### For the transfer rate (2026-11-17, [#25](https://github.com/irsync-dev/irsync/issues/25))

- **A. Wire bytes only, labelled.** Honest network speed. But with good
  delta matches the bar races ahead while the rate stays low.
- **B. A sent rate and a synced rate.** Shows the network speed and the
  effective speed. Costs width, so `synced` drops early on a narrow
  terminal.
- **C. One combined rate.** Rejected: it does not match the network.

B was picked, with goodput added.

## Decision

### 1. rsync's flags, with rsync's spelling and meaning (2026-10-17)

We keep rsync's spelling for every flag that means the same. The first
design listed: `-a -r -l -p -t -g -o -D -H -S -v -q -n/--dry-run
-c/--checksum -u/--update --delete --delete-before --delete-during
--delete-after --delete-excluded --max-delete --exclude --include
--exclude-from --include-from --bwlimit --numeric-ids --partial-dir
--ignore-errors --stats --progress --info=progress2
-i/--itemize-changes --timeout`. rsync's trailing-slash rule on the
source is kept: `src/` copies the contents, `src` the directory itself.
Exactly one of source and destination may be remote.

Flags that only irsync has were "deliberately not rsync-looking":
`--parallel N`, `--reconnect DURATION`, `--relay URL`, `--no-dht`,
`-F CONFIG`, `--identity PATH`.

What is true now, from
`book/src/reference/command-line.md` and `crates/irsync-cli/src/cli.rs`:

- The list has grown (`-d`, `--inplace`, `--append`, `--fsync`,
  `--paranoid` and more); the book's "rsync-compatible flags" table is
  the current list.
- `--timeout` is now `--idle-timeout DUR` (ruling R33 had made it the
  inactivity timeout of one connection; see
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)). The config
  file flag is `--config PATH`.
- Where irsync cannot keep rsync's meaning, the book says so in a table
  of its own, "rsync spelling, different meaning": `--delete`,
  `--delete-excluded`, `-S`, `--progress`, `-P`, `--info`, `-h`.

### 2. Output shapes follow rsync (rulings R24, R26, R27; by 2026-10-18)

These rulings were section 1.8, "CLI, output and reporting", of
`IRSYNC_DECISIONS.md`. They carry no dates; they were in the first
version of the file (`DECISIONS.md`, commit `e362498e`, 2026-10-18),
which moved into `docs/` on 2026-10-21.

- **Was R24: the itemize direction is `>` for a pull and `<` for a
  push,** from the client's point of view. Hard links count under
  "created".
- **Was R26: an itemize attribute letter shows only for an attribute
  that is being preserved,** as in rsync. In the code:
  `itemize` in `crates/irsync-engine/src/plan.rs`.
- **Was R27: the progress percentage and the to-check counts come from a
  `Total` event,** sent once the sender's listing is complete (or the
  peer's `ListingEnd` arrives). Until then the percentage is blank.
- `--info` reads `progress1` and `progress2` only. `-v`, `-i` and
  `--stats` follow rsync's shapes.

Alternatives: not recorded at the time.

### 3. Progress on a terminal: one line first (2026-10-17)

The first design said: progress follows rsync's `--info=progress2`
aggregate style "by default when stdout is a tty": bytes, percent, rate,
elapsed, files done over total, plus one line of connection state
(`direct`, `relay`, `reconnecting (attempt 3)`). `-v` adds per-file lines
as rsync does.

As built, the client drew that one line only when `--progress` was
passed. That is the state the next design started from.

### 4. A live block replaces the progress line (2026-10-24)

We draw a block of a few lines, pinned at the bottom of the terminal,
with the normal output scrolling above a thin rule. As designed, it was
always on when stdout was a terminal; only `-q` turned it off, and
`--progress`, `--info=progress1` and `--info=progress2` no longer changed
anything. (Section 8 reverses that default.)

| stdout is | `-q` | result as designed on 2026-10-24 |
| --- | --- | --- |
| a terminal | no | live block, plus all normal lines scrolling above it |
| a terminal | yes | nothing but errors on stderr |
| not a terminal | no | plain output; no block, no progress line |
| not a terminal | yes | nothing but errors on stderr |

The layout, from the design:

```text
──────────────────────────────────────────────────────────────────────────
list      18,204 entries  walking 2023/        peer 9,120 entries  walking 2022/
transfer  [██████████████░░░░░░░░░░░░░░░░]  47%  3.42GB/7.21GB  41.2MB/s  0:01:23  xfr#1,882  32 in flight  [direct]
  [███████░░░░░░░░░░░░░]  36%  2024/trip/clip_0007.mov            1.9GB  8.1MB/s
  [████████████████░░░░]  81%  2024/trip/clip_0003.mov            640MB  12.0MB/s
  hashing                      2024/trip/clip_0009.mov            2.4GB
  … and 28 more
```

The decisions in it:

- **Three phases: `list`, `transfer`, `delete`.** Each line is present
  only when it applies, and a finished phase collapses to `done` and a
  one-line summary. Hashing is not a phase.
- **`list`** shows the local entry count and the directory the walk is
  in, then the same for the peer. No bar: the total is unknown until the
  listing ends.
- **`transfer`** shows a bar, percent, bytes done over total, rate,
  elapsed, `xfr#N`, files in flight and the connection state
  (`connecting`, `direct`, `relay`, `reconnecting #n`).
- **The total percent has rsync's `--info=progress2` meaning.** The
  denominator is the size of every regular file in the source listing,
  growing until the listing ends. The numerator counts a file's whole
  size once it is done, whether it was transferred, matched or skipped as
  unchanged, plus the position of each file in flight. So an incremental
  sync over a large unchanged tree still runs to 100%, and the percent
  can drop while the list grows; the `list` line shows why. The
  denominator is always the source side's total: local on a push, the
  peer's on a pull.
- **`delete`** shows only with a `--delete*` flag: a running count, then
  a bar and `done/total` once the pass knows its list; before it starts,
  `waiting (--delete-after)`. It behaves the same on a push and a pull.
- **`--dry-run`** shows the same phases. The design had `transfer` count
  the files that would move. The code does not: `WouldTransfer` is listed
  for `-v` and counted nowhere, so `xfr#` stays at 0 and no file gets a
  row. `delete` counts the deletions the pass would make as it goes
  through them, under the same word `deleted`.
- **A row per file in flight.** "In flight" means the local side has a
  data stream open for the file or is reading it for a hash or a delta
  basis. Queued files have no row and are not counted.
- **The per-file percent is the position in the file:** literal bytes
  plus the bytes of matched basis chunks, over the size. A delta
  transfer of a 2 GB file with 100 MB changed walks from 0% to 100%, not
  to 5%. The per-file rate is literal bytes per second.
- **Limits picked:** a row with no bytes for 2 s shows `stalled Ns`; a
  row with no event for 30 s is dropped (so a lost `FileDone` cannot
  leave it stuck); redraw at most every 100 ms, at once on a connection
  state change and on the last frame; the rows take at most half the
  terminal height less the block's other lines, and at least 3. The
  design said "at least 3 when there is room"; the code allows 3 rows
  always (`cap` in `render.rs`), so on a terminal under about 14 lines
  the block can be taller than half the screen.
- **Narrow terminals:** the size is re-read on every redraw. Below 60
  columns rows drop size and rate; below 40 columns the bars go and only
  percent and path remain. Paths are escaped as in `-v` lines and cut in
  the middle with `…`.
- **Colour and glyphs:** bars blue, `done` green, `reconnecting` and
  `stalled` yellow; no colour with `NO_COLOR` or on a terminal without
  it. Bars are `█` and `░`, or `#` and `-` when the locale is not UTF-8.
- **At the end of a session** the block is erased and the normal tail
  prints, so the scrollback looks as before.
- **Several sources in one push:** one session per source on the same
  reporter. The block is per session; a finished session leaves its
  `done` lines in the scrollback and the block starts fresh. The trailer's
  totals stay combined.
- **A reconnect resets nothing.** Counters never go backwards: the
  `list` line shows the larger of the old and the new count until the new
  walk passes it, and a `FileStart` for a file that has a row refreshes
  the row.
- **Lines that bypass the reporter land above the block.** Tracing output
  and errors go to stderr; on a terminal the logging setup shares the
  reporter's draw target.
- **Rendering uses `indicatif` 0.18,** already a workspace dependency of
  `fileset` and `filegen`: `MultiProgress` for the pinned block and its
  `println` for the scrolling lines, so cursor handling, width and the
  terminal check are not hand-rolled. The hand-written `\r\x1b[K` drawing
  went away. `Reporter` kept its public shape and gained a way to render
  one frame to a string for a given terminal size, for tests.

Left to the builder: exact column widths, how the walk learns its current
directory cheaply, how ties in the row order are broken, where the
helpers `human()` and `clock()` live, and the test strategy for the
terminal path.

**Fix on the same day** (commit `71e87527`, 2026-10-24): the percent
could overshoot after a reconnect. The planner had reported files that
an earlier connection of the session had placed as skipped, though their
`FileDone` had already counted them. Now it does not, and the block
counts the larger of the earlier connections' skipped bytes and the new
connection's. Rows that wait for their ack no longer expire. Widths,
fitting and the cut in the middle are measured in display cells, so
paths with CJK characters or emoji no longer wrap.

### 5. Far-side progress rides on the heartbeat (2026-10-24)

We add fields to `Heartbeat` rather than new messages. As designed:

- `walking`: the directory the peer's listing walk is in. The peer's
  entry count is not sent; the client counts the `ListingEntry` frames
  it receives anyway.
- `deleted` and `delete_total`: the peer's deletion pass so far and its
  total once known. On a push the far side deletes, and this is what
  lets the `delete` line work in both directions.

The heartbeat goes out only while the peer is busy, so this costs
nothing when idle. Nothing else changed on the wire: a file's
`ChunkListPart`, `NeedChunks` and `FileAck` already show the far side
working through it. The far side does not hash during its listing walk
(it sends cached hashes), so there is no far-side `hashing` hint.

The engine's events grew to match: per-file `FileHashing`, `FileBytes`
and `FileMatched`; `FileStart` with the file's size, meaning "a data
stream for this file is open"; `Scanned` and `Total` tagged with the
side they describe; and `Delete` for the deletion pass. Events stay best
effort.

What is true now (`crates/irsync-proto/proto/irsync/v1/control.proto`,
`crates/irsync-engine/src/session/events.rs`): `Heartbeat` carries
`walking`, `skipped_bytes`, `deleted_count`, `delete_total`, the listing
totals and settled bytes of a resumed plan (`listed`, `listed_settled`),
the file data the receiver has taken in (`received_bytes`), and the bytes
earlier connections placed when a resumed session plans again
(`placed_before`). The side tag is called
`Party` (`Local` or `Peer`). Unchanged files are reported by `Skipped`
and `PeerSkipped` rather than by `FileDone`, and later work added
`FileOpened`, `FileHashed`, `FileSent`, `FileInPlace`, `Settled`, `PlacedBefore`,
`SessionStart`, `SessionEnd`, `Failed` and `SocketBuffers`.

### 6. Failed files show in the block, not as log lines (2026-10-26)

An amendment to the block's design (commit `8ee0d183`). Each failed file
had printed a tracing `WARN` with the path as a list of bytes, five or
six wrapped rows per file at 80 columns. A burst of them pushed the
block down the screen, and the same errors printed again once the block
was cleared.

We now have the roles emit `Event::Failed(path, message)` and log the
failure at `info`, so the daemon's log keeps it while the client scrolls
nothing. The block closes with an `errors` section: the count and the
newest three failures, one fitted line each, kept across the sessions of
a run. The full list still goes to stderr after the block is cleared.
`Debug` for `RelPath` prints the escaped path, so the remaining log lines
read as paths.

### 7. `-r` is real; `--no-recursive` and `-d` (was R41, 2026-10-29)

Until then `-r` was implied and `--no-r` refused. Now recursion comes
from `-r` or `-a`; `--no-recursive` (`--no-r`) turns it off; `-d` /
`--dirs` transfers directories without their contents. Without recursion
both walks stop at the top level (`WalkOpts::max_depth`), a sending side
skips directories (logged at `info`) unless `-d` is given, and `--delete`
never makes a directory a candidate. The flags travel in `Hello.preserve`
(`recursive`, `dirs`). Commit `b36744ba`.

At the time a `HOST:PATH` listing still recursed unless `--no-recursive`
was given. That has changed: a listing now prints the top level only, as
rsync does, and the whole tree only with `-r`
([#520](https://github.com/irsync-dev/irsync/issues/520), [#527](https://github.com/irsync-dev/irsync/pull/527)).

Alternatives: not recorded at the time.

### 8. Silent by default, as rsync is (was R48, 2026-11-13)

This reverses the default of section 4. A sync prints nothing on stdout
unless asked (commit `98a1f00a`):

- The live block needs `--progress` (`-P`, `--info=progress1|2`). It
  still needs a terminal, and `-q` still turns it off.
- Without the block, each failed file goes to stderr as it fails, and is
  not listed again at the end.
- `-v` is rsync's `-v`: the files and the trailer. The per-session
  summary and info logging moved to `-vv`.
- Dry-run "would delete" lines need `-v` or `-i`.
- `-P` does not add `--partial`: irsync always keeps partial files.

Reason: be like rsync. Recorded cost if this is wrong: "users who liked
the block by default type `-P`."

This is the rule today. In `crates/irsync-cli/src/program.rs` the block
is drawn only when `--progress` is set, `-q` is not, stdout is a
terminal and `TERM` is not `dumb`.

### 9. Current rates and goodput on the transfer line (2026-11-17)

Feedback on `-P` ([#25](https://github.com/irsync-dev/irsync/issues/25)): people want an overall MB/s they can read at
a glance. The line had one rate, but it was the average since the run
started (listing and hashing time counted), it covered wire bytes only,
and it had no label. It started low, moved slowly and was easy to
misread.

We show three labelled numbers (option B, [#69](https://github.com/irsync-dev/irsync/pull/69)):

- **`sent`**: wire (literal) bytes per second.
- **`synced`**: literal plus matched bytes per second, the speed the
  destination catches up at. Never shown below `sent`.
- **`goodput`**: synced bytes over wire bytes, how much data each byte on
  the wire puts in place.

```text
transfer  [██████████░░░░░░░░░░░░░░░░░░░░]   33%  4.00G/12.00G  41.20MB/s sent  380.00MB/s synced  goodput 9.2×  0:01:23  4 in flight  xfr#1,882  [direct]
transfer  done  3.41G sent  1,882 files  avg 17.80MB/s sent  80.30MB/s synced  goodput 4.5×  0:03:20
```

The rules:

- The two rates are over a window of 5 seconds. Until 1 second of
  samples exists no rate is shown, rather than a misleading one. While
  reconnecting both read 0.
- Goodput is cumulative over the session, not windowed: a windowed ratio
  jumps between "one big match" and "all new data" and says little. It
  shows only once a literal byte has moved. Up to 2 it is a whole
  percent (`100%` means nothing matched, up to `200%`); above 2 a ratio
  with one decimal (`2.1×`, `x` on an ASCII terminal), capped at `>999×`
  so a nearly unchanged tree does not print a huge number.
- `FileMatched` carries a file's latest estimate, which shrinks as more
  chunks are requested. So each file's share of the session's matched
  bytes is replaced, not added; the counter can go down. (The first
  draft kept the largest value; commit `1c2f789b` of the same day
  changed it to the latest.)
- The `done` line keeps averages over the whole run, with the same three
  numbers.
- As the terminal narrows, fields are kept in this order: connection
  label, sent rate, clock, byte counts, in flight, synced rate, goodput,
  `xfr#`. Before, the order was connection label, rate, clock, byte
  counts, in flight, `xfr#`, so `xfr#` was last then too. A field that
  does not fit is skipped and a shorter one after it may still fit, so a
  short `xfr#` could show where the byte counts did not. With two more
  fields ahead of it, at 80 columns it is now usually gone.

Non-goals: the per-file row rates, `--stats`, the `-vv` summary and the
`sent … received …` trailer stay as they were. No protocol or engine
change: everything comes from events the block already got.

### 10. Corrections from use (2026-11-19 and 2026-11-20)

Feedback and a review of the block led to changes that amend section 4:

- A run with several sources keeps the last session's `done` lines too
  ([#27](https://github.com/irsync-dev/irsync/issues/27), [#110](https://github.com/irsync-dev/irsync/pull/110)).
- After a restarted resume the block knows its total
  ([#26](https://github.com/irsync-dev/irsync/issues/26), [#138](https://github.com/irsync-dev/irsync/pull/138)) and counts what earlier runs already settled, so
  the percent ends at 100 ([#139](https://github.com/irsync-dev/irsync/issues/139), [#140](https://github.com/irsync-dev/irsync/pull/140)). Measured before the
  fix, with 10 new files of 2 MiB and one unchanged file of 1 MiB: a
  resumed pull ended at 57% (12 of 21 MiB), a resumed push at 95%.
- A session that ended with an error says `failed`, not `done`
  ([#116](https://github.com/irsync-dev/irsync/issues/116), [#144](https://github.com/irsync-dev/irsync/pull/144)).
- On a push, a file whose data is all sent is waiting for the receiver,
  not `stalled` ([#120](https://github.com/irsync-dev/irsync/issues/120), [#146](https://github.com/irsync-dev/irsync/pull/146)).
- On a pull, a file gets its row when its first data arrives, because
  the client cannot see the server's streams; until then it is waiting
  its turn and is not counted as in flight ([#114](https://github.com/irsync-dev/irsync/issues/114), [#153](https://github.com/irsync-dev/irsync/pull/153)).
- **The row order changed.** The design sorted rows by size, largest
  first. Now the files that are moving come first, fastest first, then
  files being hashed, then idle ones, then stalled ones. A file much
  larger than the others (four times the typical file in flight, at most
  two of them) keeps its place at the top while it is not stalled. The
  last line reads `… and N more`, with a count of stalled files when
  there are any ([#121](https://github.com/irsync-dev/irsync/issues/121), [#156](https://github.com/irsync-dev/irsync/pull/156)).
- A run with several sources names each session in a line above `list`,
  such as `session 2/3  ~/Photos -> myserver:backup`
  ([#112](https://github.com/irsync-dev/irsync/issues/112), [#157](https://github.com/irsync-dev/irsync/pull/157)).

### 11. `-v` keeps rsync's shape and lists directories (2026-12-15, [#440](https://github.com/irsync-dev/irsync/issues/440))

`-v` prints what rsync's `-v` prints: one line for each file transferred,
`link -> target` for each symlink made, and now one line for each
directory the receiver creates or whose attributes it changes, as
`dir/`, with the root as `./`. The `sent … received …` and
`total size is …` trailer stays. `-i` keeps its itemized lines and is
not merged into `-v`; `-vv` and up add the summary and logs as before.
The alternatives, a quieter `-v` or one that itemizes, were turned down
because they break scripts and habits built on rsync's output, and the
freeze for 0.1.0 would keep the difference for good.

## Consequences

### What gets better

- Scripts and habits built on rsync's output keep working: silence by
  default, the same `-v`, `-i` and `--stats` shapes.
- With `-P` the user sees which phase runs, which files move, whether
  the link is healthy, and how fast things go now.
- A delta sync reads honestly: the bar walks through matched data, and
  `synced` and goodput say why it is faster than the wire.
- The `delete` and `list` lines look the same on a push and a pull.
- The display cannot hurt a sync. If it lags it loses events, never the
  final totals, which come from the session's `Outcome`.

### What gets worse, or harder

- `--progress`, `-P` and `--info=progress2` do not print rsync's lines.
  The book lists them under "rsync spelling, different meaning".
- New users see nothing during a long sync unless they know `-P`.
- The block is its own small program: state, a renderer and a screen
  layer, with a long tail of display rules to keep right.
- The percent can go down while the source is still being listed.

### Risks

- **Lost events.** A lagging reporter can miss a `FileDone` and leave a
  row behind. Reduced by dropping a row after 30 s without an event.
- **Terminal quirks.** Wrong widths or a terminal without cursor control
  would garble the screen. Reduced by measuring in display cells, by
  treating `TERM=dumb` and pipes as plain output, and by leaving cursor
  handling to `indicatif`.

### Open points

- **Matched bytes can count twice** toward `synced` and goodput. A row
  dropped after 30 s without an event loses its share of the matched
  total; if the file then carries on, its next `FileMatched` adds the
  whole amount again. Rare; the figures then stay high for the rest of
  the session. Noted in `TODO.md` ([#81](https://github.com/irsync-dev/irsync/pull/81)).
- **The `synced` rate jumps** when a large, mostly unchanged file starts:
  `FileMatched` arrives when the file's chunks are requested, before any
  data moves. A 5 GB file with little to send shows about 1 GB/s for the
  5-second window, then drops. The book says so. Smoothing it, for
  example by adding matched bytes as the file's position advances, would
  be a design change ([#81](https://github.com/irsync-dev/irsync/pull/81)).
- **A resumed sync can read too high while it lists again,** even 100%,
  and then fall back ([#392](https://github.com/irsync-dev/irsync/issues/392), open).
- **What `-v` should print** was settled in decision 11
  ([#440](https://github.com/irsync-dev/irsync/issues/440), closed 2026-12-15).
- **UDP buffer fill in the block** was added by
  [ADR-0058](ADR-0058-udp-buffer-use-in-the-live-block.md) ([#382](https://github.com/irsync-dev/irsync/issues/382)).
- **A full-screen TUI** behind `-T` / `--tui` is planned ([#365](https://github.com/irsync-dev/irsync/issues/365),
  open). The crate `crates/irsync-tui` exists and is empty ([#464](https://github.com/irsync-dev/irsync/pull/464));
  see [ADR-0038](ADR-0038-one-job-per-crate.md). Whether `-P` later
  switches over to it is a separate decision.
- **Deferred minor items** recorded with the rulings, and their state
  today:
  - Sync operands are `String`, so arguments that are not UTF-8 are
    rejected; `OsString` was to be considered. Still so (`paths` in
    `crates/irsync-cli/src/cli.rs`).
  - A local source literally named `gc` or `daemon` parsed as a
    subcommand. Today a line whose first operand is a command name is
    still read as that command; a path that comes first makes the line a
    sync. [ADR-0021](ADR-0021-command-grammar-and-operands.md) holds the
    grammar.
  - A push with `-v -n` and no `-i` listed nothing, because the daemon
    sent `Itemized` only for `Hello.itemize`. Since changed: the client
    asks for itemizing on a verbose dry run (`req.itemize` in
    `crates/irsync-engine/src/session/engine.rs`).
  - `-n -v` listed files only, not the symlinks it would make. Since
    changed: it lists each as rsync does, `link -> target`, on a pull
    and a push (`Event::WouldLink`, #706). A real run with `-v` lists
    each link it made the same way, once it is there (`Event::Linked`,
    #715).
  - In `--stats`, "Number of files" was recorded as approximate
    (hard-link classification), and the block leaves out rsync's "File
    list generation time" and "File list transfer time". The two lines
    are still left out, and "File list size" prints as 0. The count
    itself is exact today: every listed entry is counted once, and a
    hard-link name counts as a regular file, with its size in "Total
    file size" (`ListStats::count` in `crates/irsync-engine/src/scan.rs`).

## Impact

- **Users:** nothing on stdout by default. `--progress`, `-P` and
  `--info=progress1|2` draw the block on a terminal. `-v` lists files and
  prints the trailer; `-vv` adds the session summary and info logs. `-q`
  prints errors only. `-r`, `--no-recursive` (`--no-r`) and `-d` work as
  in rsync. `TERM=dumb` and `NO_COLOR` are honoured.
- **Wire protocol:** fields on `Heartbeat` for the walk and the deletion
  pass; `recursive` and `dirs` in `Hello.preserve`. No new message type.
  No compatibility was kept, as there were no users.
- **Stored state:** none.
- **Security:** none. Paths in the block are escaped as in `-v` lines,
  so a file name cannot write control characters to the terminal.
- **Platforms:** none recorded. The UTF-8 check reads `LC_ALL`,
  `LC_CTYPE` and `LANG`.
- **Dependencies:** `indicatif` 0.18 and `console`, already in the
  workspace.
- **Performance:** the reporter reads a broadcast channel and redraws at
  most every 100 ms. The heartbeat fields cost nothing while a side is
  idle. No measurements were recorded.
- **Documentation:** "rsync-compatible flags", "rsync spelling, different
  meaning" and "Output" in `book/src/reference/command-line.md` (which
  feeds the man pages), and "Transfer rates and goodput" in
  `book/src/reference/metrics.md`.

## Implementation

All of it is built. The code moved with the crate split
([#463](https://github.com/irsync-dev/irsync/issues/463), [#477](https://github.com/irsync-dev/irsync/pull/477), [ADR-0038](ADR-0038-one-job-per-crate.md)) from
`crates/irsync/src/cli/` to `crates/irsync-cli/src/cli/`:

- `crates/irsync-cli/src/cli.rs`: the flags.
- `crates/irsync-cli/src/cli/progress.rs`: the `Reporter`, the `-v`,
  `-i` and `--stats` lines and the trailer. Its module comment describes
  the block as it is.
- `crates/irsync-cli/src/cli/progress/state.rs`: `Live`, what the block
  knows, folded from events, with the constants `STALL_AFTER` (2 s),
  `ROW_EXPIRY` (30 s), `SPEED_WINDOW` (5 s) and `RECENT_ERRORS` (3).
- `crates/irsync-cli/src/cli/progress/render.rs`: state and a terminal
  size in, lines out; no I/O.
- `crates/irsync-cli/src/cli/progress/screen.rs`: plain output, or the
  block through `indicatif` with log lines printed above it.
- `crates/irsync-cli/src/cli/progress/summary.rs`: the `-vv` summary.
- `crates/irsync-engine/src/session/events.rs`: the events and the bus.

### How we know it works

- `crates/irsync/tests/progress.rs` asserts on rendered frames for a
  given event sequence and terminal size, and pins the plain output.
  [#115](https://github.com/irsync-dev/irsync/pull/115) made one of its tests independent of the elapsed time.
- `crates/irsync/tests/progress_e2e.rs` and
  `crates/irsync/tests/progress_live.rs` run real sessions and check the
  events and the block, including resumed runs.
- `crates/irsync/tests/recursion_e2e.rs` covers `-r`, `--no-recursive`
  and `-d`.
- `crates/irsync/tests/rsync_compare.rs` compares results with GNU
  rsync.
- The itemize test over a slow link was flaky on Linux CI and was fixed
  in the test, not in irsync ([#328](https://github.com/irsync-dev/irsync/issues/328), [#347](https://github.com/irsync-dev/irsync/pull/347)).

### When to revisit

- When the TUI of [#365](https://github.com/irsync-dev/irsync/issues/365) is designed: it is meant to replace the
  block's design, and may take over `-P`.
- If users keep asking for progress without a flag: R48 named that as
  its cost.

## References

- [#24](https://github.com/irsync-dev/irsync/issues/24): the founding issue; "feels like rsync" comes from it.
- [#25](https://github.com/irsync-dev/irsync/issues/25), [#69](https://github.com/irsync-dev/irsync/pull/69), [#81](https://github.com/irsync-dev/irsync/pull/81): the current rates and goodput, and the two
  open items left from that work.
- [#26](https://github.com/irsync-dev/irsync/issues/26), [#27](https://github.com/irsync-dev/irsync/issues/27), [#112](https://github.com/irsync-dev/irsync/issues/112), [#114](https://github.com/irsync-dev/irsync/issues/114), [#116](https://github.com/irsync-dev/irsync/issues/116), [#120](https://github.com/irsync-dev/irsync/issues/120),
  [#121](https://github.com/irsync-dev/irsync/issues/121), [#139](https://github.com/irsync-dev/irsync/issues/139) with [#110](https://github.com/irsync-dev/irsync/pull/110), [#138](https://github.com/irsync-dev/irsync/pull/138), [#140](https://github.com/irsync-dev/irsync/pull/140), [#144](https://github.com/irsync-dev/irsync/pull/144),
  [#146](https://github.com/irsync-dev/irsync/pull/146), [#153](https://github.com/irsync-dev/irsync/pull/153), [#156](https://github.com/irsync-dev/irsync/pull/156), [#157](https://github.com/irsync-dev/irsync/pull/157): the corrections of
  section 10.
- [#133](https://github.com/irsync-dev/irsync/issues/133), [#143](https://github.com/irsync-dev/irsync/pull/143): a wrong "Number of created files" in `--stats` after a
  resume; fixed.
- [#103](https://github.com/irsync-dev/irsync/issues/103), [#130](https://github.com/irsync-dev/irsync/pull/130): a trailer that read "total size is 0" after a resume;
  fixed.
- [#310](https://github.com/irsync-dev/irsync/issues/310), [#324](https://github.com/irsync-dev/irsync/pull/324): a restarted client that resumes and plans again counts
  the files already placed (`placed_before`).
- [#520](https://github.com/irsync-dev/irsync/issues/520), [#527](https://github.com/irsync-dev/irsync/pull/527): a `HOST:PATH` listing prints one level, and the whole
  tree only with `-r`.
- [#375](https://github.com/irsync-dev/irsync/issues/375), [#379](https://github.com/irsync-dev/irsync/pull/379): the UDP buffer warning the reporter prints;
  decided in [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- [#365](https://github.com/irsync-dev/irsync/issues/365), [#382](https://github.com/irsync-dev/irsync/issues/382), [#392](https://github.com/irsync-dev/irsync/issues/392): open work on the output.
- [#440](https://github.com/irsync-dev/irsync/issues/440): what `-v` prints; decision 11.
- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): why irsync
  looks like rsync at all.
- [ADR-0021](ADR-0021-command-grammar-and-operands.md): the command
  grammar that replaced the first design's synopsis.
- `book/src/reference/command-line.md`: the flags and the "Output"
  section as users read them.
