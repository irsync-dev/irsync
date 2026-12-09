# irsync-stress: implementation decisions

This file records the rulings made while implementing the `irsync-stress`
crate from `docs/superpowers/specs/2026-10-21-stress-harness-design.md` and
`docs/superpowers/plans/2026-10-21-stress-harness.md`, the irsync bugs the
harness has found, and the outcome of its acceptance run. Design-level
decisions live in the spec; this file covers the calls made during execution
that the spec and plan did not settle, or where the shipped code differs from
the spec. Each entry names what was decided, why, and what it costs if the
ruling turns out to be wrong. The spec itself was not amended; where it and
the code disagree, the code is what shipped and the entry says so.

## The spec's "left to the builder" items

1. **Timeouts and bounds.** The daemon has 15 s to print its startup lines.
   Stopping it sends SIGINT and waits up to 10 s, then SIGKILL. Joining a
   log-copier thread, and draining the daemon's stdout after it has exited,
   are each bounded at 1 s. `DaemonLog::tail`, used in error messages, reads
   the last 64 KiB of the log. Why: every wait must end, so that a wedged
   child cannot hang the harness (or CI), and a 64 KiB tail bounds memory on
   a long run. Cost if wrong: a slow machine could see a spurious "daemon did
   not start" (raise the 15 s), or a daemon that needs longer than 10 s to
   shut down is killed rather than stopped cleanly.

2. **Sentinel file.** The first sync carries `.irsync-stress-ping` in the
   source tree, with content `seed=<seed> started=<timestamp>\n`. Why: the
   sentinel round proves the daemon, keys and export work before any filegen
   output is involved, so a setup fault is not confused with a transfer
   fault; the content makes the file unique per run. The file stays in the
   tree and filegen may change or delete it. Cost if wrong: a name clash
   with a generated file is possible in principle; the dot-prefix makes it
   unlikely.

3. **The daemon pid is in `run.toml`** (`[daemon] pid`), next to its endpoint
   id and address. Why: the SIGINT end-to-end test needs it to check that
   the daemon is gone after the harness is signalled, and it is useful to
   anyone looking at a leftover process. Cost if wrong: none beyond an extra
   field; a stale pid is only informative.

4. **Signal handling.** A SIGINT/SIGTERM handler sends SIGINT to the
   current foreground child (the client, filegen or fileset run the harness
   is waiting for, if any), then to the daemon, and calls `_exit(130)`. Each
   pid sits in its own atomic slot: `process::status` and `process::output`
   store the child's pid between spawn and wait and clear it afterwards;
   `run` stores the daemon's pid once it is up and clears it after stopping
   it. Both signals are blocked on the spawning thread from before each
   spawn until the pid is stored, so a signal arriving in between is
   delivered afterwards, with the pid set. Because std does not reset a
   child's signal mask, `process::spawn` unblocks both signals in every
   child with `pre_exec`; without it the daemon would inherit the block and
   never see the SIGINT sent to it. Why: the handler can do only
   async-signal-safe work (atomic loads, `kill`, `_exit`), and the harness
   runs at most one foreground child at a time, so two fixed slots cover
   every child; a `kill` of the harness from outside the terminal then
   stops its children too, not only a terminal Ctrl-C. Cost if wrong: a
   child that ignores SIGINT can still outlive the harness, which does not
   wait for it; and in the instant between a child being reaped and its
   slot being cleared, a signal could reach a process that has reused the
   pid (vanishingly unlikely, and only SIGINT).

5. **`process::spawn` retries on ETXTBSY** (10 ms apart, up to 100
   attempts), and every child goes through it. Why: parallel unit tests
   write fake scripts and execute them, and on Linux a fork in another
   thread can briefly hold the script's write descriptor, so exec fails with
   ETXTBSY; this hit about one run in eight. Cost if wrong: a genuinely stuck
   ETXTBSY delays a failure by up to one second.

6. **The CI end-to-end test deviates from the spec's invocation.** It passes
   `--filegen-set names.max_len=200`, which the spec's CI invocation did not
   have, so the known NAME_MAX bug (below) cannot make it flaky; it uses a
   fixed seed; and it bounds each harness run to 300 s, with a guard that
   stops a stray harness on failure. Why: a test that fails because of a
   known, unfixed bug in the product is noise, and a hung child must not
   hang CI. Cost if wrong: the test does not exercise long names; once the
   bug is fixed the `--filegen-set` can be dropped. **Dropped on
   2026-10-21** with the NAME_MAX fix below; the test now runs filegen's
   default names.

