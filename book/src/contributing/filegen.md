# Generating test trees with filegen

Part of [Testing](testing.md): the tool that changes the tree in every stress loop.

`filegen` simulates the use of a POSIX filesystem, and, with fewer operations,
of an NTFS one (see [On Windows](#on-windows)). It walks a Markov chain of
filesystem operations (create, append, truncate, rename, symlink, hard link,
chmod, set mtime, punch a hole, remove a subtree, and more) and applies each
one somewhere in a directory tree. Every decision, the bytes written
included, comes from a seeded generator, so a run is reproducible from its
seed and can be resumed from its saved state as if it had never stopped. It
shares no code with irsync or fileset. Even its WTF-8 code for Windows names
is its own, held to the same format as theirs by a shared file of test cases
(see [the internals](filegen-internals.md)).

It is the mutating half of the stress loop: `filegen run` mutates a source
tree, `fileset update` records it in the tree's manifest, irsync carries
tree and manifest to another host, and `fileset check` there confirms that
every change arrived. [irsync-stress](stress.md) runs that loop. filegen
only mutates, logs and records. Every step is timed, so a run is also a
performance trace of the filesystem under test.

How the chain, targets, sizes and resume work, and how to extend it, is on
[How filegen works](filegen-internals.md).

The design and the calls made while building it are in
[ADR-0018](../../../docs/adr/ADR-0018-filegen-seeded-workload-model.md)
(the workload model) and
[ADR-0019](../../../docs/adr/ADR-0019-filegen-config-log-and-resume.md)
(the configuration, the log and resume).

## Generate a tree

Build it with `cargo build -p filegen` (or `--release`); the binary is
`target/debug/filegen`. The tree must be an existing directory, empty or
populated. Keep the output directory outside it:

```sh
mkdir -p ~/src-tree
filegen run --seed 42 --steps 1000 --out-dir /tmp/fg ~/src-tree
```

This writes `/tmp/fg/filegen-42.log` and `/tmp/fg/filegen-42.state.yaml`.

Continue the same history later, from its state file:

```sh
filegen run --resume /tmp/fg/filegen-42.state.yaml --steps 1000 ~/src-tree
```

Bound the tree's size and change any configuration key on the command line:

```sh
filegen run --seed 7 --steps 1000 --max-total-size 1G --max-file-size 16M \
    --set content.pattern_fraction=0.2 --out-dir /tmp/fg ~/src-tree
```

Draw and log the steps without touching the tree:

```sh
filegen run --seed 42 --steps 1000 --dry-run --out-dir /tmp/fg ~/src-tree
```

To see every configuration key with its default, make a one-step dry run and
read the `config:` block of its state file, as in
[Configuration](#configuration).

## Reference

### Command

```
filegen run [OPTIONS] --steps <N> (--seed <S> | --resume <STATEFILE>) <PATH>
```

`<PATH>` must be an existing directory, empty or populated.

- `--steps <N>`: operations to perform in this invocation (required)
- `--seed <S>`: start a fresh run from this 64-bit seed
- `--resume <STATEFILE>`: continue from a previous run's state file; exactly
  one of `--seed` and `--resume` is required
- `--config <FILE>`: YAML configuration file; every key is optional
- `--out-dir <DIR>`: where the log and state file go (see below)
- `--prefix <PREFIX>`: base name of the output files instead of
  `filegen-<seed>`; must not be empty, `.`, `..`, or contain `/` (on
  Windows, nor `\`)
- `--set <KEY=VALUE>`: set any configuration key by its dotted path, value
  parsed as YAML (repeatable), e.g. `--set content.pattern_fraction=0.2`
- `--pace <PACE>`: when each step starts. `fast` (the default) never waits;
  `steady:<N>` starts at most N steps a second; `bursts:<ON_MS>:<OFF_MS>`
  runs flat out for ON_MS milliseconds, then waits OFF_MS, and repeats. Pace
  only decides when a step starts, never which one, so it does not change
  the tree a seed makes. irsync-stress uses it for `--concurrent`.
- `--dry-run`: draw and log every step, update the model, but touch nothing
- `--force`: with `--seed`, truncate an existing log and state file for this
  prefix instead of refusing
- `--no-space-check`: warn instead of refusing when the tree's volume has
  less room than `max_total_size` still allows (see below)
- `-q, --quiet`: no progress line and no file paths on stderr
- `-v, --verbose`: echo every log line to stderr (hides the progress line)
- `--max-total-size <SIZE>`, `--max-file-size <SIZE>`, `--max-depth <N>`,
  `--max-path-len <N>`, `--remove-tree-max-entries <N>`,
  `--checkpoint-steps <N>`, `--fsync <true|false>`: the top-level
  configuration keys of the same name. `--fsync` takes a value.

Sizes are plain bytes or carry a `K`, `M`, `G` or `T` suffix (powers of
1024). Precedence, lowest first: built-in defaults, the resumed state's
`config` (without `out_dir` and `prefix`, see below), the `--config` file,
`--set`, the dedicated flags. Unknown keys
are an error, `max_file_size` may not exceed `max_total_size`, the
`names.classes` weights may not all be 0, and no `names.extensions` entry
may contain `/` or NUL.

Before the first step, a run also checks the tree's volume:

- `max_file_size` must fit in one file there. On FAT32 a file holds at most
  4 GiB - 1 bytes, so a larger `max_file_size` is refused.
- The volume must have room for what the tree may still grow by:
  `max_total_size` less the bytes the tree holds now. If it has less free,
  the run is refused before it writes anything, and the message says how
  much is missing. With `--no-space-check` it warns instead and runs; it
  then stops with an error when the volume is full. The check counts the
  bytes of the files, not the room the file system needs to store them, so
  leave some to spare. A dry run writes nothing and is not checked.

### Output files

The output directory is, first that is set: `--out-dir`, the `out_dir`
config key, `$FILEGENTMP`, `$TMPDIR`, `/tmp`. A relative directory is
resolved against the current directory, and the state file records the
absolute directory used. A `--resume` ignores the `out_dir` and `prefix`
saved in its state file: unless `--out-dir`, `--prefix`, `--set` or a
`--config` file given on that invocation says otherwise, it writes to the
directory of the state file under the prefix taken from the state file's
name, whatever the current directory or the environment. So a resumed run
keeps appending to the same history: the log is appended to across
resumes, each invocation adding its own `# run` header. Both paths are
printed to stderr at the start unless `-q`. With the default prefix and
seed 42:

| | real run | `--dry-run` |
| --- | --- | --- |
| log | `filegen-42.log` | `filegen-42.dry.log` |
| state | `filegen-42.state.yaml` | `filegen-42.dry.state.yaml` |

filegen refuses to start (exit 2) when:

- the output directory is, or lies inside, `<PATH>` (after resolving symlinks);
- a `--seed` run finds either output file already present; the message names
  the ways out: `--resume` to continue that history, `--prefix` to start a
  separate one, `--force` to truncate both. With `--force` the files are
  truncated only after the initial walk of the tree succeeded;
- a dry-run state file is resumed without `--dry-run`, or a real one with it;
- the state file's `format_version` is not 3 or 4 (a version 1 file comes
  from an older content generator, whose bytes the same seed no longer
  reproduces; a version 2 file from rand 0.8, whose sampling made
  different choices from the same seed);
- a `--resume` state file that was written on the other platform family, or
  with other capabilities than this machine has (see
  [On Windows](#on-windows));
- the canonical root length plus `max_path_len` reaches `PATH_MAX`.

### Log

One line per step, `key=value` pairs in a fixed order:

```
step=<n> ts=<RFC 3339, µs, UTC> op=<kind> path="<rel>" [to="<rel>"] [dry=1] [bytes=<n>] [<detail>=<v> ...] [post=<stat>] [post_to=<stat>] [pressure=<0.xx>] dur_us=<n> [gen_us=<n>]
```

The `# run` header line ends in `platform=<unix|windows>`, `caps=<list>`
and `fs=<name>`: the system that made the run, the capabilities found there
(`symlinks`, `hardlinks` and `sparse` joined with `,`, or `-` for none),
and the tree's file system (`NTFS`, `ReFS`, `FAT32` or `exFAT`; `-` on
Unix, where filegen does not look). On Unix it ends in
`platform=unix caps=symlinks,hardlinks,sparse fs=-`.

`step` counts across resumes. Paths are relative to the root, quoted and
escaped (`\"`, `\\`, and `\xhh` for control bytes and invalid UTF-8) so any
name round-trips. `bytes` is the data written, when non-zero. Details
include `size`, `content` (`random`, `zeros`, `repeat_byte`,
`repeat_block`), `offset`/`len`, `mode`, `mtime`/`class`, `target`,
`target_kind`, `absolute`, `entries` and `emulated=1` (a hole written as
zeros). `pressure` appears while the total-size reweighting is in effect.
`post` is the stat of `path` right after the step, as
`kind:size:mode_octal:mtime_ns`: `f` file, `d` directory, `l` symlink,
`p` fifo, `c` or `b` device (and `s` for a socket); the size in bytes, the
mode bits in octal (0 on Windows), the modification time in nanoseconds since
the epoch. It is `-` when the path is absent after the step (a delete or a
rename away). `post_to` is the same for `to`, and appears only for steps
that have a `to`. Neither appears in a dry run, which touches nothing.
The stress harness reads them to rebuild what the source held.
`dur_us` times the filesystem syscalls only (including `fsync` if enabled),
not the choice of operation. An operation that writes drawn content
(`create_file`, `append`, `overwrite_range`, `rewrite`) generates the bytes
in 1 MiB chunks between its writes; that time is taken out of `dur_us` and
reported as `gen_us`, so `dur_us` measures the filesystem whatever the
generator costs. A failed step is logged as
`step=<n> ts=... op=<kind> path="<rel>" [to="<rel>"] error="<os error>"`,
naming the path the failing call acted on (for a create, the new entry;
`to` for a rename or hard link).

From a real run (paths shortened; `post` is `f:44002:664:...`, a 44002-byte
file with mode 0664 whose mtime is 2026-10-20T14:24:51.571Z):

```
# run seed=42 start_step=0 steps=1000 log="/tmp/fg/filegen-42.log" state="/tmp/fg/filegen-42.state.yaml" config="-" dry_run=0 started=2026-10-20T14:24:51.569059Z platform=unix caps=symlinks,hardlinks,sparse fs=-
step=6 ts=2026-10-20T14:24:51.571654Z op=append path="2yg5uow38.jpg/f4rx i3iipl66u7pmc1e.bin" bytes=30165 size=44002 content=random post=f:44002:664:1792506291571000000 dur_us=1208 gen_us=12
...
# end steps_done=1000 outcome=ok elapsed_ms=7638
# stat op=create_file count=219 bytes=117340131 p50_us=109 p99_us=156217 max_us=156975 gen_total_us=48112
# stat op=append count=183 bytes=74836731 p50_us=27 p99_us=156299 max_us=156307 gen_total_us=30577
```

The `# end` line is followed by one `# stat` line per kind seen in this
invocation; the percentiles are over `dur_us`, and kinds that write drawn
content add `gen_total_us`, the sum of their `gen_us`. `outcome` is `ok`, `"failed: <message>"` or
`"interrupted: SIGINT"` / `"interrupted: SIGTERM"` (on Windows the console
event: `"interrupted: Ctrl-C"`, `Ctrl-Break`, `console closed`, `logoff` or
`shutdown`). A dry run marks each
step line `dry=1` and logs `dur_us=0` (and `gen_us=0` where the kind
reports it).

A step whose drawn kinds all lack a target, and where even the fallback,
`create_file` in the root, finds no name that fits (for example with a tiny
`max_path_len`), does nothing: it logs no step line and does not advance
`steps_done`, but counts toward `--steps`. The `# end` line then ends in
`skipped=<n>`, the outcome stays `ok`, and unless `-q` one warning on stderr
says how many steps were skipped.

### State file

A YAML document, written to a temporary file and renamed into place:

- `format_version`: 4. A version 3 state is still read, as a Unix state with
  every capability.
- `seed`: the seed the history started from
- `steps_done`: steps completed over all runs of this history
- `rng`: the ChaCha8 chain generator state (`seed`, `stream`, `word_pos`);
  file bytes come from Xoshiro256++ seeded by a draw from it, so they need
  no state of their own
- `chain_state`: `last_kind` (the previous operation) and `anchor` (the
  escaped relative path of the directory it touched; `''` is the root)
- `dry_run`: whether a dry run wrote it
- `platform` and `caps`: the system the history started on, `unix` or
  `windows`, and the capabilities found there (`symlinks`, `hardlinks` and
  `sparse`, each true or false). A resume must find the same. A state
  without `hardlinks`, written before it was a capability, has them.
- `fs`: on Windows, the tree's file system. A resume must be on the same
  one. Missing on Unix and in older states, and then not checked.
- `config`: the effective configuration, fully expanded, with `out_dir` the
  absolute output directory used; usable as `--config`
- `tree`: `entries` and `total_bytes` as filegen last knew them (advisory)
- `last_run`: `started`, `finished`, `steps` (this invocation), `outcome`
  (as in the log, or `running` for a checkpoint), and `summary`, the
  per-kind statistics of the `# stat` lines

### Resume, interrupts and checkpoints

On `--resume` filegen does not trust the state file's picture of the tree:
it walks the tree afresh and rebuilds its model, then continues from the
saved generator state. If the tree is as the previous run left it, the
result is identical to an uninterrupted run (same tree, same step lines).
If the tree was altered in between, the run continues deterministically from
the altered tree, reproducible but no longer identical; compare `tree` in
the state file with the tree to notice.

SIGINT and SIGTERM let the step in flight finish, then write the log footer
and the state file and exit 130 or 143; the state is resumable. A second
SIGINT during that shutdown exits 130 at once without writing. A signal that
arrives while filegen is still starting (reading its configuration, walking
the tree) lets the start finish: the run then ends before its first step, with
a log footer and a resumable state like any other. On a big tree the walk can
take seconds; a second SIGINT does not wait for it.

Every `checkpoint_steps` steps (default 1000) the state file is rewritten
with outcome `running` and the log is flushed, so a kill no handler can
catch loses at most that many steps of generator position. The tree, and
possibly the log, are then ahead of the checkpoint: a resume starts again at
the checkpoint's step (its `# run` line shows `start_step`), so the log can
hold a few step numbers twice, and the tree is in the "altered" case above.

### Exit codes

- `0`: all steps done
- `1`: an operation failed (the failure line, footer and state are written,
  with the generator rewound to before that step), or another I/O error
- `2`: usage, configuration or state-file error, or a refusal above; a
  `--resume` state file that is missing, unreadable or invalid is reported
  as `state file <path>: <error>`
- `130` / `143`: interrupted by SIGINT / SIGTERM (128 + signal number). On
  Windows the interrupt is always 130.

### Safety

filegen never writes outside the root: every target comes from its model of
the tree, and the output directory may not lie inside it. Some entries are
off limits: never targets, never descended into, and a directory holding
one is never removed or renamed. They are entries named `.fileset*` at any
depth, entries on another filesystem (mount points), sockets and other
unknown file types, and entries the start-up walk cannot stat. Unless
filegen runs as root, they are also:

- any directory it cannot list;
- any entry not owned by its effective uid;
- any regular file without owner read and write (`mode & 0o600 != 0o600`,
  such as the `0444` files of a git checkout);
- any directory without owner read, write and search
  (`mode & 0o700 != 0o700`).

As root these four do not apply, and a directory that cannot be listed
(because it vanished during the walk) is kept as an empty directory.
filegen's own `chmod` always keeps owner read and write (and search on
directories), so, with a umask that keeps the owner's bits (any usual one),
nothing filegen creates ever becomes off limits. Absolute
symlink targets may point outside the root, but filegen only creates the
link.

### On Windows

`filegen` builds and runs on Windows, on x86_64 and ARM64, with the tree on
a local NTFS, ReFS, FAT32 or exFAT volume. `cargo build -p filegen` makes `target\debug\filegen.exe`. `irsync-stress`
and `irsync-netstress` build there and pass their unit tests, but do not
run on Windows yet.

The default output directory is `/tmp` on every system, which on Windows is
`\tmp` on the current drive. Give `--out-dir`, or set `FILEGENTMP`.

**Operations.**

| Group | Operations | On Windows |
| --- | --- | --- |
| Content | `create_file`, `append`, `truncate`, `overwrite_range`, `rewrite` | yes |
| Sparse | `punch_hole` | yes, if the volume takes sparse files |
| Tree | `mkdir`, `rmdir`, `remove_tree`, `delete_file`, `rename` | yes |
| Replace | `rename_over` | regular files only |
| Links | `hardlink` | if the volume takes hard links, up to 1023 links to a file |
| Symlinks | `symlink`, `repoint_symlink`, `delete_symlink` | if this user may create symlinks |
| Time | `set_mtime` | yes, in the volume's steps (see "File systems") |
| POSIX only | `mkfifo`, `chmod`, `set_xattr`, `chown`, `mknod` | never |

`rename_over` takes regular files only, on every system. On Windows a rename
cannot replace a directory, and `filegen` never asks it to.

**Capabilities.** Three things depend on the machine and the volume, not only on
the system. At the start of a run `filegen` finds them by trying, with a
file named `.filegen-probe-<pid>` that it removes again:

- `symlinks`: this user may create a symlink. That needs Developer Mode, an
  elevated process or the symlink privilege.
- `hardlinks`: the volume takes hard links. FAT32 and exFAT do not.
- `sparse`: the volume takes sparse files.

If the probe file is there already, left by a run that was killed, the run
stops with an error that names it. It can be deleted.

A real run tries in the tree. A dry run touches nothing in the tree, so it
tries in the output directory. If the two are on different volumes, a dry
run may not predict the real run. On Unix every capability is taken to be
there and nothing is tried.

**What is turned off.** An operation that cannot run here gets weight 0 and
the run says so once, on stderr unless `-q`:

```
filegen: not available here, weight set to 0: mkfifo, chmod, set_xattr, chown, mknod
```

The always-disabled kinds on Windows are `mkfifo`, `chmod`, `set_xattr`,
`chown` and `mknod`. Without the symlink capability `symlink`,
`repoint_symlink` and `delete_symlink` join them, without hard links
`hardlink`, and without sparse support `punch_hole`. So one YAML config runs on both systems. If zeroing these kinds
leaves a row of the weight table with nothing to draw, the configuration is
refused and the message says so.

**File systems.** At the start of a run `filegen` reads the tree's file
system and keeps to what it can store:

| File system | Symlinks | Hard links | Sparse files | Times | Largest file |
| --- | --- | --- | --- | --- | --- |
| NTFS | yes | yes | yes | 100 ns steps, from 1601 | no limit filegen reaches |
| ReFS | yes | yes | yes | 100 ns steps, from 1601 | no limit filegen reaches |
| FAT32 | no | no | no | 2 s steps, 1980 to 2107 | 4 GiB - 1 |
| exFAT | no | no | no | 2 s steps, 1980 to 2107 | no limit filegen reaches |

The table is what Windows 11 did on real volumes. The ReFS row is a
current ReFS; older versions lacked hard links, and the probe finds that.
exFAT has a field for 10 ms steps, but Windows rounds a write time up to the
next even second, as on FAT32. `set_mtime` draws its time as everywhere,
moves it into the volume's years and rounds it down to the volume's step,
so the `mtime=` it logs is the time on disk. A tree on any other file
system, or on a network share, is refused with a message that says so.

USB sticks and SD cards are often smaller than `max_total_size`; the run
then stops before it starts, as described under "Command".

**Reproducibility** holds per platform family, capability set and file
system. The same seed gives the same run on any Windows machine that has the
same capabilities and file system, and a different run from Unix. The log's
`# run` line and the state file record all three, and a `--resume` refuses a
state written on the other family, with other capabilities or on another
file system, because the run would no longer be the one the seed gave. A state file of version 3 is read as a Unix state with every
capability, so a run in progress resumes as before.

**Names.** `filegen` never makes a name NTFS forbids (`<`, `>`, `:`, `"`, `|`,
`?`, `*`, `\` and the code points below U+0020). It counts a name's length
in 16-bit units, 255 at most (`names.max_len`). A path stays under the
system's 32,767 units: `filegen` counts it in bytes (`max_path_len` plus the
root), which is never fewer.
No two names in a directory differ only by case or normalisation. The
`awkward` class makes a trailing dot or space on both systems. On Windows
`names.edge_rate` (default 0.02) is the share of names that are further edge
cases NTFS allows: a word with one unpaired surrogate in it, or a reserved
device name (`CON`, `PRN`, `AUX`, `NUL`, `COM1`, `LPT1`), with an extension
half the time. Unix ignores the key, and a seed's names there do not change.
The log writes the bytes of an unpaired surrogate as `\xhh`, like a name that
is not UTF-8 on Unix.

**Symlinks.** Windows has file symlinks and directory symlinks. `filegen`
makes the kind that matches the target, and a file symlink for a dangling
target. A relative target is written with `\`. An absolute target is written
in the form `read_link` returns: the `\\?\` prefix is left off when the path
is short and means the same without it. That way the bytes written, logged and
read back agree. For a device name that form depends on the Windows build.

**Off limits.** Entries on another volume, junctions and other reparse
points that are not symlinks, and entries the start-up walk cannot stat are
off limits, as on Unix. So is any entry with the read-only attribute: a change
to it would fail again on every resume. `filegen` never sets that attribute.
There is no owner check and no mode check, and the mode in a `post=` stat is 0.

**Files another program holds.** Antivirus, the search indexer or any other
program that holds a file open without sharing it makes a step on that file
fail with a sharing violation (os error 32). The run stops as on any failed
step: the log gets the step's `error=` line, the footer and the state are
written, and `filegen` exits with status 1. Once the file is free, `--resume`
goes on from the last step that was done.

**Interrupts.** On Windows the first console event lets the step in flight
finish, writes the log footer and the state, and exits with 130. A second
event exits at once, without writing. The log names the event that
arrived, and the exit status is 130 for each.
Windows treats the events differently once the handler returns:

- For Ctrl-C and Ctrl-Break the process carries on, so the step finishes and
  the state is saved.
- For closing the console window, logoff and shutdown, Windows ends the process
  shortly after the handler returns. A saved state is not guaranteed there.
  The checkpoints (every `checkpoint_steps` steps) are what a resume then
  starts from.

From another process, the polite stop is Ctrl-Break sent to the process
group `filegen` leads (`GenerateConsoleCtrlEvent`), which works when the two
share a console. The stress harness starts `filegen` in a group of its own
for that.

**`unsafe`.** The Windows code has seven `unsafe` blocks, each with its
`// SAFETY:` comment: `GetFileInformationByHandleEx` reads a reparse point's
tag, `DeviceIoControl` marks a file sparse and zeroes a range, four calls
read the tree's volume (`GetVolumePathNameW`, `GetDriveTypeW`,
`GetVolumeInformationByHandleW` and `GetDiskFreeSpaceExW`), and
`SetConsoleCtrlHandler` installs the console event handler. `punch_hole`
is crate-private, because the second block is sound only for the files the crate
opens itself.

**Testing on other file systems.** `cargo test -p filegen` runs filegen on
ReFS, FAT32 and exFAT when `FILEGEN_TEST_REFS`, `FILEGEN_TEST_FAT32` and
`FILEGEN_TEST_EXFAT` each name a directory on such a volume, for example
`R:\`. It checks the `# run` line's capabilities and file system, and that
every `mtime=` logged is the time on disk. A test whose variable is not set
prints a `skipping:` line and passes; CI has no such volumes. To make them,
create a Dev Drive (Settings, System, Storage, Disks & volumes, which makes
ReFS on a virtual disk), or virtual disks formatted FAT32 and exFAT with
`diskpart` or `New-VHD` and `Format-Volume` (both need an administrator).
Windows formats FAT32 only up to 32 GB.

### Configuration

The state file always carries the effective configuration with every
default filled in, so the way to see the schema is a one-step dry run (for
example `filegen run --seed 1 --steps 1 --dry-run --out-dir /tmp/x <DIR>`)
and the `config:` block of `/tmp/x/filegen-1.dry.state.yaml`. The defaults
from such a run, with comments added, nested values in YAML flow style, and
`out_dir` put back to its default `null` (a state file records the directory
used); it loads as `--config` and yields the default configuration:

```yaml
out_dir: null
prefix: null
max_total_size: 4G
max_file_size: 256M
max_depth: 32
max_path_len: 900
remove_tree_max_entries: 1000
fsync: false
checkpoint_steps: 1000
# A new file is empty with weight `empty`, else log-uniform within a band:
# small from 1 byte, medium from small.max, large from medium.max to max_file_size.
size_distribution:
  empty: 0.05
  small: {weight: 0.65, max: 64K}
  medium: {weight: 0.25, max: 8M}
  large_weight: 0.05
# This fraction of writes uses one of `patterns` instead of random bytes.
content:
  pattern_fraction: 0.05
  patterns: [zeros, repeat_byte, repeat_block]
  block_size: 4K
# Relative weights of the name styles. Names are unique per directory under
# case folding and NFC normalisation, on every platform.
names:
  classes: {plain: 70.0, spaces: 8.0, dotfile: 5.0, unicode: 8.0, long: 3.0, awkward: 6.0}
  extensions: [txt, bin, jpg, log, dat, md, json, '']
  max_len: 255
  # The share of names that are edge cases: on Windows only, ignored on Unix.
  edge_rate: 0.02
# file/dir/dangling weight the target kind; absolute is a probability.
symlink: {file: 0.5, dir: 0.2, dangling: 0.3, absolute: 0.2}
# Modes are quoted octal strings. special_weight is the chance of adding one
# of suid, sgid, sticky. Owner rw (rwx on directories) is always kept.
chmod:
  modes: ['0644', '0600', '0755', '0700', '0664', '0775', '0444', '0555']
  special_weight: 0.05
# Class weights. Times are drawn relative to 2026-10-20T00:00Z, not the clock.
mtime: {recent: 0.6, distant: 0.3, future: 0.1, distant_years: 40, future_years: 5}
# Where a target is drawn from: below the directory the previous step
# touched, below its parent, or anywhere.
locality: {same_dir: 0.6, parent: 0.2, anywhere: 0.2}
# Previous kind -> next kind. A kind that is 0 in every row never occurs.
weights:
  create_file: {create_file: 15, append: 30, truncate: 3, overwrite_range: 20, rewrite: 3, punch_hole: 0.7, delete_file: 2, mkdir: 3, rmdir: 1, remove_tree: 0.5, rename: 3, rename_over: 1, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 1, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  append: {create_file: 25, append: 20, truncate: 4, overwrite_range: 15, rewrite: 3, punch_hole: 1, delete_file: 4, mkdir: 5, rmdir: 3, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 1, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  truncate: {create_file: 20, append: 20, truncate: 2, overwrite_range: 15, rewrite: 5, punch_hole: 1, delete_file: 4, mkdir: 4, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 1, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  overwrite_range: {create_file: 20, append: 20, truncate: 4, overwrite_range: 15, rewrite: 3, punch_hole: 1, delete_file: 4, mkdir: 4, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 1, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  rewrite: {create_file: 20, append: 18, truncate: 4, overwrite_range: 15, rewrite: 3, punch_hole: 1, delete_file: 4, mkdir: 4, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 1, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  punch_hole: {create_file: 20, append: 18, truncate: 4, overwrite_range: 15, rewrite: 3, punch_hole: 1, delete_file: 4, mkdir: 4, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 1, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  delete_file: {create_file: 25, append: 12, truncate: 2, overwrite_range: 10, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 6, rmdir: 3, remove_tree: 2, rename: 4, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  mkdir: {create_file: 45, append: 2, truncate: 1, overwrite_range: 2, rewrite: 1, punch_hole: 0.5, delete_file: 1, mkdir: 20, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 1, symlink: 3, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.5, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  rmdir: {create_file: 20, append: 8, truncate: 2, overwrite_range: 6, rewrite: 2, punch_hole: 0.5, delete_file: 4, mkdir: 12, rmdir: 4, remove_tree: 3, rename: 4, rename_over: 2, symlink: 3, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.5, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  remove_tree: {create_file: 20, append: 8, truncate: 2, overwrite_range: 6, rewrite: 2, punch_hole: 0.5, delete_file: 4, mkdir: 12, rmdir: 3, remove_tree: 3, rename: 4, rename_over: 2, symlink: 3, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.5, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  rename: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  rename_over: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  symlink: {create_file: 15, append: 10, truncate: 2, overwrite_range: 8, rewrite: 2, punch_hole: 0.5, delete_file: 3, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 6, repoint_symlink: 5, delete_symlink: 4, hardlink: 0.5, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  repoint_symlink: {create_file: 15, append: 10, truncate: 2, overwrite_range: 8, rewrite: 2, punch_hole: 0.5, delete_file: 3, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 6, repoint_symlink: 5, delete_symlink: 4, hardlink: 0.5, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  delete_symlink: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  hardlink: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  mkfifo: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  chmod: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  set_mtime: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  set_xattr: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  chown: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
  mknod: {create_file: 20, append: 15, truncate: 4, overwrite_range: 12, rewrite: 3, punch_hole: 0.7, delete_file: 6, mkdir: 5, rmdir: 2, remove_tree: 1, rename: 3, rename_over: 2, symlink: 2, repoint_symlink: 1, delete_symlink: 1, hardlink: 0.7, mkfifo: 0.5, chmod: 3, set_mtime: 3, set_xattr: 0, chown: 0, mknod: 0}
xattr:
  names: [user.filegen.a, user.filegen.b, user.filegen.c, user.filegen.d]
  max_value: '256'
chown: {uids: [], gids: []}
mknod: {char_fraction: 0.5}
```

`set_xattr`, `chown` (which also needs ids in `chown.uids` or `chown.gids`,
and the privilege to give files away) and `mknod` (skipped unless root) are
off by default through zero columns in `weights`. Above 80% of
`max_total_size` a pressure rises linearly from 0 to 1 at the cap, damping
the kinds that grow the tree and boosting those that shrink it; the log
shows it as `pressure=`.
