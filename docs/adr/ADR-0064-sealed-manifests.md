# ADR-0064: Seal every fileset manifest, and warn when a seal is broken

- **Status:** Accepted
- **Date:** 2026-12-21
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:fileset`
- **Issues:** [#537](https://github.com/irsync-dev/irsync/issues/537), with its parts [#511](https://github.com/irsync-dev/irsync/issues/511) (redb) and [#515](https://github.com/irsync-dev/irsync/issues/515) (SQLite)
- **Pull requests:** [#1022](https://github.com/irsync-dev/irsync/pull/1022) (redb), [#1027](https://github.com/irsync-dev/irsync/pull/1027) (SQLite)
- **Supersedes:** none

## Summary

fileset seals every manifest it writes: a 64-byte trailer at the end of
the file holds a BLAKE3 digest of every byte before it
([redblue](https://github.com/lambdanature/redblue)). `--no-seal` on
`init` and `update` turns that off. `check`, `list` and `update`
check the seal before they read. A seal that does not match, or a
manifest without one, is a warning and the run goes on. With
`--require-seal` it is an error instead, and nothing is read.

## Context

`fileset check` and `fileset list` open the manifest read-only. Neither
redb nor SQLite checks the whole file on such an open, so a manifest that
rotted on disk is read and trusted. The guards fileset has today (a hash
of each entry's path, redb's integrity check, the digest of all entries
in the redb meta table) catch some damage, not all, and only on some
paths. ADR-0017 ("Damaged and crafted files") lists them.

redblue adds one check over the whole file, kept inside the file.
`redblue-redb` is a redb storage backend: redb never sees the trailer,
a writable open removes the seal before redb's first write, and a clean
close seals the file again. `redblue-sqlite` does the same as a SQLite
VFS.

### Requirements

- A manifest fileset writes is sealed, unless the user says not to.
- Damage found by the seal is reported, but does not stop the run,
  unless the user asks for that.
- An `update` never seals damage it did not report: it checks the old
  seal before it removes it.

### Out of scope

- Tampering. Anyone who can change the file can also write a matching
  seal. #250 stays open.
- fjall manifests. A fjall manifest is a directory of many files that
  fjall rewrites in the background; redblue seals single files.

## Options considered

### What a broken seal does

1. **Error, always.** Safe, but a manifest with one flipped bit in a page
   no lookup ever touches becomes useless, and the tree has to be indexed
   again from scratch to get a manifest back.
2. **Warning, error on request (chosen).** The maintainer's rule: a
   broken seal is a `WARN` line, counted like other warnings, so
   `--fail-on-warnings` fails on it too. `--require-seal` makes it an
   error before anything is read. The store's own checks still run, and
   still fail on damage they find.
3. **Silent.** Defeats the point.

### What a manifest without a seal does

A manifest has no seal when it was written with `--no-seal`, when the
run that wrote it was killed, or when it was cut short. The last two are
not normal. It gets the same treatment as a broken seal: a warning,
an error with `--require-seal`.

### The name of the strict flag

`check` already has `--paranoid`, which compares every recorded field.
Giving it a second meaning would tie two unrelated choices together, so
the flag is `--require-seal`, on `check`, `list` and `update`.

## Decision

1. **`init` and `update` seal.** A writable open goes through the
   redblue backend, which removes the seal before redb's first write and
   seals again when the database closes cleanly. A crash leaves the file
   unsealed, never with an out-of-date seal. If closing could not seal,
   the run ends with a note that says why.
2. **`--no-seal`** (`init`, `update`) leaves the manifest unsealed.
   On `update` of a sealed manifest the old seal is still checked first,
   then removed when the run ends.
3. **Every open of an existing manifest checks the seal first**, which
   reads the whole file once:
   - a matching seal: nothing to say;
   - a seal that does not match: `WARN <manifest>: the manifest is
     damaged: it changed after it was sealed`, and the run goes on;
   - no seal: `WARN <manifest> is not sealed, so damage to it cannot be
     found`, and the run goes on;
   - a trailer that is itself damaged, or from a newer redblue: an error.
     fileset cannot tell where the database ends, so it cannot read it.
4. **`--require-seal`** (`check`, `list`, `update`) turns each warning
   in 3 into an error, before anything is read or unsealed. On a fjall
   manifest it is an error too: fjall manifests cannot be sealed.
5. **`update` checks before it unseals.** A sealed manifest whose seal
   does not match is reported (or refused) before the seal comes off, so
   the new seal never hides damage nobody was told about.
6. **SQLite goes through the redblue VFS.** Every connection, the
   store's and its readers', opens through a VFS that `redblue-sqlite`
   registers. fileset checks the seal itself first (`redblue::verify`),
   so the VFS is told not to check again. WAL mode stays: the VFS removes
   the seal before the first write to the `-wal` file, and fileset folds
   the WAL back in and switches to `journal_mode=DELETE` before it closes,
   so the file can be sealed.
7. **No stock redb.** A sealed redb manifest no longer opens with plain
   redb for writing. irsync has no users yet, so old manifests need not
   keep working; an unsealed old one gets its seal on its next `update`.

## Consequences

### What gets better

- A manifest that rotted anywhere is noticed on the next run, also in
  pages no lookup reads.
- A copy of a manifest carries its own check: `redblue verify` or
  `b3sum` confirms it without fileset.

### What gets worse, or harder

- Every open of an existing manifest reads it once more, whole, and every
  write run hashes it once at the end. For a manifest of a million
  entries that is a few hundred megabytes at BLAKE3 speed.
- Tools that open the manifest with plain redb have to unseal it first
  (`redblue unseal`).

### Risks

- redblue is young (0.x). Its trailer format is versioned, and a newer
  one is refused rather than misread.

## Impact

- `crates/fileset`: the redb store opens through `redblue_redb`, the
  SQLite store through the `redblue-sqlite` VFS; the
  store layer reports what it found about the seal; `init`, `update`,
  `check` and `list` take the new flags.
- The book's fileset chapters describe the seal and the two flags.

## Implementation

- [#511](https://github.com/irsync-dev/irsync/issues/511): the redb store,
  the flags and the warnings.
- [#515](https://github.com/irsync-dev/irsync/issues/515): the SQLite
  store, with `redblue-sqlite` 0.2.2, the first that builds against the
  `libsqlite3-sys` rusqlite 0.44 uses.

### How we know it works

Tests flip a byte in a sealed manifest and expect the warning, and an
error with `--require-seal`; they cut the trailer off and expect the
not-sealed warning; they check that `init` and `update` leave a valid
seal, and `--no-seal` none.

### When to revisit

- When #250 lands, the per-entry checks of ADR-0017 may be worth
  dropping for the seal.

## References

- ADR-0016, ADR-0017: the manifest and its stores.
- [redblue](https://github.com/lambdanature/redblue) and its crates
  `redblue-redb` and `redblue-sqlite`.