7. **`--max-file-size` and `--filegen-set` exist.** The design review added
   them. Why: filegen refuses a total cap below its 256M per-file default,
   so a small `--max-total-size` is unusable without `--max-file-size`;
   `--filegen-set` is also the way to apply the NAME_MAX workaround. Cost if
   wrong: two more flags to maintain.

8. **Exit classification.** Client exit 23 is a failed iteration (harness
   exit 1); any other non-zero client exit is a harness error (exit 2). After
   exit 23 the manifest comparison and `fileset check` still run, because the
   check report is the main diagnostic. Currently, if the destination
   manifest is missing after an exit 23, that is exit 2 (in `verify.rs`)
   rather than a failed iteration. Why: 23 means the transfer was partial, a
   finding about irsync; other codes mean the invocation itself is wrong.
   Cost if wrong: the missing-manifest case is reported as a harness error
   when it should be a failed iteration; noted as a follow-up.

9. **Tool lookup.** Each tool is looked up next to the harness binary first,
   then on `PATH`; `--irsync`, `--filegen` and `--fileset` override. Why: a
   `cargo build --workspace` puts all binaries in one directory, so the
   freshly built tools are used rather than whatever is installed. Cost if
   wrong: an installed older tool on `PATH` is used when the sibling is
   missing; `run.toml` records the paths and versions so this is visible.
   `cargo test -p irsync-stress` alone does not build the other binaries, so
   `cargo build --workspace` is needed first.

10. **Log content.** The client's stdout is appended to the iteration log
    along with its stderr. filegen's stdout is discarded and its stderr is
    appended to `logs/filegen.stderr.log` (every filegen run of the
    harness, fill and mutations, in one file); a filegen failure names that
    file and filegen's own log `filegen/filegen-<seed>.log`. The daemon and
    client logs contain ANSI colour codes, because irsync's tracing output
    is coloured. Why: nothing the client prints should be lost, and a
    filegen error must survive an unattended run rather than scroll past on
    a terminal nobody watches. Cost if wrong: filegen's progress output no
    longer shows on the terminal; logs need `less -R` or an
    escape-stripping filter to grep cleanly.

11. **No client inactivity `--timeout`.** The harness passes no
    `--timeout` to the irsync client. Why: the spec left it open, and a
    hung client is itself a finding about irsync that should be visible as
    such, with the daemon and client logs showing where it stopped, rather
    than turned into an exit code. Cost if wrong: an overnight run can hang
    silently until someone looks. Workaround: pass `-- --timeout N`; with
    the harness's `--reconnect 0` the client then fails, and the harness
    exits 2 naming the client and daemon logs.

