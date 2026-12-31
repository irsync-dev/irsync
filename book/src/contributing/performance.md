# Performance

How to find out where irsync spends its time, and how to tell whether a
change made it faster. [Watch a transfer with telemetry](../how-to/telemetry.md)
covers irsync's own timings; this page adds the method and the system tools.

## Method

1. **Measure before changing anything.** Pick one workload that shows the
   problem and write down its numbers on the current commit. A guess about
   where the time goes is a hypothesis, not a finding: the cost is often
   somewhere no one expects (SQLite re-preparing a statement on every call,
   for example; see [Known costs](#known-costs)).
2. **Keep the workload fixed and reproducible.** Generate the tree with
   [filegen](filegen.md) from a fixed seed, run the daemon and the client on
   the same machine with release builds, and reset the state the run depends
   on (the destination tree, and the index and resume state described in
   [Files and state](../reference/files-and-state.md#state-directory)) the
   same way every time. Use an
   idle machine: on a busy one, single runs of the same binary vary by up to
   2x.
3. **Compare binaries, not commits in your head.** Build each version you
   compare into its own file (`cp target/release/irsync /some/dir/irsync-old`)
   and interleave their runs: old, new, old, new. Check that each run did the
   same work (`-v` shows files and bytes transferred) and that the trees match
   afterwards (`diff -r`), or the faster run may simply have done less. The
   [Overhead](../reference/metrics.md#overhead) benchmark of the telemetry is
   a worked example: interleaved runs, pooled medians, and CPU time
   reported beside wall time.
4. **Prefer counts to times.** CPU time, context switches and syscall counts
   vary far less between runs than wall time, and they say what changed.
   Report wall time too, but over several runs.
5. **Find the cause before fixing it.** Go from the coarse to the fine: the
   `-vv` summary for the phase, `perf stat` for CPU against waiting,
   `perf record` for the hot code, `strace -c` for the syscalls. When a
   profile shows a cost but not its caller, count the calls per call site
   with temporary code (a counter keyed by `#[track_caller]`'s location
   works well), then remove it.
6. **Change one thing, then measure again** with the same workload and the
   same commands. Bisect when a regression's cause is unclear: build the
   commits in between with `git worktree` and run each.
7. **Record the result** in the commit message: the workload, the numbers
   before and after, and what did not change.

## Host setup for perf

Linux restricts what an unprivileged `perf` may see. Two sysctls matter:

| Setting | Value needed | Why |
| --- | --- | --- |
| `kernel.perf_event_paranoid` | `1` or lower | Lets your user record kernel samples of its own processes. At `2` perf sees user space only; some distributions default higher still, which blocks unprivileged `perf` altogether. |
| `kernel.kptr_restrict` | `0` | Shows kernel symbol addresses in `/proc/kallsyms`. At `1`, your user sees all-zero addresses, so perf records kernel samples but cannot name them. |

Check the current values first, so you can restore them:

```sh
sysctl kernel.perf_event_paranoid kernel.kptr_restrict
```

**One-off**, until the next reboot:

```sh
sudo sysctl kernel.perf_event_paranoid=1
sudo sysctl kernel.kptr_restrict=0
```

**Persistent**, applied at every boot:

```sh
sudo tee /etc/sysctl.d/99-perf.conf <<'EOF'
kernel.perf_event_paranoid = 1
kernel.kptr_restrict = 0
EOF
sudo sysctl --system    # applies it now as well
```

To undo it, delete `/etc/sysctl.d/99-perf.conf` and reboot, or set the values
you noted back with `sysctl`.

`head -2 /proc/kallsyms` shows non-zero addresses once `kptr_restrict` is in
effect.

These settings weaken the kernel's defences slightly. Every local user can
then profile its own processes in kernel mode and read kernel addresses,
which makes kernel exploits easier. That is fine on a single-user
development machine. Do not leave them set on a shared or production host.

## Tools

**`-vv` summary.** Add `-vv` to the client. The block at the end of each
session shows wall time, busy time per activity (walk, plan, hash, write,
waiting on the peer, …), CPU and wire bytes, for the client and the daemon.
Start here to see which phase and which side to look at.

**Telemetry.** `--debug-addr` serves span timings and flamegraph input over
HTTP. These are irsync's own spans, so they show time per phase rather than
per function. See [Watch a transfer with telemetry](../how-to/telemetry.md).

**`perf stat`.** CPU time and context switches for a whole process:

```sh
perf stat -e task-clock,context-switches irsync daemon --config irsync.toml
```

High CPU points at computation. Many context switches point at threads
handing work to each other (with tokio, every `spawn_blocking` round trip
costs futex wake-ups). Wall time much longer than CPU time means the process
is waiting: on disk, on the network, or on a lock.

**`perf record`.** Where the CPU time goes, with call stacks. Build with frame
pointers into a separate target directory, so the normal build stays cached:

```sh
RUSTFLAGS="-C force-frame-pointers=yes" CARGO_TARGET_DIR=target/fp \
  cargo build --release -p irsync
perf record -F 999 -g -o perf.data target/fp/release/irsync daemon --config irsync.toml
perf report -i perf.data --no-children
```

The prebuilt standard library has no frame pointers, so stacks that pass
through it can be cut short. `perf record --call-graph dwarf` avoids that,
at the cost of much larger data files. Kernel frames need the host setup
above.

**`strace -c`.** Syscall counts and errors per syscall:

```sh
strace -f -c -o strace.txt irsync daemon --config irsync.toml
```

The `errors` column is often the useful part: tens of thousands of failing
calls (a `mkdir` getting `EEXIST`, a `statx` getting `ENOENT`) are work that
can usually be skipped. strace slows the traced process by an order of
magnitude, so use its counts, not its times.

**Syscalls per call site.** When `strace -c` shows a count worth cutting,
find which code makes the calls. `strace -k` prints a stack for every
syscall, and [`syscall-sites.py`](../../../tools/syscall-sites.py) groups the calls by syscall, result
and the innermost irsync frames. Use a small workload (a few hundred
files), since every call writes a full stack:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_STRIP=none \
  CARGO_TARGET_DIR=target/dbg cargo build --release -p irsync
strace -f -k -e trace=statx,fstat,newfstatat -o trace.txt \
  target/dbg/release/irsync daemon --config irsync.toml
# ... run the client against it, then stop the daemon ...
tools/syscall-sites.py trace.txt target/dbg/release/irsync
```

Each output line is a count, the syscall and where it was called from,
innermost frame first (the line numbers depend on the build):

```text
     142  statx ENOENT             part_exists (part_file.rs:353) < open_from (part_file.rs:560) < poll (session/receiver/file_io.rs:461)
     142  statx (fd)               open_locked_part (part_file.rs:435) < open_part_in_dir (part_file.rs:464) < open_sized_part (part_file.rs:1220)
```

Divide by the number of files to get calls per file, then look for one
file paying for the same answer twice: two fstats of the same descriptor,
an lstat whose result the next call would report anyway, a call whose
outcome is already known. Count again after a change; the same command
shows whether each site went away.

Two details the script handles:

- strace prints a frame's offset in the file, while `addr2line` wants a
  virtual address. The script adds the executable segment's address minus
  its offset (`readelf -lW`), and steps each return address back by one
  so it lands in the call.
- With `-f`, a call interrupted by another thread is printed as
  `<unfinished ...>` and later `<... resumed>`, with its stack after the
  resumed line. The script attaches it to the right call.

The line tables do not change the code, so counts from this build match
the normal release build. `-k` needs an strace built with stack-trace
support (`strace -k -e trace=openat true` prints stacks if it has it).

## Compare with rsync and tar|nc over a real link

[`bench-link.sh`](../../../tools/bench-link.sh) times a push between two
machines: irsync against rsync over ssh and `tar | nc`, on the same tree to
the same place. It keeps the runs of a session together, so numbers taken
days apart can still be compared. Run it on the client. The server must
already be paired (`irsync pair myserver`), and ssh must reach it.

A session belongs to one environment. Settle the kernel settings and other
system settings first, then start a session:

```sh
tools/bench-link.sh init ~/bench/usr myserver bench-dest
```

The destination is on the server; a relative path like `bench-dest` is
under your home directory there. `init` saves the source, the server and
the destination, and takes a
snapshot of both machines: the kernel, the network buffer limits
(`net.core.rmem_max` and the like, or `kern.ipc.maxsockbuf` on macOS),
the network card with its MTU, and the group the server's CPU time is read
from.
Then record the baselines you want, as many runs of each as you like:

```sh
tools/bench-link.sh rsync -n 3
tools/bench-link.sh tar_nc -n 3
```

Now change irsync, its flags or the server's config, and run it again as
often as you need. Give each try a label:

```sh
cargo build --release -p irsync
tools/bench-link.sh irsync -n 3 --pair --label "bigger send window"
tools/bench-link.sh irsync -n 3 --label "with --fsync" -- --fsync
```

`--pair` installs the new build on the server and restarts its daemon.
Without it, `irsync` stops when the server runs another build. Flags after
`--` go to irsync. The default label is the commit and the flags.

Every command takes the snapshot again first. When anything in it changed,
for example a sysctl on either machine, the command stops and names the
change. The baselines no longer fit then, so start a new session with
`init`. The command also stops when the source tree changed.

Each run empties the destination first. It keeps the directory itself,
because older daemons refuse a push into an automatic export whose
directory was deleted
([#374](https://github.com/irsync-dev/irsync/issues/374)). After the run, the
script checks that the destination has as many entries and bytes as the
source. A run that did not copy everything is kept in the results, but
left out of the medians. So is a run that takes longer than an hour, which
the script stops and records as timed out; `--timeout SECONDS` on
`rsync`, `tar_nc` and `irsync` gives a big tree on a slow link more
time. For each run it records:

- the wall time;
- the client's CPU time: that of the programs the script starts for the
  push (rsync and its ssh, `tar` and `nc`, or irsync), on any system;
- the server's CPU time: that of all your processes there, from the group
  systemd keeps for each user (`user-UID.slice`). The ssh session, rsync,
  `tar`, `nc` and the irsync daemon, which runs as a systemd user
  service, all count, and so do processes that ended during the run. Other
  users' work does not, so a shared server is fine, but run nothing else
  as that user while it runs. Kernel work that runs outside these
  processes, such as taking in packets from the network card, mostly does
  not count. A server without that group shows `-`, and the snapshot
  says `server cpu none`;
- the bytes the client's network card sent and received;
- the UDP packets each machine dropped for lack of buffer space: on Linux,
  `RcvbufErrors` and `SndbufErrors` in `/proc/net/snmp` and
  `/proc/net/snmp6`; on macOS, the "dropped due to full socket buffers"
  of `netstat -s -p udp`. These count the whole machine.

Bytes and drops need Linux or macOS. On other systems those columns show
`-`. Sessions started before the server CPU was counted this way stop
with a changed snapshot; start a new one.

`tools/bench-link.sh show` prints the session as Markdown, ready to paste
into an issue: the snapshot, then the median of each method and label, and
its time divided by the medians of rsync and `tar | nc`. `sessions` lists
the sessions, and `show SESSION` prints an older one. Sessions are kept in
`~/.local/state/irsync-bench-link` (`IRSYNC_BENCH_DIR` names another
place), with each run's output in the session's `logs` directory.

`tar_nc` listens with `nc` on port 5201 on the server; `init --port N`
picks another. The port must be open between the two machines. However a
run ends, failed, timed out or stopped with Ctrl-C, the script stops the
listener on the server, so the next run finds the port free.

### Measured so far

**2026-12-21, a Mac to Linux over a 1 Gbit/s LAN**
([#391](https://github.com/irsync-dev/irsync/issues/391)). The client is a
Mac (M4 Max, macOS 26), the server a Linux machine with 32 CPUs and ZFS
(`net.core.rmem_max` 4 MiB), both on `main` at b686d040. Medians of 3 runs,
in seconds:

| Tree | rsync over ssh | `tar \| nc` | irsync, address given | irsync, found by discovery |
| --- | --- | --- | --- | --- |
| `/usr`, Debian's files only (113,299 entries, 2.5 GB) | 24.9 | 24.7 | 27.2 | 56.9 |
| A slice of a Debian `pool/` (about 10,000 packages, 3.1 GB) | 29.1 | 29.3 | 30.9 | 64.7 |
| Three Debian netinst ISOs (2.2 GB) | 20.4 | 20.5 | 20.9 | 46.6 |
| A `filegen` tree (seed 391, 3,023 entries, 1.5 GB) | 14.8 | 14.3 | 15.2 | 33.2 |

With the server's `address` in the client's config, irsync is within 10% of
rsync, and on large files as fast. When the client finds the server by
itself, the same push takes more than twice as long and four to eight times
the client's CPU, although it, too, runs over the direct LAN path. On
`/usr` irsync still takes 55 s of the client's CPU where rsync takes 6 s.

Two causes account for the gap when the client finds the server itself.
noq applied `ack_every` only to the paths that existed when the request
arrived, so the direct path, which opens after the relay one, was
acknowledged about five times as often
([#1093](https://github.com/irsync-dev/irsync/issues/1093); with the fix the
ISOs take 36.3 s instead of 46.5 s). The rest is macOS: a send from a
socket bound to all addresses costs about 4.5 times the kernel time of one
from a socket bound to one address
([#1106](https://github.com/irsync-dev/irsync/issues/1106)). A socket for
each of the Mac's addresses in a local network avoids that. On 2026-12-28,
three ISOs (2.3 GB) from the same Mac to a Linux machine on the LAN took
22.2 s with them when found by discovery (median of 3), and 33.3 s without
(2 runs). They are off at present, because reconnecting to a server outside
the Mac's own network could hang with them
([#1303](https://github.com/irsync-dev/irsync/issues/1303)). So expect the
slower time on a Mac, unless the server's `address` is given.

Two things to know when you measure on a Mac:

- macOS keeps a program off the local network when the process
  responsible for it, such as a tmux server started long ago, was refused
  that access. irsync then reaches the server only through the relay, or
  not at all. Apple's own `ssh`, `nc` and `tar` are exempt, so the
  baselines are not affected. Run the benchmark from a fresh ssh session,
  for example through `ssh localhost`.
- `--pair` can only install a build on a server of the same system and
  CPU, or a published release. For a development build on another system,
  build the same commit there, with its git history so the version matches,
  and copy it to `~/.local/bin/irsync` before you pair.

**2026-12-22, a Mac to a small Linux server across the Atlantic**
([#391](https://github.com/irsync-dev/irsync/issues/391)). The same Mac and
trees, pushing to a virtual machine with one CPU, 1 GB of memory and
`net.core.rmem_max` 16 MiB, 170 ms away. irsync found the server by
discovery. Medians of 3 runs, in seconds:

| Tree | rsync over ssh | `tar \| nc` | irsync |
| --- | --- | --- | --- |
| `/usr`, Debian's files only | 217.2 | 154.7 | 146.0 |
| A slice of a Debian `pool/` | 286.1 | 176.0 | 59.7 |
| Three Debian netinst ISOs | 200.4 | 131.1 | 40.6 |
| A `filegen` tree | 141.5 | 92.0 | 26.8 |

On a long round trip, TCP's window holds rsync and `tar | nc` to 12 to
18 MB/s, while irsync moves 55 to 65 MB/s, five times rsync's speed. On
`/usr` it is only 1.5 times as fast: 113,299 entries on one CPU at the
other end, which dropped about 7,000 packets per run.

**2026-12-22, a Linux server to the same small server.** A Linux machine
with 32 CPUs on the same network as the Mac pushed the same trees to the
same server, so the sender's system is the only change. Medians of 3 runs,
in seconds:

| Tree | rsync over ssh | `tar \| nc` | irsync |
| --- | --- | --- | --- |
| `/usr`, Debian's files only | 216.3 | 223.1 | 144.0 |
| A slice of a Debian `pool/` | 283.2 | 213.1 | 65.9 |
| Three Debian netinst ISOs | 199.8 | 150.1 | 49.9 |
| A `filegen` tree | 144.2 | 107.7 | 35.7 |

rsync takes the same time as from the Mac. irsync is up to a third slower on the smaller trees, and `/usr` is again only
1.5 times as fast as rsync. So the small server, not the sender, sets the
pace there. It dropped 6,000 to 29,000 packets per run.

**2026-11-28, San Jose to Europe** (143 ms round trip; a copy of `/usr`,
77k entries, 2.5 GB). Measured by hand before the script existed, in
[#375](https://github.com/irsync-dev/irsync/issues/375):

| `rmem_max` / `wmem_max` | rsync over ssh | `tar \| nc` | irsync | UDP drops on the server |
| --- | --- | --- | --- | --- |
| 208 KB (the default) | 3m03s | 1m19s | 8m54s | about 22,600 |
| 208 KB, again | | | 9m47s | about 22,400 |
| 16 MB | | | 3m12s | about 11,400 |

The last two rows differ only in the limit, each with a freshly started
daemon. With the default limit the kernel gave irsync's sockets 208 KB
instead of the 7 MiB they ask for, which made irsync about three times
slower than rsync. irsync now warns when a capped machine drops packets; see
[Tune the kernel for long-distance links](../how-to/troubleshooting.md#tune-the-kernel-for-long-distance-links).
The drops that remain at 16 MB are
[#381](https://github.com/irsync-dev/irsync/issues/381).


## Compare over a simulated link

[`bench-sim.sh`](../../../tools/bench-sim.sh) times a push on one Linux
machine, between a daemon and a client of this checkout, through irsync's
network simulator. The link is the same on every run, so a change can be
measured against the one before it without a second machine. Build irsync
with the simulator first:

```sh
cargo build --release -p irsync --features netsim
```

Three profiles are made for it: `test-far`, a clean 1 Gbit/s link with a
170 ms round trip; `test-far-loss-even`, the same link losing 1% of the
packets one at a time; and `test-far-loss`, losing about 1% in bursts of
about 50. `run` uses the first two unless `--profile` names others. Compare
changes on those: the bursts can leave congestion control with a small
window for minutes, so the same push over `test-far-loss` takes one minute
or fifteen ([#1167](https://github.com/irsync-dev/irsync/issues/1167)). Use
it as a stress test.

Make the trees to push, besides one of your own such as a copy of `/usr`:

```sh
tools/bench-sim.sh tree big /dev/shm/big --like ~/bench/usr
tools/bench-sim.sh tree photos /dev/shm/photos
```

`big` is one file of random bytes, as large as the tree it is `--like`
(or `--size` bytes). It has almost no cost per file, so its time is what the
link, congestion control and the receiver's CPU allow: a tree's time divided
by it shows what the files themselves cost. `photos` is a made-up photo
library, the same on every machine: 60 random 6 MiB photos, 30 of them stored
twice, and 330 thumbnails. It shows whether duplicates are reused.

Then run them, three times each by default:

```sh
tools/bench-sim.sh run ~/bench/usr /dev/shm/big /dev/shm/photos
tools/bench-sim.sh show --ref big ~/.local/state/irsync-bench-sim/results.tsv
```

The runs go in rounds, every tree over every profile and then again, so a
slow spell of the machine spreads over all of them. Runs with loss vary a
lot; give them more with `-n 5`. Each run:

- starts a daemon pinned to one CPU (`--receiver-cpus` picks others), like
  a small server, and pins the client to the other CPUs;
- keeps the daemon's state and the destination in `/dev/shm`, so the disk
  adds no noise, and starts both sides cold: no index, no session to resume;
- waits until the machine is quiet, its load below a quarter of its CPUs
  (`--quiet LOAD`), for at most half an hour, and records the load and the
  disk pressure it started with;
- checks that the destination has as many entries and bytes as the source,
  and stops with a clear message when the build does not simulate the link.

`show` prints the median and range of each tree and profile as Markdown,
with `--ref` each median as a multiple of that tree's on the same profile.
Flags after `--` go to irsync, and `--label` names a try. Each run's logs
are kept next to the results, in `results-logs/` for `results.tsv`. The netsim seed is the run's number, so runs
with loss lose different packets; `--seed N` gives every run the same one, to
repeat a run that was slow. The results count the packets dropped for loss on
both sides.

## Known costs

- **SQLite re-preparing a statement.** A statement whose plan depends on a
  bound value (`?2 IS NULL OR path > ?2`, `LIMIT ?3`) can be re-prepared on
  every execution. In `perf report` this shows up as `sqlite3Reprepare`.
  Spell such variants into the SQL text, so each one is prepared and cached
  once.
- **WAL commits empty other connections' page caches.** Each commit makes
  every other connection reread the pages it touched. Fewer, larger commits
  (the index writer batches what arrives within 10 ms, `LINGER` in
  [`index.rs`](../../../crates/irsync-engine/src/index.rs)) and
  memory-mapped reads (`PRAGMA mmap_size`) keep that cheap. A larger
  `cache_size` does not help, because the misses are invalidations, not
  capacity.
- **Blocking-pool round trips per file.** With tens of thousands of small
  files, the number of `spawn_blocking` calls per file matters more than
  what each one does. Doing a file's related blocking steps in one call
  saves a thread hand-off, with its futex wake-ups, per step.
- **Syscalls that are expected to fail.** Creating a directory that already
  exists, or checking a path that is not there, costs a syscall per file.
  Trying the operation that usually succeeds, and recovering only when it
  fails, removes them.
