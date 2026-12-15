# ADR-0016: Record a tree in a manifest with init, update, check and list

- **Status:** Accepted
- **Date:** 2026-10-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `fileset`, `area:fileset`
- **Issues:** [#29](https://github.com/irsync-dev/irsync/issues/29), [#30](https://github.com/irsync-dev/irsync/issues/30), [#126](https://github.com/irsync-dev/irsync/issues/126), [#189](https://github.com/irsync-dev/irsync/issues/189), [#192](https://github.com/irsync-dev/irsync/issues/192), [#311](https://github.com/irsync-dev/irsync/issues/311), [#408](https://github.com/irsync-dev/irsync/issues/408), [#546](https://github.com/irsync-dev/irsync/issues/546)
- **Pull requests:** none for the first version and the rulings up to 2026-10-29, which predate the project's pull requests. Later: [#40](https://github.com/irsync-dev/irsync/pull/40), [#44](https://github.com/irsync-dev/irsync/pull/44), [#46](https://github.com/irsync-dev/irsync/pull/46), [#54](https://github.com/irsync-dev/irsync/pull/54), [#171](https://github.com/irsync-dev/irsync/pull/171), [#198](https://github.com/irsync-dev/irsync/pull/198), [#200](https://github.com/irsync-dev/irsync/pull/200), [#262](https://github.com/irsync-dev/irsync/pull/262), [#267](https://github.com/irsync-dev/irsync/pull/267), [#488](https://github.com/irsync-dev/irsync/pull/488), [#555](https://github.com/irsync-dev/irsync/pull/555)
- **Supersedes:** none

This ADR is written after the fact. Its sources are three design
specifications (`docs/superpowers/specs/2026-10-19-fileset-design.md`,
`docs/superpowers/specs/2026-11-16-fileset-list-design.md` and
`docs/superpowers/specs/2026-11-16-fileset-verbose-entries-design.md`)
and the numbered rulings taken while fileset was built, kept in
`docs/FILESET_DECISIONS.md`. None of these files exists any more. The ADR
covers what fileset is for and what its commands do: the manifest and its
data model, the verbs `init`, `update`, `check` and `list`, the rules
about nested manifests, what `check` reports, the built-in excludes, and
the one line per entry that `-v` prints. Rulings keep their old numbers,
written as "R4" for ruling 4 of the old rulings file, so that old
citations can be traced. Where later work changed a detail, the text says
so, and says what the code does today.

## Summary

`fileset` is a command-line tool of its own. It records the state of a
directory tree in a manifest that lives at the root of that tree, and
later checks the tree against it. `init` creates the manifest, `update`
brings it up to date, `check` reports every difference, and `list` prints
what the manifest holds. The manifest travels with the tree, so a copy
made by irsync can be checked on the far side by code that was written
apart from irsync. (Today two small workspace crates are shared, for the
pattern of `list` and for the man page; neither records or checks
anything. See "What is true today".) For that to mean something, `check` is strict: content
it cannot see counts as a difference, not as a warning.

## Context

The design of 2026-10-19 gave fileset two jobs.

1. **Archival integrity.** Record a tree once, check it months or years
   later, and learn whether a file was lost, a byte flipped, or metadata
   drifted. Bit rot, file system corruption and accidental edits all show
   up as differences.
2. **Independent validation of irsync.** Record the source tree, let
   irsync carry the tree and its manifest to the destination, and run
   `check` there. A clean check is evidence, produced by code that shares
   nothing with irsync (as designed; see "Shared code" under "What is true
   today"), that the sync delivered what it promised.

The second job is why the manifest lives inside the tree and travels with
it, and why `check` has to be strict enough that passing means something.
The stress harness ([ADR-0020](ADR-0020-stress-harness.md)) is built on this second job.

The first version was designed and built on 2026-10-19 with two verbs,
`update` and `check`; `init` was split off on 2026-10-20. Rulings taken
during the build amended the design the same day and the next. On
2026-10-29 the built-in excludes followed, for the names macOS keeps at
the top of a volume and refuses to stat on some volumes. On 2026-11-16 two requests from a study user led to
`list` ([#29](https://github.com/irsync-dev/irsync/issues/29)) and to one line per entry with `-v` ([#30](https://github.com/irsync-dev/irsync/issues/30)). On
2026-11-23 the Windows port ([ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md)) touched two points of this area.

### Requirements

The goals of the first design:

- Must: record every POSIX file system object under the root: directories,
  regular files, symlinks, FIFOs, sockets, character and block devices.
- Must: record enough metadata that a later check finds changes of content
  (BLAKE3), permissions, timestamps, ownership, extended attributes and
  type.
- Must: scale to millions of entries and terabytes of content. Memory use
  must not grow with the size of the tree, and a routine `update` must not
  read every byte again.
- Must: give the same output on every run, whatever order the file system
  returns directory entries in.
- Must: work on Linux (ext4, btrfs, ZFS) and macOS (APFS, ZFS).
- Must: share no code with irsync.

The design also named anti-goals: things that would make fileset a failure
even if it technically worked.

- A `check` that passes while content differs.
- Silently weakening the manifest: a file that cannot be read must produce
  a warning at `update` time, not a quiet entry without a checksum.
- Memory in proportion to the number of entries.
- Output that differs between two runs on an unchanged tree.
- Depending on irsync crates, or on irsync being installed.

The two later designs added their own.

- `list` (2026-11-16): it must never write to the manifest or to the
  tree, and its line must not drift from the one `check -v` prints. A
  script that reads one should read the other.
- `-v` (2026-11-16): without `-v`, stdout stays byte for byte what it
  was. The `ADD`, `CHG` and `DEL` lines of `check` must not change,
  because scripts and five pages of the book rely on them. Per-entry lines
  must not share the terminal with the spinner.

### Out of scope

Non-goals of the first design:

- Nested filesets. There is exactly one manifest, at the root.
- Following symlinks. A symlink is recorded as a symlink and never
  walked through.
- Repairing anything. `check` reports; it never writes to the tree.
- macOS ACLs. They need a separate API. Linux POSIX ACLs are covered,
  because the kernel exposes them as extended attributes.
- Windows. This changed on 2026-11-23; see [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
- A human-readable or text export of the manifest. The design said it
  "could come later as a separate verb". `list` is that verb since
  2026-11-16.
- Comparing two manifests with each other, or two trees with each other.

Non-goals of `list`: reading the tree; sorting, columns, totals or other
output formats; showing the manifest's own details (created, updated, tool
version); using the pattern to read less of the manifest (every entry is
read and tested); patterns on `check`, `init` or `update`.

Non-goals of `-v`: no `-vv` or other levels, `-v` stays a plain switch;
no new `-P` flag, the spinner stays automatic when `-v` is not given; no
change to `WARN` lines or the final summary, which stay on stderr; no
"hashed or reused" marker on `update` lines.

Left to other ADRs:

- [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md) holds how the walk and the hashing pipeline work today, how
  `update` writes only what changed, the manifest lookups inside the walk,
  the tuning of fjall, and the redb store. This ADR keeps the first design
  of the engine and the stores as history, and points there for what
  replaced it.
- [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md) holds fileset on Windows and checks across Unix and Windows.
- [ADR-0032](ADR-0032-man-pages.md) holds the man pages and the `fileset man` command.
- [ADR-0020](ADR-0020-stress-harness.md) holds how the stress harness uses fileset to judge a sync.

## Options considered

Options were recorded for five decisions. For the others: not recorded at
the time.

### The form of the manifest

- **A YAML file, or another manifest held in memory.** Dropped before the
  design was written: it cannot be updated in place and does not fit in
  memory at the target scale.
- **A database behind a storage abstraction.** Chosen, with two
  implementations to compare, SQLite and fjall.

### How init finds a nested manifest (R21, 2026-10-20)

- **A separate scan before the real one.** Lost: it would read every
  directory twice on every successful `init`, which is the common case on
  trees of millions of files.
- **Refuse when the walk reaches the nested manifest.** Chosen: it costs
  nothing when the tree is clean. The recorded cost: on a tree that does
  hold a nested manifest, everything sorted before it is hashed before the
  refusal, which can be hours on terabytes. A `--check-only` scan was
  named as the remedy. It was not built.

### How check finds deleted entries (2026-10-19)

- **A second pass over the manifest.** Chosen. It is one `lstat` per
  stored entry, which is cheap next to hashing terabytes, and it keeps
  `check` from writing anything.
- **A merge-join during the walk.** It would avoid the second pass, but it
  needs the store's key order to equal the walk order. The design allowed
  it as a later optimization and did not require it. It was not built.

### Where the per-entry lines of -v go (2026-11-16, [#30](https://github.com/irsync-dev/irsync/issues/30))

1. **Stdout, as lines next to `ADD`, `CHG` and `DEL`.** Chosen. One
   ordered stream holds every entry, so `fileset check -v > log` is a
   full record. It matches `irsync -v`, which lists files on stdout.
   Stdout changes only under `-v`.
2. **Stderr, with a prefix of their own.** Stdout never changes, but the
   two streams mix out of order on a terminal, and a full record needs
   both captured.
3. **Stderr, as `INFO checked ...`.** As 2, and harder to tell from the
   other `INFO` lines.

For the prefix of a matching entry: `OK` does not line up with the
three-letter prefixes. Symbols (`===`, `+++`, `---`, `!!!`, `###`) line
up but clash with the shell (`!!!`), with regular expressions (`+++`),
with diff headers and with Markdown, and would change the existing lines.
`EQL` won over `UNC`, `SAM`, `MAT` and `VFY`: it claims only that the
compared fields are equal.

### The pattern matcher of list (2026-11-16, [#29](https://github.com/irsync-dev/irsync/issues/29))

1. **A small matcher inside fileset.** Chosen in the design: about 80
   lines plus tests, on raw bytes, with no new dependency. It follows the
   rules of irsync's `--exclude` patterns. Cost: two implementations to
   keep alike.
2. **Move irsync's matcher into a shared crate.** Rejected in the design
   "for now": a new crate and a change on the sync path, for a listing
   feature. It could be done later if a third user appeared.
3. **The `globset` library.** Rejected: new third-party crates to review,
   and rules that differ slightly from irsync's.

This choice was reversed the same day; see "list" under Decision.

## Decision

We will keep fileset as a tool of its own that records a tree in one
manifest at the tree's root and checks the tree against it, with the
verbs `init`, `update`, `check` and `list`. The parts follow in time
order.

### The first design (2026-10-19)

The design marked which choices were the user's, which were the
designer's, and which were left to the builder.

**Commands and flags.** The first design had two verbs that scan, `update`
and `check`. Both took `--cross-mount-points` and `--no-dir-sort`.
`update` took `--store` and `--rehash`. `check` took `--relaxed`,
`--paranoid`, `--ignore FIELD` and `--require FIELD`. All took
`--manifest MPATH`, `--fail-on-warnings`, `-j`/`--jobs N` and
`-q`/`--quiet`. The names `--relaxed`, `--paranoid`, `--ignore`,
`--require`, `--manifest`, `-j` and `-q` were the designer's choice; the
rest were the user's.

**The manifest.**

- The manifest is a storage abstraction, the `Store` trait, with two
  implementations: SQLite, the default, in the file
  `PATH/.fileset.sqlite`, and fjall in the directory `PATH/.fileset.fjall`.
  The two were to be compared later for disk size, read speed and write
  speed, so the design had to keep them interchangeable.
- The key is the path relative to the root, in both. In SQLite every
  recorded property is a real column, and extended attributes live in a
  child table keyed by path and name. In fjall the value is a protobuf
  message, `Entry`, that holds all properties.
- `update` on SQLite first upgrades the schema to the current version.
  `check` never writes: on an older schema it exits with code 2 and tells
  the user to run `update`. Both stores refuse a manifest written by a
  newer schema version.
- The backend of an existing manifest is detected, not asked for. If both
  stores' files exist at the root, that is an error. With `--manifest`, a
  directory is fjall and a regular file is SQLite. A `--store` that names
  another backend than the existing manifest is an error.
- `--manifest MPATH` moves the manifest anywhere. The point is read-only
  media: to check a backup mounted read-only, or a snapshot, copy the
  manifest off it and point `--manifest` at the copy. Neither store is
  required to open without writing to its own files, so `check` with the
  manifest inside a read-only tree may fail with exit 2 and a message that
  suggests `--manifest`.
- When `MPATH` lies inside the tree, that object gets the `store` flag,
  exactly as the default location would. When it lies outside, nothing in
  the tree is flagged.
- The manifest's own files are recorded as present, never hashed, and
  their metadata is exempt from comparison. The `.fileset.sqlite` file or
  the `.fileset.fjall` directory gets one entry flagged `store`. The
  contents of `.fileset.fjall/` are not walked. SQLite's sidecars (`-wal`,
  `-shm`, `-journal`) are not recorded.
- `update` ends by checkpointing and truncating the SQLite WAL and
  closing cleanly, so that one `.fileset.sqlite` file is complete and can
  be copied or synced on its own. Designer's call.

**Scanning.**

- Directory entries are sorted by name, byte by byte, before they are
  visited, unless `--no-dir-sort` is given. This makes the walk order, and
  so the output order, the same on every run.
- Symlinks are never followed. Every stat is an `lstat`.
- Mount points are not crossed unless `--cross-mount-points` is given. A
  directory whose device differs from the root's is recorded with its own
  metadata but not entered, with a warning that names it. Known limit,
  accepted: on btrfs every subvolume reports a device number of its own,
  so a tree with subvolumes or snapshots is cut short by default and needs
  `--cross-mount-points`.
- `update` does not hash a regular file again when its size, its mtime to
  the nanosecond and its inode all match the stored entry; it keeps the
  stored checksum. `--rehash` hashes every regular file. `check` hashes
  every regular file it can read.
- A nested `.fileset.sqlite` or `.fileset.fjall` below the root produced
  a warning and was then tracked like any other file or directory. This
  changed for `init` on 2026-10-20; see below.

**Comparison.** Three tiers:

| Tier | Compared |
| --- | --- |
| `--relaxed` | type, content (BLAKE3), symlink target, device numbers |
| default | relaxed, plus mode, mtime, size |
| `--paranoid` | default, plus uid, gid, hard link count, extended attributes |

- The hard link count is compared only in the paranoid tier, or with
  `--require nlink`, because it differs for good reasons between a source
  and a copy.
- Extended attributes are recorded on every supported file system and
  compared only in the paranoid tier, or with `--require xattr`.
  Designer's call: the user asked for xattr support without placing it in
  a tier.
- `--ignore` and `--require` adjust whichever tier is in effect, so
  "default plus owner" is `--require uid --require gid`.

**Output.** One line per differing object, on stdout:

```text
ADD <path>
DEL <path>
CHG <path> <field>=<old>→<new> [<field>=<old>→<new> ...]
```

- `ADD`: on disk, not in the manifest. `DEL`: in the manifest, not on
  disk. `CHG`: in both, with at least one compared field differing.
- Every differing field is listed. Showing both the stored and the
  observed value was the designer's addition, so that the line stands
  alone. If the type differs, only `kind=` is shown.
- Warnings go to stderr with the prefix `WARN `. Progress goes to stderr
  only when stderr is a terminal and `-q` is not given. A summary line
  goes to stderr at the end, with the counts of added, deleted, changed
  and unchanged entries and of warnings.
- Exit codes: 0 clean, 1 differences found, 2 the run itself failed (the
  manifest cannot be read, the root is not a directory, the schema is too
  new, and so on). Warnings alone do not change the exit code unless
  `--fail-on-warnings` is given; then a run that would exit 0 exits 1.
  This holds for both verbs, so `update --fail-on-warnings` fails on a
  file that cannot be read.

**The data model.** One entry per object, keyed by its path relative to
the root. The root itself is recorded under the path `.`. Paths are byte
strings, not UTF-8, and keys in both stores are raw bytes. For display,
bytes that cannot be printed or are not UTF-8 are escaped.

| Field | Source | Compared in |
| --- | --- | --- |
| kind | type bits of `st_mode`: dir, file, symlink, fifo, socket, chardev, blockdev, other | always |
| mode | permission bits with suid, sgid and sticky (`st_mode & 07777`) | default |
| uid, gid | `st_uid`, `st_gid`, numbers only | paranoid |
| size | `st_size` | default; regular files and symlinks only |
| nlink | `st_nlink` | paranoid; never for directories |
| ino, dev | `st_ino`, `st_dev` | never (used to skip hashing and to find mount points) |
| rdev | `st_rdev`, for chardev and blockdev | default; device nodes only |
| mtime | `st_mtim`, seconds and nanoseconds | default |
| ctime | `st_ctim`, seconds and nanoseconds | never (cannot be set; recorded for forensics) |
| blake3 | 32-byte BLAKE3 of the content; regular files only; absent if unreadable or the store file | relaxed and up |
| target | the symlink target's bytes | relaxed and up |
| xattrs | sorted list of (name, value) byte pairs, read without following symlinks | paranoid |
| flags | `store` (the manifest's own file), `unreadable` (no hash could be computed) | not compared |
| generation | the counter of the `update` run | never |

- Names of users and groups are not recorded on purpose: they are a
  lookup, not a property of the object.
- atime is not recorded: it is noise, and the tool itself changes it.
- Timestamps are compared exactly, to the nanosecond.

Special cases in the comparison:

- **The root** (`.`): its mtime is exempt, because writing the manifest
  changes it. Everything else is compared.
- **Store entries**: the kind is compared; every other field is exempt.
- **Unreadable at update time** (no hash): `check` warns that no stored
  checksum exists for the path and compares the other fields. If the file
  can be read at check time it is still not hashed, since there is nothing
  to compare with.
- **Unreadable at check time**, with a stored hash:
  `CHG <path> blake3=<hex>→unreadable`.
- **Directories**: `size` and `nlink` are never compared. ext4, btrfs,
  ZFS and APFS all report different directory sizes for the same contents,
  which would make every check across file systems noisy. Both are still
  recorded. So fields apply per kind as well as per tier, as `rdev`
  already did.
- **Symlink mode**: Linux reports 0777 for every symlink; macOS lets it be
  set. It is compared like any other mode. A sync from Linux to macOS
  shows this as a difference; `--ignore mode` or `--relaxed` is the
  remedy. A documented limit.

**The engine, as first designed.** One engine with two drivers: the engine
walks the tree and produces a stream of observed entries; `update`
reconciles the stream into the store, and `check` compares the stream
with the store.

- One walker thread, depth first, directories before their contents. It
  keeps no state per tree beyond the current directory's entries and its
  stack.
- Regular files that need hashing go through a bounded channel to a pool
  of `-j` hasher threads; the bound caps memory. Results come back out of
  walk order, so the consumer puts them back into walk order before it
  prints. The mechanism was the builder's choice; the property was
  required.
- `update` read a `generation` counter from the store, raised it to `G`,
  wrote every entry it saw with `generation = G`, and at the end deleted
  every entry of another generation: the objects that had gone. The
  counter was what made deletions visible without a set of visited paths
  in memory. Writes went in batches of a few thousand entries. An
  interrupted run could leave a mix of generations; the next `update`
  repaired it.
- `check` opened the store read-only, walked, reported `ADD` and `CHG`,
  and then ran the second pass for `DEL`.

**The stores, as first designed.** The `Store` trait needed a point lookup
by path, streaming iteration in key order, batched writes, an atomic
metadata update and the generation sweep. SQLite used `rusqlite` with the
bundled library, WAL mode and `synchronous=NORMAL` during `update`, a
`meta` table (`schema_version`, `generation`, `tool_version`,
`created_at`, `updated_at`), an `entries` table without rowid keyed by
the path, and an `xattrs` table keyed by path and name. Migrations were an
ordered list of SQL scripts, one per schema version. fjall used one
keyspace for entries and one for the same meta keys. Its protobuf lives in
`crates/fileset/proto/` and is compiled at build time with `prost-build`
and `protox`, with no system `protoc`; field numbers never change. The
schema version is recorded in fjall too, so that a later change of meaning
can be detected.

**The crate.** `crates/fileset/` is a workspace member with the binary
`fileset`. It may use the workspace's dependency table to pin versions
only, and must not depend on `irsync` or `irsync-proto`.

**Left to the builder**, and what was built: the thread pool, channel
sizes and reorder buffer; how BLAKE3 reads a file; the progress indicator;
the error types and how warnings are counted; the migration framework. The
escape syntax became `\xNN` for control bytes and bytes that are not
UTF-8, `\\` for a backslash and `\u{...}` for C1 controls and the bidi
formatting characters.
Timestamps in `CHG` lines are UTC with nanoseconds. `ADD` lines show the
kind, as the designer preferred: `ADD <path> kind=file`. The second
`lstat` pass stayed.

### Amendments during the build (2026-10-19)

These rulings were taken while the first version was built.

- **R4: the `--store` mismatch error also applies when the manifest is
  found through `--manifest`.** The first code checked only the manifest
  inside the tree. The design says the backend must match the manifest
  wherever it lives. Cost if wrong: an error only when the two flags
  disagree, which is a user mistake anyway.
- **R8: the `--manifest` hint on a failed read-only open.** The design
  promised that the error suggests `--manifest`; the first code missed it.
  It was added in the final round of fixes.
- **R9: content `check` cannot observe is a difference, not a warning.**
  When the second pass finds a stored entry below a directory the walk
  could not enter (it could not be read, or it is a mount point that was
  not crossed), or when `lstat` fails for another reason than "not found",
  `check` prints `CHG <path> kind=<kind>→unverified`, counts it as
  changed, and exits 1. Why: the first design text let `check` exit 0
  while a rotted directory hid its contents, which defeats the archival
  purpose. The anti-goal "a check that passes while content differs"
  outranks the rule that warnings alone never change the exit code. Cost
  if wrong: a stricter check than the design first described. `--relaxed`
  does not soften this.
- **R10: the store's parent directory is mtime-exempt, like the root.**
  Writing the manifest and its sidecars changes that directory's mtime, so
  comparing it would always report a change. The root is simply the
  default store's parent. Cost if wrong: one directory's mtime drift goes
  unreported; its content and mode are still compared.
- **R11: no nested-manifest warning for a direct child of the root.** A
  manifest at the top is the tree's own and is not "nested"; the first
  walker warned about its own manifest. A `.fileset.sqlite` or
  `.fileset.fjall` directly below the root that is not the one in use is
  tracked as an ordinary object, without a warning. Today the same holds
  for `.fileset.redb` (`NAMES` in `crates/fileset/src/store.rs`). This
  keeps the read-only workflow, `--manifest` pointing at a copy, free of
  warnings.
- **`update` claims its generation before it writes entries**, so that an
  interrupted run cannot leave entries the next run would take for
  current.
- **`check` never creates a fjall manifest.** Opening one read-only or
  read-write needs fjall's own marker files to exist.
- **A failed read of extended attributes or of a symlink target keeps the
  entry**, with a warning, instead of dropping it and everything below it.

Two rulings were about tests only:

- **R6:** in the test with an added, a deleted and a changed entry, the
  sorted walk order puts `CHG m` before `ADD n`. The plan's expected
  output had them the other way round, a slip in copying.
- **R7:** deleting `d/f` changes the mtime of `d`, and that is a real
  change. The test restores the mtime of `d` after the delete; the
  comparator was right and was not loosened.

### init and update become two verbs (2026-10-20)

At first `update` created the manifest when none existed. The user asked
for a split: `init` creates the manifest and refuses an existing one;
`update` needs one, refuses to create it, and points at `init`. Both run
the same engine.

- **R18: `--store` moved to `init`; `--rehash` stayed on `update`.** The
  user asked for the split without saying where the flags go. The backend
  is chosen at creation and detected afterwards, so `--store` on `update`
  could only ever trigger the mismatch error. `--rehash` has no effect on
  a first scan, which hashes everything anyway. Cost if wrong: adding a
  flag back to a verb is a few lines and breaks nothing.
- **R19: the split lives in the engine, not in the command line.** The
  options carry a `Mode` enum, and the engine refuses the wrong
  precondition after it has located the manifest and before it opens the
  store. Why: both the command line and the test helpers build the
  options, and the precondition belongs with the code that would otherwise
  create the store.
- **R20: the test helper picks the mode by whether a manifest exists.** It
  returns `Init` on a fresh tree and `Update` on a tracked one, so the
  sixty-odd engine tests of the time kept reading as a user would type
  them. Tests that need the other mode set it. Cost if wrong: a test could
  run `init` where `update` was meant; the tests of the two preconditions
  cover both directions.

The message of `check` on an old schema still says to run `update`. That
is right: a manifest with an old schema exists.

### init refuses nested manifests (2026-10-20)

The user asked `init` to refuse a tree with a manifest in any
subdirectory. Until then a nested manifest was a warning for every verb.

- **R21: the refusal comes when the walk reaches the nested manifest**,
  not from a scan beforehand. See "Options considered".
- **R22: a failed `init` removes the manifest it created.** This covers
  the nested-manifest refusal and every other error after the store was
  created, SQLite's sidecars included. A half-built manifest has no value,
  and leaving it would make the next try fail with "already exists". A
  manifest that existed before the run is never touched, because it is
  opened for reading and writing, not created. If the removal fails, that
  is reported as a warning.
- **R23: `update` and `check` still only warn.** Manifests made before
  this rule may sit above nested ones, and `check` on an archive must keep
  working. Cost if wrong: a nested fileset is still tracked as ordinary
  content, as before. A nested fjall directory is walked and its contents
  hashed.

### init refuses a root inside a fileset (2026-10-20)

The user asked `init` to walk up from `PATH` to `/` and refuse if a
parent directory holds a manifest.

- **R24: ancestors are checked by name only, on the canonical root.** One
  `lstat` per ancestor and name is the whole cost, so the check runs
  before the store is created (exit 2). The error names the nearest match.
  Making the root canonical first means a symlinked `PATH` is judged by
  where it really lies. Symlinks in ancestors are not followed. Cost if
  wrong: a fileset whose manifest is kept outside the tree with
  `--manifest` is not seen from below, and a dangling symlink named like a
  manifest counts as one. Both matched how the root's own manifest was
  located.
- **R25: only `init` looks upward.** `update` and `check` keep working
  inside an enclosing fileset. They work on a manifest that already
  exists, which this rule cannot forbid after the fact. A stricter rule
  can be added to `update` later.

### Built-in excludes (2026-10-29)

macOS keeps some names at the top of every volume for itself, and refuses
ordinary users even a stat of some of them. From 2026-10-29 fileset skips
these names by default: `.DocumentRevisions-V100`, `.Spotlight-V100`,
`.TemporaryItems`, `.Trashes` and `.fseventsd`. `--no-builtin-excludes`
walks them like any other entry. The same change added `-v`.

- **R26: excludes match by name, before the stat.** A file named
  `.Trashes` at a volume top is skipped as well as a directory. The stat
  of the directory is what macOS refuses on some volumes, and the type
  would not change the answer.
- **R27: a volume top is the root, or a directory whose device differs
  from its parent's.** Without `--cross-mount-points` the walk never
  enters such a directory, so in practice only the root's names are
  checked.
- **R28: `check` forgets stored entries at or below an exclude the walk
  skipped.** A manifest written with `--no-builtin-excludes`, or before
  this rule, may hold them; they are not differences. A stored exclude
  that has since gone from disk is still reported as deleted: the rule
  goes by what the walk saw, not by names.
- **R29: an `INFO` channel on `Warnings`.** Skipping an exclude printed
  `INFO skipping built-in exclude <path>` on stderr. The line was not
  counted as a warning, so it did not trip `--fail-on-warnings`, and it
  printed only with `-v`. This channel was removed on 2026-11-16; see the
  next part.

### One line per entry with -v (2026-11-16, [#30](https://github.com/irsync-dev/irsync/issues/30), [#40](https://github.com/irsync-dev/irsync/pull/40))

A study user reported that during `fileset check` the only sign of life
is a spinner, and that entries that match print nothing. With `-v`,
`check`, `update` and `init` print one line on stdout for every entry as
it is handled, so a run can be watched and its output kept as a full
record.

- **`-v` turns the spinner off**, as `filegen -v` does. `-v` and `-q`
  conflict. With `-v`, stdout is flushed after every line, so lines appear
  as entries are handled and not in bursts.
- **Every line starts with a three-letter prefix** and one space. A prefix
  says how the disk and the manifest relate for one path, and means the
  same in every command.

| Prefix | In `check` | In `init` and `update` |
| --- | --- | --- |
| `EQL` | in both, every compared field matches (`-v` only) | nothing `check` could report changed |
| `CHG` | in both, something differs (always) | the entry changed in a way `check` could report |
| `ADD` | on disk, not in the manifest (always) | new entry recorded |
| `DEL` | in the manifest, not on disk (always) | entry dropped: the path is gone or is no longer walked |
| `SKP` | skipped on purpose (`-v` only) | skipped on purpose |

- `init` and `update` print on stdout only with `-v`. `init` only ever
  prints `ADD` and `SKP`.
- **In `update`, `CHG` covers every field `check --paranoid` compares,
  and a checksum gained or lost.** A row rewritten for anything else is
  `EQL`: the root's mtime and a manifest inside the tree change on every
  manifest write, and `check` reports neither. This keeps `CHG` meaning
  the same in both commands and for every store. The design was corrected
  on this point the day it was written.
- **The entry form** is `<path> kind= size= mtime= mode=`, then `blake3=`
  when the entry has a checksum. Directories, symlinks and files not
  hashed in this run (`check --ignore blake3`, a hash that failed) have
  none, and the field is left off. The checksum is printed in full.
- In `check`, `EQL` shows the values seen on disk; `CHG`, `ADD` and
  `DEL` are unchanged. In `init` and `update`, `ADD`, `CHG` and `EQL`
  show the entry as now recorded, and `DEL` is `DEL <path>`.
- **`SKP <path> reason=<reason>`.** The only reason is `builtin-exclude`.
  This line replaces the `INFO` line of R29; nothing prints `INFO` any
  more.
- Lines come in walk order. `DEL` lines come after the walk, as in
  `check` before.

Noted in [#40](https://github.com/irsync-dev/irsync/pull/40): if stdout closes early
(`fileset check -v DIR | head`), the run ends with a broken-pipe error and
exit 2. The pull request quoted it as `error: Broken pipe`; today every
error line starts with `fileset:` (`fail` in
`crates/fileset/src/program.rs`). If that happens while `update -v` prints
its `DEL` lines, the manifest is still finished and closed before the error
is reported. `list` is the exception: it ends without an error when its
reader stops early.

### list (2026-11-16, [#29](https://github.com/irsync-dev/irsync/issues/29), [#44](https://github.com/irsync-dev/irsync/pull/44), [#46](https://github.com/irsync-dev/irsync/pull/46))

A study user reached for `fileset list` and found no such command. Until
then the only way to learn what a manifest holds was to run `check`
against a tree and read the differences.

```text
fileset list [-v] [--manifest MPATH] PATH [PATTERN]
fileset ls   ...
```

Decided with the user:

- `PATH` is the root of the tree, as on the other commands, and
  `--manifest` works as it does there. `PATTERN` is optional; without it
  every entry is listed. `-v` prints everything recorded for each entry.
  `ls` is another name for `list`.
- One line per entry on stdout, with no prefix: the line starts with the
  path. The fields are those of the `EQL` line of `check -v`, plus
  `target=` for a symlink with a recorded target. With `-v` the line goes
  on with `uid=`, `gid=` and `nlink=`, then `rdev=` for a character or
  block device, then one `xattr:<name>=<value>` per extended attribute in
  name order, the value cut at 64 bytes as in `CHG` lines.
- Entries come in the byte order of the whole path, which is how the
  stores keep them. Nothing is sorted. A directory is followed by its
  contents, except that a sibling whose name goes on with a byte below `/`
  (space, `-`, `.`, `+`, `,`) comes in between: `2024`, `2024-old`,
  `2024.txt`, `2024/a.jpg`.
- The pattern is a glob, matched against the whole path below the root.

The designer's calls:

- None of the options about walking and hashing exist on `list`
  (`--jobs`, `--walk-threads`, `--cross-mount-points`, `--no-dir-sort`,
  `--no-builtin-excludes`, `--fail-on-warnings`, `-q`).
- With `--manifest`, `PATH` does not have to exist: a copy of a manifest
  can be listed without its tree.
- A manifest that cannot be opened is treated as `check` treats it: the
  same errors, exit code 2. That includes a manifest left unfinished by an
  interrupted `init`, if `check` refuses it.
- The root is listed as `.`, which is how it is stored.
- Nothing is printed on stderr on success: no progress, no summary.
- When stdout is closed early (`fileset list ~/Photos | head`), `list`
  stops quietly and exits 0. Any other write error is exit 2.
- Exit code 0 also when the pattern matched nothing.
- The pattern follows irsync's `--exclude` patterns. `*` matches any run
  of bytes except `/`. `**` matches any run of bytes, `/` included. `?`
  matches one byte except `/`. `[abc]`, `[a-z]`, `[!a-z]` and `[^a-z]`
  match one byte except `/`. `\` takes the next byte literally. Anything
  else matches itself, and a `[` with no closing `]` is a plain `[`. No
  pattern is an error. The match is on bytes and is case-sensitive.
- So `*.jpg` lists the top level only, `**/*.jpg` every level below the
  top, `2026/**` everything under `2026`, and `2026` only that one entry.
  A pattern that matches a directory does not list what is inside it.
- The pattern is matched against the stored path, not against the escaped
  form that is printed.

Added while it was built ([#44](https://github.com/irsync-dev/irsync/pull/44)):

- Trailing slashes and a leading `./` of the pattern are ignored, so
  `2026/` means `2026`.
- Several patterns, which is what an unquoted glob becomes once the shell
  has expanded it, exit 2 with a hint to quote the pattern.
- Known limits: a pattern with a leading `/` lists nothing, and with
  `--manifest` a `PATH` that exists but is a file is still rejected.

**Reading extended attributes.** The walk over a SQLite manifest did one
extra lookup per entry. It changed to a single left join on the attribute
table, as the single-entry lookup already did. Measured on one million
entries: 0.15 s without attributes, 0.27 s with the join. So `list` has
one code path for both modes, and `check` got the faster walk too.

**A bug found on the way.** fileset's new matcher and irsync's existing
one (`--exclude`, `--include`) both retried every split for every `*`,
so a pattern with many stars against one long repetitive name could run
for minutes. [#44](https://github.com/irsync-dev/irsync/pull/44) made both remember the positions that failed. What
a pattern matches did not change.

**The matcher moved into a shared crate the same day.** [#44](https://github.com/irsync-dev/irsync/pull/44) shipped
option 1, a second small matcher inside fileset, and left a note to
revisit the two matchers before the beta ends, because any change in what
a pattern matches is a breaking change. [#46](https://github.com/irsync-dev/irsync/pull/46), stacked on it, settled
that at once with option 2: both tools use the new crate `irsync-glob`,
so the rules cannot drift apart. `crates/fileset/src/glob.rs` keeps only
the small wrapper that ignores trailing slashes and a leading `./`.
`globset` 0.4.21 was tried again for that change and compared with rsync
3.4.1. It lost because irsync's patterns have to mean what rsync's mean,
and it differs in ways that cannot be configured away:

| Pattern | rsync and irsync | globset |
| --- | --- | --- |
| `a/**.o`, `**.jpg`, `d**` | `**` crosses `/` anywhere | only as a whole path part, so `a/**.o` misses `a/b/x.o` |
| `/**/*.jpg`, `a/**/b` | `**/` needs at least one directory | also matches none, so `a/**/b` matches `a/b` |
| `{a,b}` | plain characters | means "a or b" |
| `[!x]` | never matches `/` | matches `/` |
| `[ab`, `x{`, `a}b`, a trailing `\` | plain characters | an error |
| patterns with bytes that are not UTF-8 | work | cannot be written |

The same list is in the documentation of `crates/irsync-glob/src/lib.rs`.

### Two rulings from the Windows port (2026-11-23, [#267](https://github.com/irsync-dev/irsync/pull/267))

- **R50: the second pass of `check` stats a stored path with the walk's
  own call.** The pass used std's `symlink_metadata`. On Windows that call
  falls back to the directory listing when opening the file is refused, so
  a file the walk could not stat (one with a deny entry for reading, say)
  looked present, and `check` reported nothing for it. It now calls
  `platform::lstat`, as the walk does, so the two agree and such a file is
  `unverified`. On Unix both were the same system call already. Cost if
  wrong: none; a stored path that cannot be seen is a difference, as the
  book says.
- **R51: the built-in excludes are per platform.** On Windows they are
  `System Volume Information`, which cannot be read, and `$RECYCLE.BIN`,
  which holds other users' deleted files. They match in any ASCII case,
  since NTFS names are case-insensitive. On Unix they stay the five macOS
  names, compared byte for byte. The platform module holds the list and
  the matcher, so the walk has no platform branch. As on Unix they apply
  at the top of a volume, which on Windows is the root of the tree only:
  the walk enters no mounted volume there. The macOS names are ordinary
  entries on Windows. Cost if wrong: a tree whose root really holds a
  folder of one of these names leaves it out unless
  `--no-builtin-excludes` is given.

### What is true today

Checked against `crates/fileset/src/` and `book/src/fileset/reference.md`
on 2026-12-10. Everything above holds, with these changes:

- **Three stores.** `--store` takes `sqlite`, `fjall` or `redb`; SQLite is
  still the default. The redb store keeps the manifest in the one file
  `PATH/.fileset.redb` and opens on read-only media ([#192](https://github.com/irsync-dev/irsync/issues/192),
  [#200](https://github.com/irsync-dev/irsync/pull/200), [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md)). With `--manifest`, a directory is read as fjall, a
  file that starts as a redb file as redb, and any other file as SQLite.
  More than one manifest at the root is an error that asks for
  `--manifest`. The nested-manifest and ancestor rules go by all three
  names (`NAMES` in `crates/fileset/src/store.rs`). The question of the
  first design, whether fjall or SQLite becomes the only backend, was not
  answered that way.
- **The hint of R8** is given for SQLite and fjall only (`cannot_open` in
  `crates/fileset/src/engine.rs`): "if it is on read-only media, copy it
  elsewhere and pass --manifest". A redb manifest needs no copy.
- **An interrupted `init`.** Since 2026-10-29 `init` replaces, with a
  warning, a manifest that an interrupted `init` left behind and that
  holds nothing; `update` refuses such a manifest and points at `init`.
  This narrows "`init` refuses an existing manifest".
- **A manifest at the root that is a symbolic link is refused** since
  [#171](https://github.com/irsync-dev/irsync/pull/171), which stopped trusting a manifest that came with the tree. A
  path named with `--manifest` may be a link. The ancestor check of R24
  still tests existence without following links, so a dangling link named
  like a manifest still counts there.
- **What `check` hashes.** `check` hashes a regular file only when the
  manifest has an entry for it and content is compared, not "every file it
  can read".
- **The walk does the lookups.** The walk threads look entries up in the
  manifest and hand the stored entry to the engine ([#189](https://github.com/irsync-dev/irsync/issues/189), [#198](https://github.com/irsync-dev/irsync/pull/198)).
  The second pass over the manifest is still there, for `DEL` and
  `unverified` (`crates/fileset/src/engine/check.rs`). It also reports
  as `DEL` everything stored below a directory that has become a file or
  a symlink. The first design did not say so; the first build did it from
  2026-10-19.
- **The engine.** The walk is parallel (`--walk-threads`, default 4), and
  `update` leaves unchanged rows alone and sweeps by the set of paths it
  saw, not by generation. `update` has `--force-xattr-reads`, and `init`
  and `update` have `--no-compaction`. All of this is in [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md).
- **Windows.** fileset runs on Windows, and `check` reads a manifest made
  on the other family of systems, with a `NOP` line for what cannot exist
  there ([#408](https://github.com/irsync-dev/irsync/issues/408), [#262](https://github.com/irsync-dev/irsync/pull/262), [#488](https://github.com/irsync-dev/irsync/pull/488), [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md)). The platform calls sit
  in `crates/fileset/src/platform/`.
- **`fileset man`** is a fifth command since 2026-12-09 ([#546](https://github.com/irsync-dev/irsync/issues/546), [#555](https://github.com/irsync-dev/irsync/pull/555),
  [ADR-0032](ADR-0032-man-pages.md)). The man pages themselves came with [#54](https://github.com/irsync-dev/irsync/pull/54).
- **Shared code.** fileset depends on two crates of this workspace,
  `irsync-glob` and `irsync-man` (`crates/fileset/Cargo.toml`). It still
  depends on neither `irsync` nor `irsync-proto`. See "Open points".
- **The README sentence** of parked item 17 is gone: `crates/fileset/README.md`
  is a short pointer now, and the book says what happens at mount points.

## Consequences

### What gets better

- A copy can be judged by a tool that was not written with the copier.
  The manifest travels with the tree, so the far side needs nothing else.
- `check` cannot pass while it was unable to look. A directory that could
  not be read, a mount point that was not crossed and a path that could
  not be stat'ed all count as differences.
- Output is the same on every run, so two runs can be compared with
  `diff`, and tests can assert exact lines.
- With `-v`, the output of a run is a full record, and `grep -v '^EQL'`
  leaves what differs. `list` prints the same line, so one script reads
  both.
- `init` cannot quietly overwrite a manifest, and cannot create a fileset
  inside another one or around one.

### What gets worse, or harder

- `check` is stricter than the design first described (R9). A tree with
  btrfs subvolumes, or any mount point below the root, exits 1 unless
  `--cross-mount-points` is given.
- `init` on a tree that does hold a nested manifest may hash for hours
  before it refuses (R21).
- A fileset whose manifest is kept elsewhere with `--manifest` is not seen
  by the ancestor check, and a dangling symlink named like a manifest
  counts as one (R24).
- The mtime of the directory that holds the manifest is never checked
  (R10).
- A tree whose root really holds a folder with the name of a built-in
  exclude leaves it out unless `--no-builtin-excludes` is given (R51).
- A symlink's mode differs between Linux and macOS, so a tree carried
  between them shows `mode=` changes on symlinks.
- The line formats are now an interface: `ADD`, `CHG`, `DEL`, `EQL`,
  `SKP` and the `list` line are read by scripts and shown in the book.
- The pattern rules of `list` are tied to irsync's. A change in what a
  pattern matches is a breaking change for both tools.

### Risks

- **A nested fileset goes unnoticed by `update` and `check`.** They only
  warn (R23). The warning `nested manifest at <path>` is the signal, and
  `--fail-on-warnings` turns it into exit 1.
- **A test runs `init` where `update` was meant** (R20). The tests of the
  two preconditions cover both directions.
- **Shared crates weaken the independence claim.** One bug in
  `irsync-glob` would be in both tools. Today the matcher is used by
  `list` only, not by `check`, so it cannot make a check pass.
  [#311](https://github.com/irsync-dev/irsync/issues/311) watches this.

### Open points

From the first design, "not blocking v1", with their state on 2026-12-10:

- A tolerance for timestamps on file systems with coarser steps. Not
  built; the remedy is `--ignore mtime` or `--relaxed`. (A check across
  Unix and Windows compares in steps of 100 ns; see [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).)
- macOS ACLs. Not recorded.
- A text export verb. `list` does this since 2026-11-16.
- Allowing nested filesets behind a flag. Not built.
- Finding mount points through the mount table instead of `st_dev`, for
  btrfs subvolumes. Not built.
- Whether fjall or SQLite wins the comparison and becomes the only
  backend. Not decided that way; see [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md).

Parked during the build:

- **Parked 16: a race between the two passes of `check`.** A file created
  or deleted between the walk and the pass over the store can appear once
  too often, or not at all, in that run's output. Harmless on a tree at
  rest, which is the intended use. Still so.
- **Parked 17: one README sentence about mount points** was only accurate
  when `update` had run with `--cross-mount-points`. Documentation only;
  the sentence no longer exists.

Named in rulings and not built: a `--check-only` scan for nested
manifests before `init` (R21), and a rule that `update` also looks upward
(R25).

[#311](https://github.com/irsync-dev/irsync/issues/311) settled how fileset stays independent of irsync without
copying code: it shares formats, not code, for the WTF-8 name handling.
fileset, filegen and irsync each convert names their own way and pass the
shared test cases in `testdata/wtf8.txt`, of which each crate keeps an
identical copy (#762). The shared `irsync-glob` crate
was out of its scope.

## Impact

- **Users:** the commands `fileset init`, `update`, `check` and `list`
  (`ls`), their options, the line formats and the exit codes 0, 1 and 2,
  as in `book/src/fileset/reference.md`. `init` refuses a tree that
  already has a manifest, lies inside a fileset or contains a nested one;
  `update` refuses a tree that has none.
- **Wire protocol:** none. fileset does not speak irsync's protocol.
- **Stored state:** the manifest: `.fileset.sqlite`, `.fileset.fjall` or
  `.fileset.redb` at the root of the tree, or wherever `--manifest`
  names. `update` migrates an older schema; `check` refuses one and says
  to run `update`; every command refuses a newer one. The schema version
  is still 1 (`SCHEMA_VERSION` in `crates/fileset/src/store.rs`).
- **Security:** symlinks are never followed. What a manifest that came
  with a tree may do is limited by [#171](https://github.com/irsync-dev/irsync/pull/171); the stores are in [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md).
- **Platforms:** designed for Linux and macOS. The built-in excludes are
  per platform (R51). Windows is in [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md).
- **Dependencies:** the first design assumed `clap`, `blake3`, `rusqlite`
  (bundled), `fjall`, `prost` with `prost-build` and `protox`, `xattr`,
  `nix` or `libc`, and `anyhow` or `thiserror`. Today's list is in
  `crates/fileset/Cargo.toml`; it uses `libc` and `anyhow`, and adds
  `redb`, `irsync-glob` and `irsync-man` among others.
- **Performance:** the walk over a SQLite manifest with the attribute
  join: 0.27 s for one million entries, 0.15 s without attributes. The
  ancestor check of `init` costs one `lstat` per ancestor and name. The
  rest is in [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md).
- **Documentation:** the book's fileset pages under `book/src/fileset/`:
  `introduction.md`, `tutorial.md`, `how-it-works.md`, `reference.md`
  and the how-to guides. The reference is also the source of the man page
  ([ADR-0032](ADR-0032-man-pages.md)).

## Implementation

The first version was built on 2026-10-19 from the design, the verb split
and the nesting rules on 2026-10-20, the built-in excludes on 2026-10-29,
all before the project used pull requests. `-v` came with [#40](https://github.com/irsync-dev/irsync/pull/40),
`list` with [#44](https://github.com/irsync-dev/irsync/pull/44) and [#46](https://github.com/irsync-dev/irsync/pull/46), the two Windows rulings with [#267](https://github.com/irsync-dev/irsync/pull/267).

Where the code is today:

- `crates/fileset/src/cli.rs`: the commands and options.
- `crates/fileset/src/engine/update.rs`: `init` and `update`, the `Mode`
  enum of R19, the preconditions, the ancestor check and the removal of a
  manifest a failed `init` created.
- `crates/fileset/src/engine/check.rs`: `check`, with the second pass,
  `unverified` and the handling of excludes of R28.
- `crates/fileset/src/engine/list.rs` and `crates/fileset/src/glob.rs`:
  `list` and its pattern.
- `crates/fileset/src/store.rs`: where the manifest is found, the
  `--store` mismatch of R4 and the ancestor lookup of R24.
- `crates/fileset/src/walk.rs`: the walk, the nested-manifest event of
  R11 and R21, and the volume top of R27.
- `crates/fileset/src/compare.rs`, `crates/fileset/src/model.rs` and
  `crates/fileset/src/report.rs`: the tiers, the entry and the lines.
- `crates/fileset/src/platform/unix.rs` and
  `crates/fileset/src/platform/windows.rs`: the built-in excludes.

### How we know it works

The first design asked for these tests, and left their detail to the
builder: unit tests of the comparator (each tier, `--ignore` and
`--require`, the exemptions for the root, the store and unreadable
files) and of the line formats with escaped paths; integration tests on
temporary directories that record, change (content, mode, mtime, rename,
delete, add, a symlink pointed elsewhere) and check, with exact lines and
exit codes, run against every store through the trait; two `check` runs
on an unchanged tree with identical output; a second `update` that does
not hash again, and `--rehash` that does; `--manifest` outside the tree;
`--fail-on-warnings`; the nested-manifest warning; and the schema
migration path. Tests of mount points and device nodes need privileges and
may be ignored by default.

The tests are in `crates/fileset/tests/`: `engine.rs` (run for each
store; among them `init_refuses_existing_manifest`,
`init_refuses_nested_manifest`, `init_refuses_enclosing_manifest`,
`init_rejects_wrong_store_flag`, `update_warns_on_nested_manifest` and
the built-in exclude and `-v` tests), `cli.rs`, `list.rs` and
`store_suite.rs`, and in the unit tests beside the code. `tools/ci.sh check`
runs them all.

### When to revisit

- A user needs nested filesets, or `init` on a large tree fails late on a
  nested manifest often enough to justify the scan beforehand.
- A file system with coarse timestamps becomes a common target.
- btrfs subvolumes turn out to be common in checked trees.
- A check has to run on a tree that changes while it runs (parked 16).
- [#311](https://github.com/irsync-dev/irsync/issues/311) decides what fileset may share with irsync.

## References

- [#29](https://github.com/irsync-dev/irsync/issues/29): the request for `fileset list`.
- [#30](https://github.com/irsync-dev/irsync/issues/30): the request for one line per entry with `-v`.
- [#311](https://github.com/irsync-dev/irsync/issues/311): keeping fileset independent of irsync.
- [#40](https://github.com/irsync-dev/irsync/pull/40), [#44](https://github.com/irsync-dev/irsync/pull/44), [#46](https://github.com/irsync-dev/irsync/pull/46): `-v`, `list`, and the shared matcher.
- [#171](https://github.com/irsync-dev/irsync/pull/171): a manifest that came with the tree is not trusted. It is part
  of [#126](https://github.com/irsync-dev/irsync/issues/126), the threat model.
- [#546](https://github.com/irsync-dev/irsync/issues/546), [#555](https://github.com/irsync-dev/irsync/pull/555): the `fileset man` command.
- [#267](https://github.com/irsync-dev/irsync/pull/267): the Windows rulings R50 and R51.
- [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md): the walk, the hashing and the stores.
- [ADR-0018](ADR-0018-filegen-seeded-workload-model.md): filegen, which makes the trees fileset records in tests.
- [ADR-0020](ADR-0020-stress-harness.md): the stress harness that judges a sync by manifests.
- [ADR-0032](ADR-0032-man-pages.md): the man pages.
- [ADR-0036](ADR-0036-test-tools-on-windows-and-cross-platform.md): fileset on Windows and across platforms.
- `book/src/fileset/reference.md`: commands, options, output and exit
  codes as they are today.
- `book/src/fileset/how-it-works.md`: what fileset cannot catch.