12. **Stopping on Windows** (#551). Windows has no signals, so each child
    starts as the leader of a process group of its own
    (`CREATE_NEW_PROCESS_GROUP`), and the harness asks it to stop with
    Ctrl-Break sent to that group (`GenerateConsoleCtrlEvent`), which
    reaches no other process. Ctrl-C is off in such a group, so a Ctrl-C
    pressed in the console reaches only the harness. Its console handler
    sends Ctrl-Break to each child in the slots, waits up to 60 s for them,
    and exits 130; a second event exits at once. Every child is also in a
    job object that kills its processes when it closes, which the system
    does when the harness ends, however it ends. That is why the handler
    waits where the Unix one does not. Meanwhile a thread that sees a child
    exit stops there (`signals::hold_if_stopping`), so the harness neither
    reports the stop as a failure nor returns and ends the job early. The
    `block` guard is a lock the handler takes before it reads the slots.
    filegen takes Ctrl-Break as "finish the step, save, exit" and exits 130,
    which is also its code when a second event ended it at once (a
    Ctrl-Break pressed in the console reaches it as well as the harness's
    own), so 130 counts as a clean stop. Ctrl-Break needs a console the
    harness and the child share; without one (a detached run), each child
    gets a console of its own and is killed instead. Why: Ctrl-Break to a
    group is the only polite stop one Windows console program can send
    another, and the job is the only way to be sure nothing outlives the
    harness. Cost if wrong: a child that needs more than 60 s to stop is
    killed by the job when the harness exits, its state unsaved.

## Known irsync bugs found by the harness

### NAME_MAX: long file names cannot be transferred

filegen's `long` name class draws file names of 200 to 255 bytes. irsync's
receiver stages each incoming file as `.irsync.<name>.part` in the same
directory, so a name longer than about 242 bytes makes the staging name
exceed NAME_MAX and fails with `File name too long (os error 36)`; the
client exits 23. The bug was found while checking the design by running the
loop by hand, and confirmed by the first real runs.

What the first real runs showed: in a default-size push run, iteration 1
passed and every iteration from 2 to 15 exited 23 with `check FAILED
(added=0 deleted=1..3 changed=0)`. The client log shows `File name too long
(os error 36)`; the check report lists the 200+ byte names as `DEL`. Once
such a file exists in the source it never transfers, so the failure compounds
across all later iterations rather than appearing sporadically.

Decision at the time: not fixed in this project; the harness reports it as a
failed iteration like any other, and a run that wants to get past it uses
`--filegen-set names.max_len=200`.

**Fixed 2026-10-21.** Every temporary name irsync makes (`.part` for staged
files, `.tmp` for symlinks, specials and hard links) now comes from one
function, `recv::temp_name`. When `.irsync.<name><suffix>` would exceed 255
bytes, the name is cut (on a character boundary when it is UTF-8) and `~`
plus 16 hex digits of the name's BLAKE3 hash are put before the suffix, so
the result fits and names that share a long prefix still get distinct
temporaries. The GC can no longer invert a part name into its destination,
so it maps every recorded and referenced destination forward instead and
compares. Tests: `tests/recv.rs` (`temp_names`), `tests/gc.rs`
(`gc_handles_shortened_part_names`), `tests/posix_extras.rs`
(`name_max_entries_transfer`, every entry kind with a 255-byte name, both
directions, synced twice). Verified with the harness: seed 11, 40 iterations,
default names, both directions, 40 passes each and a clean `--paranoid`
check.

### FIFO mtime: a FIFO's modification time never arrives

Found by the acceptance run, in all four runs and both directions. A FIFO
that filegen created (`mkfifo`) and then gave a drawn modification time
(`set_mtime`) arrives on the destination with the time of its creation
there. The check reports `CHG <path> mtime=<source>→<destination>` with only `mtime`
differing, and the line persists across every later sync until filegen
deletes or renames the FIFO, so later `set_mtime` operations on the source
evidently do not reach it (inferred from that persistence). The number of such FIFOs grows over a run
(push-maxlen200 ended with changed=9, pull-maxlen200 with changed=7).
Every failed iteration was attributed to one of the two bugs, so no other
drift was observed; it was not measured separately.

Evidence: push-maxlen200 iteration 8's check report has two `CHG ... mtime=`
lines, both paths created by `mkfifo` and then `set_mtime` in
`filegen/filegen-11.log`; pull-maxlen200 iteration 7 (`mkfifo` at step 99,
`set_mtime` at steps 664, 812 and 1763).

Hypothesis at the time, not verified: the receive path creates special files
without applying the sent mtime, and the planner treats a FIFO as unchanged
when only its mtime differs.

**Fixed 2026-10-21.** Only the second half of the hypothesis was true: the
regression test's first assertion (a FIFO created with a drawn mtime arrives
with it) passed on the unfixed code, and the second (the mtime changes on
the source, the next sync carries it) failed. The planner's branch for
FIFOs, devices and sockets compared only `rdev` and mode and returned `Skip`
otherwise. It now returns `Special` when `rdev` differs and otherwise the
same `skip_or_meta` decision as directories, so a differing mode, time or
owner is fixed in place with `MetaOnly`. Tests: `tests/plan.rs`
(`special_metadata_only_difference_is_meta_only`), `tests/posix_extras.rs`
(`fifo_mtime_is_applied_and_updated`). Verified with the same harness runs
as the NAME_MAX fix: 50 `mkfifo` steps per run, no `CHG` lines.

### Idle watchdog versus the daemon's hashing (R35, reproduced)

