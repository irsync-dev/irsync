# ADR-0065: Remove the fjall manifest store

- **Status:** Accepted
- **Date:** 2026-12-21
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:fileset`
- **Issues:** [#1034](https://github.com/irsync-dev/irsync/issues/1034)
- **Pull requests:** [#1069](https://github.com/irsync-dev/irsync/pull/1069)
- **Supersedes:** the fjall parts of [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md)

## Summary

`fileset` keeps its manifest in SQLite (the default) or redb. The third
store, fjall, is removed: `--store fjall` goes, and a directory named by
`--manifest` is no longer taken for a manifest. Nobody uses fjall
manifests yet, so there is no migration.

## Context

ADR-0017 added fjall as the first store beside SQLite, and tuned it until
its lookups on a reopened manifest were as fast as SQLite's. Since then:

- **redb arrived** ([#192](https://github.com/irsync-dev/irsync/issues/192)) for a manifest that travels with its tree. fjall
  cannot do that: it has no read-only open, since opening always repairs
  and writes, so it fails on read-only media.
- **Manifests get a seal** ([#537](https://github.com/irsync-dev/irsync/issues/537)), so that one that rotted on disk is caught
  when `check` or `list` reads it. redb and SQLite have it; fjall, a
  directory of files, has none.
- **The stress harness turned it down** ([ADR-0020](ADR-0020-stress-harness.md)): it touches lock
  and journal files on open, so two manifests cannot be compared by
  their bytes.

Its speed gives no reason to keep it. ADR-0017's numbers for a million
entries, on 8 CPUs and ZFS:

| Store  | Lookup, µs per entry                 | Size on disk                         |
| ------ | ------------------------------------ | ------------------------------------ |
| redb   | about 2, written or reopened          | 102 MB                               |
| SQLite | 3.5 to 11 (slowest opened read-only)  | 115 MB                               |
| fjall  | 3.7 to 3.8 (71 before [#196](https://github.com/irsync-dev/irsync/pull/196))      | 245 MB, 104 MB with its journal folded in |

fjall was never timed against the others on `init` or `update`. Its
strength, heavy writing, matters little here: since only rows that differ
are written, a no-change `update` writes next to nothing.

It also brings in about 50 crates (fjall, lsm-tree, crossbeam-skiplist,
dashmap and others), and a third store means a third set of failure
modes that the shared store suite must cover.

## Decision

- Remove `crates/fileset/src/store/fjall.rs`, `Backend::Fjall`, the
  `fjall` value of `--store`, and fjall's cases in `locate`. A
  `--manifest` that names a directory is refused as "not a file", the
  error a FIFO or other non-file already got.
- `init` no longer refuses a tree that holds a `.fileset.fjall`
  directory: to `fileset` it is an ordinary directory now. `filegen`
  still leaves it alone, as it does every `.fileset*` name.
- The protobuf encoding of an entry, which redb borrows from the fjall
  store today, moves to a module of its own.
- Remove fjall from the tests, the lookup benchmark, the Windows
  reparse-point checks, the book, the man pages, `Cargo.toml` and
  `deny.toml`.
- No migration. A fjall manifest made by an older `fileset` must be made
  again with `init`.

## Considered

- **Keep it as an option.** Costs a store's worth of tests, docs and
  dependencies for no use: it is never the fastest, and it cannot do what
  the other two now do.
- **Give it a seal and a read-only open.** Would need work in fjall
  itself, for a store nobody needs.
- **Remove it later.** The longer it ships, the likelier someone keeps a
  manifest in it; today nobody does.

## Consequences

- Two stores remain: SQLite for the everyday manifest, redb for one that
  travels with its tree.
- The dependency tree loses about 50 crates.
- Every remaining store can be sealed and read on read-only media.
- ADR-0017 stays as the record of how fjall was tuned; its fjall parts
  no longer describe the code.

## Left to the builder

- Whether the lookup benchmark keeps its fjall-specific notes as history
  or drops them.
