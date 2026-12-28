# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Four groups, none ranked above the others:

- **rsync users with machines of their own.** They know rsync and want to
  sync between their laptop, home server and VPS, which sit behind NATs and
  firewalls.
- **People moving large trees over bad links.** Hotel wifi, mobile data,
  long-haul connections. They need a transfer to survive drops and pick up
  where it stopped.
- **People who need proof that a copy is exact.** Archives, backups, bitrot
  checks. They use `fileset` alongside irsync, or on its own to check copies
  made by rsync or rclone.
- **Admins.** They run the daemon on servers, grant client keys, and script
  syncs.

## Product Purpose

irsync is a one-way directory synchroniser in the mould of rsync, rebuilt
for today's networks. It runs on both ends of a transfer. It ships with
`fileset`, which checks that a copy is exact.

Success: a user installs it in one command, runs a sync that looks like the
rsync command they already know, and gets an exact copy, even across NATs
and dropped connections.

## Positioning

Three claims together, none leading:

1. **No open ports.** The other side is reached by its key, through NATs and
   firewalls, via iroh. No port forwarding, dynamic DNS or SSH tunnels. A
   relay helps the two sides connect and cannot read the data. By default the
   sync itself runs only over a direct path, or over a relay you run.
2. **Survives network changes and outages.** A sync session outlives any
   single connection. Running the same command again resumes it.
3. **Correctness first.** A completed `irsync -a --delete` of a source that
   is not changing leaves an exact copy, and the user can check it with
   `fileset`.

## Operating Context

- A terminal. irsync takes rsync's common flags, so its commands look like
  rsync's. Install is `curl … | sh`, or `install.ps1` in PowerShell on
  Windows; Homebrew, apt and dnf come from v0.1.0 on.
- `irsync pair` sets up the server over ssh; syncs connect over iroh.
- Three web surfaces, built from this repository: the landing page at
  irsync.org, the page with the apt and dnf commands at dist.irsync.org
  (`packaging/repo/`), and the book (mdbook) once per release channel (`/book/`,
  `/stable/`, `/beta/`, `/alpha/`; `/dev/`, the book as on `main`, is on
  dev.irsync.org only). See
  `book/src/contributing/website.md`.

## Capabilities and Constraints

- Linux, macOS and Windows, and syncs between them. On Windows: local NTFS,
  ReFS, exFAT and FAT32 only, and no ssh onboarding (`irsync pair`).
  Release zips and `install.ps1` from v0.1.0-beta.8 on; winget follows. A sync between Unix and Windows never carries
  owners or groups. No extended attributes, ACLs, `-X`, `-A` or `-z`. Both
  ends must run irsync: it is not a drop-in rsync replacement. The current
  list is `book/src/reference/limitations.md`.
- Release channels: stable, beta, alpha. There is no stable release yet;
  the first will be v0.1.0.
- The landing page shows the current versions from git at build time; it
  looks nothing up in the browser.

## Brand Commitments

- Name: `irsync`, always lower case. The companion tool is `fileset`; the
  project's other tool is `filegen`. Both are lower case too.
- Voice: short sentences, plain words, for people who use irsync and have
  not read the code. Flags and config keys are written as the user types
  them.
- MIT licence. Built by Michael Wildpaner. Connections powered by iroh,
  credited by name.

## The Other Tools

irsync.org has a page for each tool that people use outside the project:
`/fileset/` and `/filegen/` (ADR-0063). What each page may claim is set
here, under the same rules as irsync's: show the command, link every claim
to the book page that proves it, and make nothing up.

### fileset

- **Who it is for:** people who need proof that a copy is exact (the third
  group under Users). They check copies made by irsync, rsync, rclone or
  any other tool, backups, and data sets in storage for bitrot.
- **What it is:** `fileset` records a manifest of a tree (each file's
  checksum and metadata, in `.fileset.sqlite` at the top of the tree) and
  later checks a tree against it. It lists every difference and changes
  nothing.