Found by the large-file matrix row of `book/src/contributing/bug-hunting.md` on
2026-10-21: six seeds, both directions, five iterations of ten steps, files
up to 8 GB under a 16 GB cap, filegen's size distribution tilted to large
files, client `--timeout 10 -c`, four runs at a time on one disk. Two of the
six push runs ended in harness exit 2 (client exit 1); all six pull runs and
the other four push runs passed with a clean `--paranoid` check.

What the logs show (seed 2, iteration 2; seed 4, iteration 4): the client
logs `session started`, then nothing from irsync for 47 and 59 seconds, then
`no activity; dropping the connection secs=10` and `session failed error=no
activity for 10 s: control stream: connection lost`. With the harness's
`--reconnect 0` that is client exit 1. The daemon's log has the matching
`session started` and then no irsync line at all until the harness stopped
it; its destination tree at that point was 7.7 GB in four files over 100 MB
(seed 2). The same seeds in the pull direction passed the same iteration in
52 s and 45 s.

Reading: with `-c` the receiver hashes every existing destination file
before it can answer the listing. On a push the receiver is the daemon, and
that hashing is invisible to the client's inactivity watchdog, which sees no
data and no control message. The client's own `-c` hashing of the source
tree keeps its watchdog alive for the first part of the silence (the drop
comes at 47 s, not 10 s), and once the client is done and waiting, ten
quiet seconds end the session. On a pull the hashing happens on the client,
whose watchdog counts local work, so the identical trees pass. This is open
point R35 in `IRSYNC_DECISIONS.md` ("one peer's long local work is invisible
to the other peer's idle watchdog"), now reproduced on demand; the planned
fix is a `Control.Heartbeat` frame.

**Fixed 2026-10-21**, the same day: each side now sends a `Heartbeat`
control frame every 500 ms in which its activity marker moved, and the
reader counts it as activity like any frame. Test: `tests/resume.rs`
(`peer_local_progress_resets_idle_watchdog`): a push whose daemon-side
finalize takes 3 s against a client `--timeout 1`; before the fix the client
reconnected twice, after it none. Verified by re-running this row with the
same six seeds against the fixed binaries: 12 of 12 runs passed with a clean
`--paranoid` check, the two previously failing push runs (seeds 2 and 4)
among them, with single syncs of up to 86 s under the 10 s client timeout.

Roots kept for inspection: `~/work/irsync-breadth-largefile/push-2` and
`push-4`, with `run.toml`, both logs and both manifests.

### Hard links: metadata applied through a link the source had broken

Found by the hard-link matrix row of `book/src/contributing/bug-hunting.md` on
2026-11-06 (`hardlink` 10, `rename` and `rename_over` 8 in every row; seeds
101 to 120, both directions, binaries of f9621a2). Seeds 109 and 112 failed
in both directions, from iterations 9 and 13 on; the check reported only
`CHG ... mtime=` lines, and once (seed 115, push) `mode=` as well.

What filegen did (seed 109): four names shared one empty file. At step 1589
it was rewritten to size 0; at step 1653 another empty file was truncated
(its mtime 15:57:12.409023507) and at step 1665 renamed over one of the four
names, `oma.bin`. On the source `oma.bin` now had its own inode; the other
names kept theirs. On the destination two of them,
`kwjt_7mhl.jpg` and `xpyky8qx`, came out with mtime 15:57:12.409023507, the
renamed file's time to the nanosecond, instead of their own.

Cause, confirmed by the regression tests: when a destination file's content
already matches, irsync changed its metadata on the existing inode, which
also changes every other name that inode has. Two places did it: the
planner's `MetaOnly` (same size and mtime, other attributes differ) and the
receiver's `Identical` shortcut (a `DELTA` whose old file already hashes to
the new content). The same reaches a link outside the tree, such as a
snapshot made with `cp -al`, without `-H`.

