# ADR-0019: Configure filegen in YAML, log in key=value lines, and resume a run into the same history

- **Status:** Accepted
- **Date:** 2026-10-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `filegen`, `area:fileset`, `area:tests`
- **Issues:** [#154](https://github.com/irsync-dev/irsync/issues/154), [#484](https://github.com/irsync-dev/irsync/issues/484), [#551](https://github.com/irsync-dev/irsync/issues/551)
- **Pull requests:** none for the first decisions, which predate the project's pull requests. Later changes to what they say: [#166](https://github.com/irsync-dev/irsync/pull/166), [#260](https://github.com/irsync-dev/irsync/pull/260), [#265](https://github.com/irsync-dev/irsync/pull/265), [#267](https://github.com/irsync-dev/irsync/pull/267), [#487](https://github.com/irsync-dev/irsync/pull/487), [#562](https://github.com/irsync-dev/irsync/pull/562)
- **Supersedes:** none

This ADR is written after the fact. Its source is the record of rulings
made while `filegen` was built on 2026-10-20 and in the weeks after
(`docs/FILEGEN_DECISIONS.md`, which no longer exists), checked against
the code and the book as they are on 2026-12-10. It covers what surrounds
filegen's workload: the YAML configuration, the log, the state file and
its checkpoints, signals, and how a run is resumed. The numbers "R3",
"R19" and so on are the entry numbers of that old record, kept so that
older citations can be traced. Where later work changed a detail, the
text says so, and says what the code does today.

## Summary

filegen reads its configuration as YAML, merged from defaults, a resumed
state, a file, `--set` and flags. It writes one `key=value` line per
step in a fixed key order, so a log can be searched with `grep` and split
in a shell. It saves its generator in a YAML state file at checkpoints and
at the end, and a resume appends to the history that state file belongs
to, wherever it is started from. The rules below all serve one aim: a run
that stopped, for any reason, can go on as if it had not.

## Context

filegen applies a seeded, reproducible sequence of file-system operations
to a tree. It is the half of the stress loop that changes the source
([ADR-0020](ADR-0020-stress-harness.md)). How the sequence is drawn is in [ADR-0018](ADR-0018-filegen-seeded-workload-model.md). This ADR is about
everything around the sequence:

- how a user sets and overrides the workload's parameters;
- what a run leaves behind for a person or a script to read;
- what happens when a run is stopped by a signal, a failed operation or a
  kill, and how it is started again.

The first design left several of these points open, and the first code
got some of them wrong. Most rulings were made on 2026-10-20, while the
crate was written and reviewed, before the project had pull requests. A
whole-branch review on the same day (the "final fix wave") added entries
40 to 47 of the old record; R41 to R43 and R45 to R47 are told here; R44
is in [ADR-0018](ADR-0018-filegen-seeded-workload-model.md). Two
changes came later: the timing split of R50, also on 2026-10-20,
and the change of YAML library on 2026-11-20 ([#166](https://github.com/irsync-dev/irsync/pull/166)).

The forces:

- **Determinism.** The same seed must give the same step lines, in a dry
  run and a real run, and after a resume. Anything the file system or the
  clock decides must stay outside the record that is compared.
- **A history must not be lost or split.** A start that fails, a resume
  from another directory, or a changed environment must not destroy a
  history or quietly begin a second one.
- **Plain tools.** The log should be readable with `grep`, `cut` and a
  shell, and the state file by eye.
- **Little to keep in sync.** filegen is a test tool. A flag or a format
  that has to be kept in step with something else is a cost.

### Requirements

- Must: a resume from an intact tree gives the same tree and the same
  step lines as a run that never stopped.
- Must: a state file written at any time, after a failure, a signal or a
  checkpoint, stands at the last logged step.
- Must: a failed start leaves the earlier log and state as they were.
- Must: a resume appends to the history of its state file unless this
  invocation says otherwise.
- Must: the log is one line per step, and each failure names the paths it
  failed on.
- Should: the effective configuration is visible in full without a flag
  of its own.
- Should: the YAML reader is maintained and written in safe Rust (added
  on 2026-11-20).

### Out of scope

- The workload itself: the chain, target picking, size pressure, names,
  content bytes, the generators and the `format_version` steps they
  caused, off-limits entries and the `set_mtime` reference instant. See
  [ADR-0018](ADR-0018-filegen-seeded-workload-model.md).
- filegen on Windows: the platform module, capabilities, `platform=`,
  `caps=` and `fs=` in the log and state, and console events. See
  [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md). This ADR only says where they changed the formats recorded
  here.
- How the stress harness drives filegen and reads its log, the `post=`
  stats included. See [ADR-0020](ADR-0020-stress-harness.md).
- The rules for admitting and pinning dependencies. See [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).

## Options considered

Few of these rulings were weighed against written alternatives. Where
the record named one, it is listed here with the reason it lost. For
every other ruling: not recorded at the time.

### Configuration

- **`--fsync` as a bare switch** (the first design). Lost: a switch can
  only turn fsync on, so it could not override `fsync: true` from a
  config file or a resumed state. (R23)
- **A `--print-default-config` flag.** Lost: the state file already
  carries the full effective configuration, so a one-step dry run shows
  the schema, and a flag would be one more thing to keep in sync. (R25)
- **Keep `serde_yaml_ng` and accept its advisory.** This was the state
  until 2026-11-20: the advisory RUSTSEC-2024-0449 was excepted in
  `deny.toml`, on the ground that filegen is a test tool and is not
  shipped. Lost: the library reads YAML through `unsafe-libyaml`, C code
  translated by machine into unsafe Rust, in an archived repository, so a
  bug found in it stays.
- **Take `serde-saphyr`'s wider booleans** (`yes`, `no`, `on`,
  `off`). Lost: the old library did not read them as booleans, and
  `--set prefix=on` must keep working.
- **Take the newest `serde-saphyr` release (2.2.0).** Lost at the time:
  it was under a week old.

### Log

- **p99 by the floor of the rank** (the implementation plan). Lost: it
  contradicted the plan's own test, which expects 5 from `[1..5]`. (R12)
- **An empty `path=""` on a failure line** (the first code). Lost: the
  reader could not tell which entry had failed. (R41)
- **One duration per step, generation included** (the first code). Lost:
  the documentation promised that `dur_us` times the syscalls only, and
  a performance tester needs the split to be visible. (R50)

### State, resume and signals

- **Signal handlers without `SA_RESTART`** (the first code). Lost: a
  signal could abort the step in flight with `EINTR`, and the saved
  generator was then ahead of `steps_done`. (R19)
- **The design's output-directory lookup alone, on resume too.** Lost: a
  resumed run's output would go wherever `$FILEGENTMP` or `$TMPDIR`
  point now, not to the history it belongs to. (R21)
- **Save `out_dir` as the user gave it** (the first code). Lost: a
  relative `--out-dir out` was resolved again against the resume's
  working directory, so a resume from elsewhere began a new history and
  never updated the original. (R42)
- **Only `ok` and `failed: <message>` as outcomes** (the first design).
  Lost: the state file must say why it was written. (R24)

## Decision

We will configure filegen in YAML, log each step as one `key=value`
line in a fixed key order, and keep a resumable state file that a resume
continues in place. The rulings follow by topic, each in time order. All
are of 2026-10-20 unless a date is given. All apply to the `filegen`
crate only.

### Configuration

**Modes are written as quoted strings (R6).** `chmod.modes` serializes
as `- "0644"`. A quoted octal string reads back as a string, not as a
number. `serde_yaml_ng` wrote single quotes; `serde-saphyr` writes
double quotes; both read either. Cost if wrong: none.

**`--fsync` takes a value (R23).** It is `--fsync true` or
`--fsync false`, not a bare switch. The flag mirrors an `Option<bool>`,
so leaving it out keeps the configuration's value. Cost: a user who types
`--fsync` alone gets a usage error that names the expected value. This
differs from the first design.

**The documented default configuration is generated, not printed by a
flag (R25).** It came from a one-step dry run
(`filegen run --seed 1 --steps 1 --dry-run`) and the `config:` block of
its state file, with comments added and nested values put in YAML flow
style. That block was checked to load as `--config` and to yield the
same configuration. Cost: the copy can go stale when a default changes;
making it again is one command. It first stood in the crate's README.
Since 2026-11-08 it is in the book, under "Configuration" in
`book/src/contributing/filegen.md`, and `crates/filegen/README.md` only
points there.

**Validation rejects name settings that cannot work (R43).** The
`names.classes` weights may not sum to 0, and no `names.extensions`
entry may contain `/` or NUL. The error names the key, and the extension
by its index. Either setting used to make name drawing fail at run time.
Cost if wrong: none.

**The YAML library is `serde-saphyr` (2026-11-20, [#166](https://github.com/irsync-dev/irsync/pull/166), part of
[#154](https://github.com/irsync-dev/irsync/issues/154)).** The first choice was `serde_yaml_ng 0.10`, as the
maintained fork of `serde_yaml`. It was replaced for the reason given
under "Options considered". With the change:

- **The merged configuration is held as a `serde_json::Value` tree.**
  `serde-saphyr` has no value type of its own. The defaults, the resumed
  configuration, the file and each `--set` are each turned into such a
  tree, merged, and then read into `Config`. YAML is still the only
  format filegen reads or writes. Cost if wrong: a value JSON cannot hold
  (a map key that is not a string, a number that is not finite) would be
  refused; `Config` has neither.
- **Only `true` and `false` are booleans.** The `strict_booleans`
  option keeps `yes`, `no`, `on` and `off` strings.
- **An unquoted mode no longer loads.** `serde_yaml_ng` read a plain
  `0644` as a string; `serde-saphyr` reads it as a number, which
  `chmod.modes` refuses. This was not noticed at the time (see R27
  under "Open points"). Quoted modes, which filegen itself writes,
  are not affected.
- **Modes are written with double quotes.** Files written before, with
  single quotes, still read.
- **The library was pinned behind its newest release:** `serde-saphyr`
  2.1.1 and `granit-parser` 2.1.0, because 2.2.0 of each was under a
  week old. Dependabot was to move them on. The exception for
  RUSTSEC-2024-0449 left `deny.toml`.

Today the workspace asks for `serde-saphyr` 3.0 and the lock file holds
3.0.0 with `granit-parser` 3.0.1, since the dependency upgrade of
2026-12-09 ([#562](https://github.com/irsync-dev/irsync/pull/562)).

The order of the layers, lowest first, is: built-in defaults, the resumed
state's `config` (without `out_dir` and `prefix`, see R42 below), the
`--config` file, each `--set`, the dedicated flags. Unknown keys are an
error. The code is `load` and `apply_flags` in
`crates/filegen/src/config.rs`.

### Log

**The log is `key=value` pairs in a fixed key order (R3).** As decided,
a step line was

```text
step ts op path [to] [dry] [bytes] [details...] [pressure] dur_us
```

The header is a `# run ...` line. The footer is a `# end ...` line,
followed by one `# stat ...` line per kind. A failure line ends in
`error="..."`. Paths, and detail values that are not plain, are quoted
and escaped. Why: the format is easy to `grep` and to split in a shell,
and a later `replay` parser can skip the `#` lines. Cost if wrong: the
order is now a format, and a reader that relies on it breaks when it
changes.

The format has grown since, always by adding keys:

- `gen_us` after `dur_us`, and `gen_total_us` on `# stat` lines
  (R50, below).
- `skipped=<n>` at the end of the `# end` line when steps found nothing
  to do (2026-10-20, R44; appended last so that parsers of the line
  keep working). The rest of that ruling, the warning and the outcome
  that stays `ok`, is told in
  [ADR-0018](ADR-0018-filegen-seeded-workload-model.md).
- `post=` and `post_to=` before `pressure`: the stat of the touched
  paths right after a real step (2026-11-12, before the project's pull
  requests; the stress harness reads them, see [ADR-0020](ADR-0020-stress-harness.md)).
- `platform=`, `caps=` ([#265](https://github.com/irsync-dev/irsync/pull/265)) and `fs=` ([#487](https://github.com/irsync-dev/irsync/pull/487), for
  [#484](https://github.com/irsync-dev/irsync/issues/484)) at the end of the `# run` line; see [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).

The full format as it is today is under "Log" in
`book/src/contributing/filegen.md`; the writer is
`crates/filegen/src/log.rs`.

**p99 is the nearest-rank percentile (R12).** It is the element at
`ceil((n - 1) * 99 / 100)` of the sorted durations. Cost if wrong: p99
reads one rank high on tiny samples.

**Some logged values are observed, not drawn (R14).** `punch_hole`'s
`emulated` and `bytes`, and `set_xattr`'s `action`, depend on the file
system and on what is on disk: whether a hole was punched or written as
zeros, whether an attribute was set or replaced. A dry run cannot know
either. They are logged, but they are not part of the record a dry run
must reproduce, like `dur_us`. In the same ruling, plain holes are
aligned to 4 KiB, because `F_PUNCHHOLE` on macOS needs block alignment.
Cost if wrong: none to determinism; real holes become more common.

**A failed operation's error carries its paths (R41, final fix wave).**
The operations wrap the OS error as an `io::Error` of the same kind
holding an `OpError { path, to, source }`, with both paths relative to
the root. `Runner::step` reads it back, and the failure line logs
`path=` and, for a rename or hard link, `to=`. `OpError` displays as
its source, so the error text, the footer's outcome and the exit code did
not change. Why: the design's failure line names the paths, and an empty
`path=""` left the reader guessing. Cost if wrong: `raw_os_error()` on
the returned error is now `None`; nothing reads it, and `kind()` is
kept. The type is in `crates/filegen/src/ops.rs`.

**Content generation is timed apart from the writes (R50, after the
merge, 2026-10-20).** `Content::write_to` adds up the time its fill calls
take. The four operations that write drawn content (`create_file`,
`append`, `overwrite_range`, `rewrite`) subtract it from the timed span
and report it as `gen_us` after `dur_us`. The `# stat` line of such a
kind adds `gen_total_us`. Like `dur`, the value is outside the record
that a dry run and a real run share; a dry run reports `gen_us=0`. Why:
the documentation already promised that `dur_us` times the syscalls
only, and with the generator interleaved with the writes it did not. For
the role of a performance tester the split must be visible, not folded
into one number. Cost if wrong: one clock read per 1 MiB chunk, which is
negligible; and code that normalises a log by cutting at ` dur_us=` must
strip the trailing `gen_us` too, which placing `gen_us` last
guarantees.

### State, resume and signals

**Signal handlers use `SA_RESTART`, and a failed step rewinds the
generator (R19).** Review found that without `SA_RESTART` a signal could
abort the step in flight with `EINTR`, leaving the saved generator ahead
of `steps_done`. Now the step finishes and the loop sees the signal
between steps. A step that fails for any reason restores the generator to
where it was before the step, so a state written afterwards is at the
last logged step. The old record says the anchor is rewound too; in
today's code the last kind, the anchor and the model change only once an
operation has succeeded, so only the generator needs restoring. Cost if
wrong: none.

**The prefix may not be empty, `.`, `..`, or contain `/` (R20).** It
names files in the output directory. Cost if wrong: none. On Windows a
backslash is refused as well (`platform::PATH_SEPARATORS`).

**A resume writes next to its state file (R21).** A resume without
`--out-dir` or `out_dir` writes to the directory of its state file, and
a resume without a prefix takes it from the state file's name. Why: a
resume should append to the history it belongs to. Cost if wrong: none.

**`--force` truncates only after the start-up walk has succeeded
(R22).** A start that fails must not destroy the previous history. Cost
if wrong: none.

**`last_run.outcome` has more values than the first design listed
(R24).** Besides `ok` and `failed: <message>` it can be
`interrupted: SIGINT`, `interrupted: SIGTERM`, and `running` in a state
file written at a checkpoint. Cost if wrong: none. Since [#265](https://github.com/irsync-dev/irsync/pull/265) it is
`interrupted: Ctrl-C` on Windows, for every console event.

**The state records the absolute output directory, and a resume ignores
the saved `out_dir` and `prefix` (R42, final fix wave).** Before the
state is saved, `config.out_dir` is set to the canonical directory
actually used. On `--resume` the state's configuration is merged with
`out_dir` and `prefix` dropped. So R21 applies unless `--out-dir`,
`--prefix`, `--set` or a `--config` file given on this invocation says
otherwise. Neither key affects a draw, so determinism and the equivalence
of a resumed run are untouched. Cost if wrong: a user who copies a state
file to another directory and resumes it there gets the history continued
there, not in the saved `out_dir`. That is what R21 already promised.

**`--force` says what it does (R45, final fix wave).** Its help reads
"With --seed, truncate an existing log and state file for this prefix
instead of refusing". The old text, "Proceed even if safety checks
fail", promised more.

**An unreadable state file is reported with its path (R46, final fix
wave).** A `--resume` state file that cannot be read or parsed gives
`state file <path>: <error>` and exit status 2; `RunError::State`
carries the path. Before, a missing file gave only the bare OS error.

The exit statuses are 0 for a finished run, 1 for a failed operation or
another I/O error, 2 for a usage, configuration or state-file error, and
128 plus the signal number (130, 143) for an interrupt; on Windows an
interrupt is always 130. They are set in `crates/filegen/src/program.rs`.

## Consequences

### What gets better

- A run can be stopped at any step, by a signal, an error or a kill, and
  resumed. After a signal or an error the state is at the last logged
  step.
- A resume cannot split a history by accident: not from another working
  directory, and not after `$TMPDIR` changed.
- `--force` and a failed start cannot destroy a history that the new run
  never replaced.
- The log answers "what failed, on which path" from the failure line
  alone, and "how long did the file system take" apart from the
  generator.
- The YAML reader is safe Rust and maintained, and `deny.toml` carries
  no exception for it.

### What gets worse, or harder

- The key order of the log is a format. New keys can only be added where
  existing readers do not trip.
- `--fsync` alone is a usage error.
- The documented default configuration is a copy and can go stale. On
  2026-12-10 the copy in the book still shows `chmod.modes` in single
  quotes, as the first library wrote them; it reads the same.
- The configuration takes a detour through a JSON tree, so YAML values
  that JSON cannot hold are refused.
- `raw_os_error()` is `None` on a failed operation's error.

### Risks

- A change of YAML library can change how plain scalars are read, as the
  booleans showed. `strict_booleans` and a test in
  `crates/filegen/src/config.rs` hold that one case; others would show
  as a changed or refused configuration.
- A reader that takes `dur_us` as the last key of a step line is wrong
  for kinds that write content. `gen_us` is last on purpose, so cutting
  at ` dur_us=` still works.

### Open points

These were parked in the old record: real, deferred, not fixed. Each was
checked against the code on 2026-12-10 by reading it; none was run.

Configuration:

- **`--set prefix=123` fails with a type error (R26).** `--set` values
  are parsed as YAML, so a numeric prefix becomes an integer. Quote it
  (`--set "prefix='123'"`) or use `--prefix 123`. Still so.
- **`chmod.modes` rejects a YAML number (R27).** `- 644` is a type
  error ("expected a string"). The record added that an unquoted
  `- 0644` "happens to load", because `serde_yaml_ng` read a number
  with a leading zero as a string. That is no longer so:
  `serde-saphyr` reads a plain `0644` as the number 644, because
  filegen leaves its `leading_zero_numbers_as_strings` option off
  (`yaml_value` in `crates/filegen/src/config.rs`), so the unquoted
  form is now a type error too. This was found by reading the library
  (3.0.0) on 2026-12-10, not by running filegen. Modes must be quoted.
- **Validation is incomplete (R28).** It does not check that the size
  bands are in increasing order, or that lists are non-empty. A
  `size_distribution.small.max` of 0 yields 1-byte files, not empty
  ones. The two name checks of R43 were taken out of this item when they
  were fixed.
- **A size with a leading `+` (`+4K`) is accepted (R29).** Still so:
  the digits go to Rust's integer parser, which takes a sign.

Log:

- **The footer quotes the outcome when it holds a space (R31):**
  `outcome="interrupted: SIGTERM"`, while `ok` stays bare. It follows
  the quoting rule, but is easy to trip over when parsing.
- **Some errors end the run without a failure line (R32):** an error
  writing the log or a checkpoint after a step succeeded. Only the
  footer's outcome names them. (Failure lines also used to carry an empty
  path; R41 fixed that part.)
- **The progress line is hidden under `--verbose` (R34),** whose echoed
  log lines would garble it.
- **A `pressure` below 0.005 prints as `pressure=0.00` (R35).**
- **A closed stderr makes filegen panic (R36)** when it has something to
  print there (the file paths at the start, the `--verbose` echo,
  errors), because it writes with `eprintln!`.

State, resume and signals:

- **A signal during the start-up walk waits for the walk to end (was
  R33).** The handlers are installed before anything else in a run, so
  the start finishes, no step is taken, and the footer and a resumable
  state are written. On a big tree that takes seconds; a second SIGINT
  exits at once. Until [#1072](https://github.com/irsync-dev/irsync/issues/1072) the handlers came after the walk and the
  log header, and a signal before that killed filegen: it could leave
  its probe files in the tree on Windows, and an empty state file after
  `--force`.
- **The state file's rename is not followed by an fsync of its directory
  (R37),** and its temporary name is unique only per process id
  (`write_atomic` in `crates/filegen/src/state.rs`).
- **After a kill no handler can catch, the log may hold steps past the
  last checkpoint (R38).** The log is buffered. While a run goes on it
  is flushed only at checkpoints and when the buffer fills; the other
  flushes, after a failed step and at the finish, come as the run ends.
  The resumed run starts at the
  checkpoint's step after a new `# run` line, so those step numbers
  appear twice, and the tree is ahead of the state.
- **The immediate exit on a second SIGINT is not tested (from R47).** Two
  signals sent back to back can coalesce into one.
- **On Windows nothing like SIGTERM exists.** The stress harness asks a
  filegen in the background to finish its step and save with Ctrl-Break
  sent to its process group ([#551](https://github.com/irsync-dev/irsync/issues/551)). See [ADR-0020](ADR-0020-stress-harness.md).

Non-goals stated in the record: no `--print-default-config` flag (R25).

## Impact

- **Users:** people who run filegen, that is, contributors and the stress
  harness. `--fsync` needs a value. `--force` only truncates the log and
  state of a `--seed` run. A resume writes next to its state file. A bad
  state file exits 2 and names the path.
- **Wire protocol:** None. filegen does not speak irsync's protocol.
- **Stored state:** the state file is YAML, written to a temporary file,
  synced and renamed into place. Its `config` holds the absolute
  `out_dir`. State files with single-quoted modes still read. The
  `format_version` is 4 today and version 3 is still read; the steps
  from 1 to 4 came from the generators and from Windows and are told in
  [ADR-0018](ADR-0018-filegen-seeded-workload-model.md) and [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
- **Security:** the YAML reader no longer rests on machine-translated
  unsafe code. filegen never writes its log or state inside the tree it
  changes: an output directory inside the root is refused.
- **Platforms:** `SA_RESTART` handlers on Unix; the `ctrlc` crate's
  console handler on Windows, where the outcome is always
  `interrupted: Ctrl-C` and the status 130 ([#260](https://github.com/irsync-dev/irsync/pull/260), [#265](https://github.com/irsync-dev/irsync/pull/265)).
- **Dependencies:** `serde-saphyr` and `serde_json` in place of
  `serde_yaml_ng`. The change of 2026-11-20 took 2 crates out of the
  lock file and added 9.
- **Performance:** one clock read per 1 MiB chunk of generated content.
  Nothing else measured for this area.
- **Documentation:** `book/src/contributing/filegen.md` (options, output
  files, log, state file, resume, exit codes, default configuration) and
  `book/src/contributing/filegen-internals.md` (resume, platforms). The
  Windows text came with [#267](https://github.com/irsync-dev/irsync/pull/267).

## Implementation

All of it is in place. The code:

- `crates/filegen/src/cli.rs`: the flags, sizes, the output-directory
  lookup, `--set` splitting.
- `crates/filegen/src/config.rs`: the schema, the merge, validation.
- `crates/filegen/src/log.rs`: the log writer and the statistics.
- `crates/filegen/src/state.rs`: the state file.
- `crates/filegen/src/run.rs`: start and resume, the step loop,
  checkpoints, the finish.
- `crates/filegen/src/platform/unix.rs` and
  `crates/filegen/src/platform/windows.rs`: `install_interrupt`.

Migration: none was needed for the rulings here. The state file's format
versions are told in [ADR-0018](ADR-0018-filegen-seeded-workload-model.md) and [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).

### How we know it works

The final fix wave (R47) added tests that each pin a guarantee which had
no direct test:

- `cli_never_writes_beside_the_root`
  (`crates/filegen/tests/cli.rs`): a canary directory beside the root,
  reachable through an absolute and a relative symlink in the root, stays
  byte-identical (names, contents, modes, nanosecond mtimes) over 3000
  steps, and the output directory holds exactly the log and the state.
- `run_checkpoints_state` (`crates/filegen/src/run.rs`): a
  checkpoint's `rng` and `chain_state` equal those of a run that stopped
  after exactly that many steps, and resuming from a checkpoint
  reproduces the uninterrupted run's tree and step lines.
- `run_every_default_kind_appears`: after 5000 steps that exercise
  every default kind, the model equals a fresh walk of the disk.
- `cli_sigint_resumable`: SIGINT at the level of the binary exits 130
  with `outcome="interrupted: SIGINT"` and resumes like the
  uninterrupted run. It shares its body with `cli_sigterm_resumable`.

Other tests that hold rulings of this ADR, by name:
`run_force_keeps_history_when_the_walk_fails` (R22),
`run_rejects_prefixes_naming_other_dirs` (R20),
`run_resume_keeps_the_state_files_history`,
`cli_resume_appends_where_the_state_file_is` and
`cli_relative_out_dir_resumes_from_another_cwd` (R21, R42),
`cli_resume_names_a_missing_or_unreadable_state_file` (R46),
`validate_rejects_unusable_name_settings` (R43), and
`first_signal_wins_install_clears_and_syscalls_restart` in
`crates/filegen/tests/signals.rs` (R19).

For the change of YAML library, [#166](https://github.com/irsync-dev/irsync/pull/166) records that
`tools/ci.sh check deny deny-license-check` passed locally before the
strict-boolean fix, and filegen's tests, clippy and fmt after it.

### When to revisit

- A `replay` reader of the log is built: the key order and the quoting
  of the footer (R31) then have a second consumer.
- A resumed run is found to diverge after a power loss: look at R37 and
  R38 first.
- filegen is to run unattended with stderr closed, or as a service: R36.
- The YAML library changes again, or `serde-saphyr` gains a value type:
  the JSON detour could go.
- A default changes: make the book's default configuration again from a
  dry run.

## References

- [ADR-0018](ADR-0018-filegen-seeded-workload-model.md): the workload that this configuration, log and state serve.
- [ADR-0020](ADR-0020-stress-harness.md): the stress harness, which starts, stops and resumes filegen and
  reads its log.
- [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md): why the advisory exception was unwelcome and why a new release
  is left to age before it is taken.
- [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md): filegen on Windows, and the keys it added to the log and state.
- [#154](https://github.com/irsync-dev/irsync/issues/154): advisories counted against the lock file; [#166](https://github.com/irsync-dev/irsync/pull/166) is part
  of it.
- [#166](https://github.com/irsync-dev/irsync/pull/166): `serde-saphyr` replaces `serde_yaml_ng`.
- [#260](https://github.com/irsync-dev/irsync/pull/260), [#265](https://github.com/irsync-dev/irsync/pull/265): the signal code moves behind the platform module,
  and Windows gets its console handler.
- [#487](https://github.com/irsync-dev/irsync/pull/487), for [#484](https://github.com/irsync-dev/irsync/issues/484): `fs=` in the `# run` line and the state.
- [#562](https://github.com/irsync-dev/irsync/pull/562): the upgrade to `serde-saphyr` 3.0.
- `book/src/contributing/filegen.md`: the reference for everything a
  user of filegen sees.