- **It may claim:**
  - It finds lost, changed and added files and changed metadata, in a copy
    or in the same tree later (`book/fileset/introduction.md`,
    `book/fileset/how-it-works.md`).
  - It does not need irsync, and checks copies made by other tools
    (`book/fileset/verify-other-tools.md`).
  - It shares no code with irsync for what it records and checks, so a
    check does not repeat the copy's mistakes; the one shared part is the
    wildcard matcher of `fileset list` (`book/fileset/introduction.md`).
  - It finds bitrot (`book/fileset/bitrot.md`).
  - It is installed with irsync, by every install route irsync has, and on
    its own with `cargo install fileset`
    (`book/fileset/introduction.md#install`).
- **It must not claim:** that it repairs anything; that it catches what
  `book/fileset/how-it-works.md` says it cannot; speed figures or
  comparisons with other checkers (none have been measured for
  publication).

### filegen

- **Who it is for:** people who build filesystems, or programs that must
  handle real file trees: archivers, backup and transfer tools. They need a
  tree in a complex state that comes out the same on every run, and that
  changes over time the way real use changes it.
- **What it is:** `filegen` applies a sequence of filesystem operations
  (create, append, truncate, rename, symlinks, hard links, chmod, mtimes,
  holes, removing subtrees and more) to a directory tree, every choice and
  every byte drawn from a seed. It logs and times each step and can resume
  a run from its saved state. In this project it is the half of the stress
  loop that changes the tree.
- **It may claim:**
  - The same seed gives the same sequence of operations and the same bytes,
    on the same kind of system (Unix, or Windows with the same
    capabilities), with the same version of filegen
    (`book/contributing/filegen-internals.md`, "The seed" and
    "Platforms").
  - A run stopped and resumed from its state file ends as a run that never
    stopped, if nobody changed the tree in between ("Resume" there).
  - Every step is logged with its timing, so a run is also a performance
    trace of the filesystem under test (`book/contributing/filegen.md`).
  - Linux, macOS and Windows (NTFS, ReFS, FAT32, exFAT), with fewer
    operations on Windows ("On Windows" in `book/contributing/filegen.md`).
  - It is installed with `cargo install filegen`; it is not in the
    release archives or packages.
- **It must not claim:** that the same seed gives the same tree across
  filegen versions (older state files are refused for that reason), or
  between Unix and Windows; any user, benchmark or bug it found outside
  this project; that it models a particular real-world workload.
- Its documentation is in the contributor guide for now. The page links
  there, through the released book.

## How irsync Is Built

`/how-irsync-is-built/` tells people who trust irsync with their files how
it is made. The footer of every page links to it.

- **Voice:** the maintainer's own, in the first person. Only the maintainer
  changes what it says about their part of the work.
- **It may claim:** that AI agents do much of the work, under public rules
  (`AGENTS.md`); what a person decides; what every change must pass; how to
  check a copy with `fileset`.
- **It must say** what is weak: today one maintainer, no second person who
  reviews changes, and a young project. Update it when that changes.
- **It must not claim** that a person has read every change, or that tests
  prove irsync free of bugs.

## Evidence on Hand

- The book (`book/src/`): tutorial, how-tos, reference and explanation,
  including how correctness is verified
  (`book/src/explanation/correctness.md`) and the threat model.
- No evidence beyond that was confirmed. Do not invent benchmarks, user
  counts, testimonials or logos.

## Product Principles

1. **Beta honesty.** Until v0.1.0, every surface says plainly that irsync is
   beta: the command line and protocol may change, keep a backup, and what
   is not supported yet.
2. **Show the command.** A real, copyable command says more than a claim
   about it.
3. **Every claim links to its proof.** A promise on the landing page points
   to the book page that explains or verifies it.
4. **Familiar to rsync users.** Use rsync's words and flags where irsync
   shares them; say clearly where it differs.

## Accessibility & Inclusion

The site's own tests hold it to text contrast of at least 4.5:1, touch
targets of at least 44px, full keyboard use, and pages that work without
script (`site/tools/`).