**Fixed 2026-11-06.** A destination regular file with more than one link is
never settled in place: the planner turns `MetaOnly` into `DELTA`, and the
receiver skips the `Identical` shortcut for it, so the file is rebuilt in a
`.part` from its own chunks (nothing crosses the wire) and renamed into
place on a new inode. With `-H`, a link group whose shared file needs new
metadata is therefore re-placed and its other members re-linked to it, which
costs one local copy of the file. `--inplace` still writes through the
inode, as rsync's does. Tests: `tests/posix_extras.rs`
(`link_broken_at_source_with_equal_content_is_broken_at_destination`, the
`Identical` path; `mode_change_does_not_reach_a_destination_link_outside_the_tree`,
the `MetaOnly` path; both fail on the unfixed code, and each fails with its
half of the fix removed; `mode_change_on_a_link_group_keeps_it_linked`, the
re-linking). Verified by re-running the row with the same seeds against a
release build of the fix: 40 of 40 runs passed, seeds 109, 112 and 115 in
both directions among them, each with a clean `--paranoid` check and no
`.irsync.*.part` left in either tree.

The other fourteen rows of that day's matrix (504 runs, binaries of
f9621a2) passed: rename detection on and off, sparse with `-S`, modes,
timestamps, symlinks, `--delete-before`, 5000-step listings, long names,
`--parallel 1` and `512`, `-c`, single-step iterations and 8 GB files with
`-c --timeout 10`. Not run: `--max-delete` (exit 25 is still a harness
error), xattrs (no `-X`), paths beyond macOS's 1024-byte `PATH_MAX`, and
the `du` comparison for sparse files, meaningless on the FileVault volume.

### Writing during the sync: mode and hard links

Found by the concurrent stress mode on 2026-11-12. That mode (`--concurrent`
on `irsync-stress` and `irsync-netstress`) runs filegen against the source
while irsync syncs it, accepts exit 23 and 24, and checks that every
destination file is a state the source held at some point; a self-test
proves the checker catches torn files. Four `matrix.sh` rows run it
(`concurrent`, `concurrent-paranoid`, `net-concurrent`,
`net-concurrent-paranoid`). Design:
`docs/superpowers/specs/2026-11-12-concurrent-write-stress-design.md`; how
to run it: "Writing during the sync" in `book/src/contributing/bug-hunting.md`.
The first full-pace runs found two irsync bugs:

- A file whose mode, owner or group changed, or that was renamed over,
  between the walk and the hash landed with the new content and the old
  mode. **Fixed 2026-11-12**, `IRSYNC_DECISIONS.md` R46.
- With `-H`, a name renamed away or replaced after the walk was still
  linked to its group's content. **Fixed 2026-11-12**, `IRSYNC_DECISIONS.md`
  R47. Verified with eight runs of the `hardlink` row's weights at
  `--pace fast` (push and pull, seeds 1 to 4, 5 iterations each): all
  passed, with several hundred link checks.

## Acceptance run

Binaries: a release build of the tree at commit 8cb3102 for all four tools.
The harness code changed afterwards only in signal handling, tool lookup
order, absolute tool paths, filegen stderr capture and error wording
(703c180); the loop itself is unchanged. Runs were started from
`target/release` with `--iterations 300 --keep-going`, default size (25G
cap, 100 steps), concurrently on one 32-core Linux box, roots on a
disk-backed filesystem. The two `names.max_len=200` runs were added by the
controller (the spec has none) because the NAME_MAX bug compounds from its
first occurrence and would otherwise hide everything else.

| run | extra arguments | footer | elapsed | final SRC tree |
| --- | --- | --- | --- | --- |
| push | `--direction push --seed 1` | passed=9 failed=291 | 1772.8 s | 14 GB, 2106 files, 48 FIFOs |
| pull | `--direction pull --seed 2` | passed=29 failed=271 | 1575.5 s | 9.5 GB, 1546 files, 25 FIFOs |
| push-maxlen200 | `--direction push --seed 11 --filegen-set names.max_len=200` | passed=66 failed=234 | 1719.7 s | 13 GB, 2060 files, 60 FIFOs |
| pull-maxlen200 | `--direction pull --seed 12 --filegen-set names.max_len=200` | passed=13 failed=287 | 1766.4 s | 19 GB, 2887 files, 69 FIFOs |

All four harness exits were 1 (failed iterations). There was no harness
error (no exit 2), no client exit other than 0 or 23, and no manifest hash
mismatch in any iteration of any run. Sync wall time averaged 3.2 to 3.6 s,
maximum 13.1 s. An unattended default-size 300-iteration run takes about 30
minutes. The measured trees were 9.5-19 GB per side after 300 iterations;
the 25G cap bounds each side, so a run needs up to 2 x 25 GB = 50 GB on disk
(cap arithmetic, not measured).

Every one of the 1083 failed iterations is explained by exactly two irsync
bugs, classified by a script over the check reports, client logs and filegen
logs:

1. **NAME_MAX** (default-size runs only). Client exit 23 with `File name too
   long (os error 36)` in the client log; the check reports `DEL` for every
   file whose name exceeds about 242 bytes (2435 such DEL lines over the push
   run, 1735 over the pull run). Once such a file exists it never transfers,
   so from the first occurrence nearly every later iteration fails: 32
   push and 34 pull iterations failed with only this bug. On a pull,
   iterations can go clean again when filegen removes the long-named files
   (the pull run has 29 passes scattered through it).

   Second-order effect, seen twice (push iteration 264, pull iteration 94):
   a regular file that filegen had just hard-linked to a name over 242 bytes
   was skipped with `hard link: hard link target failed`. The likely
   explanation (not observed directly) is that irsync sent the long name as
   the link group's first name and creating it failed. The short name kept its previous content for one iteration (`CHG` with blake3,
   size and mtime differing) and was repaired by the next sync.

2. **FIFO mtime** (all four runs). This caused all 234 failures of
   push-maxlen200 and all 287 of pull-maxlen200, and co-occurred with
   NAME_MAX in 258 push and 236 pull iterations of the default-size runs
   (seeds 1 and 2). See the entry above.

Definition of done, from the spec: the harness runs to the end with
`--keep-going`, every failure it reports is explained, and the artefacts it
leaves behind are the ones the design promises. All three held. The
artefacts checked in the run directories: `run.toml` with its `[daemon]`
section, both manifests, `logs/iter-NNNN.check.txt`,
`logs/iter-NNNN.client.log`, and `logs/daemon.log` with the iteration
markers.

## Breadth sweeps

The campaign of `book/src/contributing/bug-hunting.md` "Breadth before
depth", run with `crates/irsync-stress/tools/breadth.sh`: 20 iterations of 200
steps per run under a 4G cap (256M per file), client `--timeout 300`, both
directions for every seed, eight runs at a time, the root of every passing
run deleted.

### 2026-10-22: default and paranoid tiers, 100 runs, all clean

Binaries: a release build of d6092e9, which includes everything since the
acceptance run: the overlapped delta receive, sub-chunk deltas, cloning the
old file into the `.part`, index warm-up, `-c` re-reading every file, and
the heartbeat fix for R35. Two sweeps ran concurrently on the 32-core box
with roots on the disk-backed home filesystem, 16 runs live at once.

| sweep | seeds | runs | iterations | failed | harness errors | post-check |
| --- | --- | --- | --- | --- | --- | --- |
| normal | 1 to 25 | 50 | 1000 | 0 | 0 | none |
| paranoid | 26 to 50 | 50 | 1000 | 0 | 0 | `tools/paranoid-check.sh`, 50 of 50 clean |

Every iteration of both sweeps logged client exit 0, equal manifest hashes
and a clean default-tier check. In the paranoid sweep the final destination
of every run was compared with the source manifest on every field fileset
records (`--paranoid`: uid, gid, nlink and xattr on top of the default
tier) and reported no added, deleted or changed entry and no warning; push
and pull of the same seed ended with identical trees of 121 to 510
entries. Run wall time was 112 to 402 s (median about 300 s), the longest
single sync 45 s, both under the load of 16 concurrent runs.

Disjoint seeds were chosen on purpose: the same seed yields the same tree
in both tiers, so re-running seeds 1 to 25 under `--paranoid` would only
have added the four extra fields over trees already covered, while seeds
26 to 50 double the trees seen. A seed that fails in one tier can still be
re-run in the other, since runs are deterministic.

What the sweep did not exercise, and so says nothing about: non-default
filegen weights (hard links stay at about 1 percent, `set_xattr`, `chown`
and `mknod` off), interrupted syncs, destination drift, and the `-c` flag,
which the newest commit changed. These are the matrix rows and harness
extensions of `book/src/contributing/bug-hunting.md` "The campaign matrix"
and "Harness extensions". The only artefacts kept are the two `summary.txt`
files under `~/work/irsync-breadth-normal` and
`~/work/irsync-breadth-paranoid`.
