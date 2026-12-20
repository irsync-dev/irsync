# ADR-0032: Build the man pages from the book and ship them with every install

- **Status:** Accepted
- **Date:** 2026-11-16
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-man`, `irsync-cli`, `fileset`, `area:book`, `area:packaging`
- **Issues:** [#28](https://github.com/irsync-dev/irsync/issues/28), [#51](https://github.com/irsync-dev/irsync/issues/51), [#369](https://github.com/irsync-dev/irsync/issues/369), [#377](https://github.com/irsync-dev/irsync/issues/377), [#389](https://github.com/irsync-dev/irsync/issues/389), [#519](https://github.com/irsync-dev/irsync/issues/519), [#546](https://github.com/irsync-dev/irsync/issues/546), [#557](https://github.com/irsync-dev/irsync/issues/557), [#558](https://github.com/irsync-dev/irsync/issues/558), [#585](https://github.com/irsync-dev/irsync/issues/585)
- **Pull requests:** [#54](https://github.com/irsync-dev/irsync/pull/54), [#58](https://github.com/irsync-dev/irsync/pull/58), [#63](https://github.com/irsync-dev/irsync/pull/63), [#64](https://github.com/irsync-dev/irsync/pull/64), [#66](https://github.com/irsync-dev/irsync/pull/66), [#71](https://github.com/irsync-dev/irsync/pull/71), [#104](https://github.com/irsync-dev/irsync/pull/104), [#296](https://github.com/irsync-dev/irsync/pull/296), [#426](https://github.com/irsync-dev/irsync/pull/426), [#507](https://github.com/irsync-dev/irsync/pull/507), [#555](https://github.com/irsync-dev/irsync/pull/555), [#586](https://github.com/irsync-dev/irsync/pull/586)
- **Supersedes:** none

This ADR is written after the fact. Its source is the design for the man
pages, a specification of 2026-11-16 with an addendum of the same day
(`docs/superpowers/specs/2026-11-16-man-pages-design.md`, which no longer
exists), together with the issues and pull requests named above and the
code as it stands on 2026-12-10. It covers the three manual pages
`irsync(1)`, `fileset(1)` and `irsync.toml(5)`: how they are built from
the book, how each install method delivers them, the install script that
was written to carry them, and the later `irsync man` and `fileset man`
commands. Where later work changed a detail, the text says so, and says
what the code does today.

## Summary

The book's Markdown is the only source of the manual pages. pandoc turns
the reference chapters into `irsync(1)`, `fileset(1)` and
`irsync.toml(5)` at build time, so the pages cannot drift from the book
and always name the installed version. They travel in the Unix release
archives, and every Unix install method except `cargo install` puts them
where `man` looks. To get them through the install script, irsync
replaced dist's shell installer with one of its own. Since
[#555](https://github.com/irsync-dev/irsync/pull/555) the same pages also ship as HTML, the Windows build carries them
as text, and `irsync man` and `fileset man` show them on every platform.

## Context

[#51](https://github.com/irsync-dev/irsync/issues/51) states the problem. After an install, `man irsync` and
`man fileset` found nothing. The only reference was the website. That is
a poor fit for a tool that runs on servers and over bad links, which is
where a browser and a good connection are least likely. The online book
also describes the newest release, not the installed one, so someone on an
older version cannot tell which options apply. And rsync users reach for
`man` first.

The design found these facts in the project on 2026-11-16:

- dist 0.34.0 generated `.github/workflows/release.yml`, the shell
  installer and the Homebrew formula. Its shell installer moved only the
  binaries out of the tarball. Its formula installs leftover tarball files
  into `pkgshare` (`share/irsync/`), which `man` does not search.
  Neither has a hook.
- dist's custom local publish jobs are broken in 0.34.0 (the comment in
  `dist-workspace.toml` says how). Its `extra-artifacts` setting works:
  it runs a build command in the `build-global-artifacts` job and attaches
  the named files to the release. That job runs on Ubuntu after the
  per-target builds and has every tarball and its `.sha256` file in
  `target/distrib/`.
- A release is immutable once published. Every file must be attached by
  `release.yml` itself.
- `site/install.sh` picks a release tag, downloads `irsync-installer.sh`
  from that release, and runs it with the remaining arguments. That
  contract had to stay.
- The deb and rpm packages are built from the released Linux tarballs
  (then `packaging/build-packages.sh`, with `packaging/nfpm.yaml`).
- `man` on Linux (man-db) and on macOS derives a search path from
  `PATH`: for `X/bin` it looks in `X/share/man`. So pages in
  `~/.local/share/man/man1` are found when `~/.local/bin` is on `PATH`,
  with no `MANPATH` setup.
- No book chapter used `{{#include}}`.
- A trial `pandoc -s -f gfm -t man` of
  `book/src/reference/command-line.md` rendered correctly, tables
  included. `mandoc -T lint` reported only the missing date and a few
  skipped paragraph macros.

### Requirements

The goals of the design:

- Must: `man irsync`, `man fileset` and `man irsync.toml` work after a
  default install on Linux and macOS, through the install script,
  Homebrew, apt and dnf.
- Must: the book's Markdown is the single source. The pages cannot drift
  from it.
- Must: the installed pages name the installed version.
- Must: CI fails when the conversion fails or the pages render with
  warnings.
- Must: the install script can remove what it installed (`--uninstall`).

The design also named anti-goals, things an answer must not do:

- No hand-written or committed roff that can go stale against the book.
- No editing of `.github/workflows/release.yml` by hand. It is generated.
- No second network download in the install script just for the pages.
- No installer on a release that needs a matching version of
  `site/install.sh`. The script on the homepage must keep working with
  every release, old and new.

### Out of scope

Non-goals of the design:

- Man pages for `cargo install`. It can only install binaries. `TODO.md`
  records the follow-up: cargo-binstall packaging, and whether it can
  bring the pages.
- Pages for the contributor tools (`filegen`, `irsync-stress`,
  `irsync-netstress`).
- An uninstall for Homebrew, apt or dnf. Their package managers do that.
- Changing `site/install.sh`.

Held by other ADRs:

- How a release is built and published, and dist's place in it:
  [ADR-0027](ADR-0027-release-flow-and-branches.md).
- Attestation and signatures of the release files, the later signature
  check in `site/install.sh`, and the note that the tap's formula differs
  from the attested one:
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- The book's structure and style:
  [ADR-0026](ADR-0026-website-and-book.md).
- `irsync pair`, which installs a server with this same installer:
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- How the other developer tools are pinned and downloaded by hash:
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md). pandoc is not
  among them; its pin is decision 10 of this ADR.
- The shape of the command line that `irsync man` fits into:
  [ADR-0021](ADR-0021-command-grammar-and-operands.md).
- The Windows port as a whole:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

## Options considered

### Building the pages

One way was considered seriously: pandoc at build time from the book's
Markdown, as [#51](https://github.com/irsync-dev/irsync/issues/51) proposes.

- **Committed generated roff.** Rejected because it can go stale.
- **Pages embedded in the binaries.** Rejected because it puts roff files
  into the cargo build.

### Getting the pages through the install script

#### Option 1: Our own installer

Stop using dist's shell installer. Install the binaries and the pages from
one download of the tarball.

- **Good:** one download, no reliance on dist internals, and a place for
  `--uninstall`.
- **Bad:** a shell script the project owns and tests.

#### Option 2: Wrap dist's installer

Download the tarball, point dist's installer at it with
`IRSYNC_DOWNLOAD_URL=file://…`, then copy the pages out.

- **Good:** keeps dist's `PATH` and receipt logic.
- **Bad:** relies on an override meant for mirrors, fails with wget, and
  still duplicates the platform detection.

#### Option 3: Pages embedded in the binary, written out after install

Rejected for the same reason as embedding above.

Costs to build and to reverse were not recorded at the time for any of the
three.

### Homebrew

One sensible way was seen: add install lines to dist's formula before it
is pushed to the tap. Replacing dist's formula with a template of our own
was rejected as more to maintain for the same result.

### The manual on Windows ([#546](https://github.com/irsync-dev/irsync/issues/546), 2026-12)

- **The book is enough.** [#369](https://github.com/irsync-dev/irsync/issues/369) asked the question. Rejected: a
  Windows install would have no offline reference beyond `--help`.
- **Windows HTML Help (`.chm`, `hh.exe`).** Rejected: it is old
  technology, the tool that builds the files is no longer maintained, and
  Windows blocks `.chm` files that came from the internet.
- **A viewer built into irsync.** Rejected: use what Windows already has.
- **HTML in the browser, with text built into the binary as the
  fallback.** Chosen.

## Decision

### 1. Three pages, built from the book with pandoc (2026-11-16)

We will build the pages from the book's reference chapters at build time.
Nothing generated is committed.

| Page | Built from, on 2026-11-16 |
| --- | --- |
| `irsync.1` | `book/src/reference/command-line.md`, then `book/src/reference/management.md` |
| `fileset.1` | `book/src/fileset/reference.md` |
| `irsync.toml.5` | `book/src/reference/configuration.md` |

`irsync.toml(5)` was added at the maintainer's request. [#51](https://github.com/irsync-dev/irsync/issues/51) names
only the two command pages.

`tools/build-man.sh OUTDIR` builds the pages into `OUTDIR/man1/` and
`OUTDIR/man5/`. For each page:

- A small header in `packaging/man/` (`irsync.md`, `fileset.md`,
  `irsync.toml.md`) holds the man-only framing: the NAME line and SEE
  ALSO, which names the other pages and the book's URL. The SYNOPSIS,
  EXIT STATUS, ENVIRONMENT and FILES content already exists in the
  chapters and comes from there.
- The header and the chapters are joined and run through pandoc, from
  GitHub-flavoured Markdown to man format, with the Lua filter
  `packaging/man/filter.lua`.
- The title block comes from pandoc variables: name, section (1 or 5), the
  version from `packaging/dist/dist.toml` (footer `irsync X.Y.Z`), and
  the date of the commit being built (`git log -1 --format=%cs`). Two
  builds of one commit give the same page.

The filter:

- **Shifts headings.** For a page's first chapter the title is dropped,
  `##` becomes a top-level man section and `###` a subsection.
  `irsync.toml(5)` follows this rule; its header gives NAME and says
  where the file lives.
- **Treats `management.md` differently** (a call made while writing the
  design): its title becomes one section, MANAGEMENT COMMANDS, and its
  `##` headings (`host`, `export`, `grant`, ...) become subsections.
  The filter then moves ENVIRONMENT and EXIT STATUS (the chapters'
  "Exit codes") to the end of the page, before SEE ALSO, where man readers
  expect them. The book keeps its chapter order.
- **Rewrites links.** A link to an anchor in the same page keeps its text
  only. A link to another chapter keeps its text and is followed by the
  chapter's URL under `https://irsync.org/book/`. An absolute URL is left
  as pandoc renders it. Where `irsync(1)` links to the configuration
  chapter, the filter writes `irsync.toml(5)` instead of a URL, and the
  other way round.
- **Refuses mdbook directives.** The build fails on `{{#include}}` or any
  other `{{#…}}`, with a message that the filter must learn to expand
  it. None existed; this keeps a future one from shipping as literal text.
  The design gave this check to the filter. As built, from [#54](https://github.com/irsync-dev/irsync/pull/54) on, the
  build program does it: it reads every header and chapter before pandoc
  runs (today `check_directives` in `tools/build-man.py`).

fileset's chapter opened with a paragraph about where the crate lives and
a `cargo install` block. Those lines are wrong in a man page. They moved
out of the reference chapter (the fileset introduction covers installing)
instead of teaching the filter to cut them.

### 2. The pages travel in the tarball (2026-11-16)

`packaging/dist/build.sh` calls `tools/build-man.sh` and places the
result under `packaging/dist/man/`. dist includes that directory, so each
tarball holds `man/man1/irsync.1`, `man/man1/fileset.1` and
`man/man5/irsync.toml.5` next to the binaries. pandoc is added to the
release runners through `[dist.dependencies.apt]` and
`[dist.dependencies.homebrew]` in `dist-workspace.toml`.

### 3. Our own installer replaces dist's (2026-11-16)

We will take option 1, in this form, decided by the maintainer:
`site/install.sh` does not change. The second stage,
`irsync-installer.sh`, is generated by the project instead of by dist and
attached to each release under the same name. The homepage script
therefore stays compatible with any release version.

`packaging/installer/irsync-installer.sh.in` is a POSIX `sh` template.
`packaging/installer/build-installer.sh` fills in the version, the
release download URL and the three tarballs' SHA-256 checksums (from
`target/distrib/*.sha256`). dist runs it as an `extra-artifacts` build
and attaches the result. `shell` left dist's `installers`; `homebrew`
stays.

Facts about that job, checked in dist 0.34.0's source:

- dist fails when the output file of an extra-artifacts build is missing.
  The design first said dist ignores a non-zero exit. A real run showed
  otherwise: dist 0.34.0 reported "failed to exec build" and stopped. The
  text was corrected the same day. Either way, the generator writes
  `irsync-installer.sh` as its last step and leaves no file behind on
  error, so a release never carries a broken installer.
- The job installs none of `[dist.dependencies]`. The generator may use
  only what a plain Ubuntu 22.04 runner has. It does not need pandoc.
- The existing attestation step covers the file, like every other
  artifact.

What the generated script does:

- Takes `--uninstall` and `--help`. Anything else is an error. That was
  the design. As built the same day in [#54](https://github.com/irsync-dev/irsync/pull/54), the script also accepts
  and ignores `--no-modify-path`, `--quiet` and `--verbose` (and
  `-q`, `-v`, `-h`), which dist's installer took, and stops when one
  of dist's install directory variables is set
  (`IRSYNC_INSTALL_DIR`, `CARGO_DIST_FORCE_INSTALL_DIR`,
  `IRSYNC_UNMANAGED_INSTALL`). `--from DIR` came later
  ([#71](https://github.com/irsync-dev/irsync/pull/71)). Any other argument prints the usage and exits with 2.
- Picks one of three tarballs: `aarch64-apple-darwin`,
  `aarch64-unknown-linux-musl`, `x86_64-unknown-linux-musl`. Any other
  platform stops with a message that names the supported platforms and the
  releases page.
- Downloads the tarball once, HTTPS only, with curl or wget under the same
  rules as `site/install.sh` (including the BusyBox wget refusal).
- Checks the SHA-256 against the value written into the script, with
  `sha256sum` or `shasum -a 256`. A mismatch or a missing tool stops the
  install.
- Installs `irsync` and `fileset` to `~/.local/bin`, `man/man1/*.1` to
  `~/.local/share/man/man1` and `man/man5/*.5` to
  `~/.local/share/man/man5`. Each file is copied to a temporary name in
  the target directory and renamed into place, so a running `irsync` is
  replaced safely.
- **Never edits shell startup files.** If `~/.local/bin` is not on
  `PATH`, it prints the line to add. This was a call made in the design:
  dist's installer edited the files unless `IRSYNC_NO_MODIFY_PATH=1`;
  printing is simpler and never surprises. The variable is accepted and
  ignored.
- **Writes no receipt file.** An old
  `~/.config/irsync/irsync-receipt.json` from dist's installer is left
  alone on install.
- Does all its work in a `main` function called on the last line, as
  `site/install.sh` does, so a download cut short runs nothing.

`--uninstall` removes the two programs and the three pages. It downloads
nothing, leaves the config and state directories alone and says where they
are. Missing files are not an error. Through the homepage it is
`curl … https://irsync.org/install.sh | sh -s -- --uninstall`. A channel
flag must come first, and until v0.1.0 there is no stable release, so the
docs show `sh -s -- --beta --uninstall`.

**Leftovers of dist's installer.** dist's installer, used by every release
up to 0.1.0-beta.3, also wrote `~/.config/irsync/env.sh` and `env.fish`,
a line sourcing `env.sh` in the shell startup files, and
`~/.config/fish/conf.d/irsync.env.fish`. The new installer left all of
these alone, on install and on uninstall (a call made in the design: we
never edit startup files, and only beta users have them). As first built,
`--uninstall` removed an old receipt file and, when it found `env.sh`,
printed a note to remove the sourcing lines before deleting the config
directory; `book/src/how-to/clean-up.md` said the same. [#296](https://github.com/irsync-dev/irsync/pull/296)
(2026-11-25) removed both the receipt removal and the note, from the
script and from the book, because nobody runs those betas any more.

### 4. Homebrew: two lines added to dist's formula (2026-11-16)

`.github/workflows/publish-homebrew.yml` runs a small script on the
downloaded formula before committing it to the tap. It inserts
`man1.install Dir["man/man1/*.1"]` and
`man5.install Dir["man/man5/*.5"]` ahead of the line that computes
`leftover_contents`, so the pages leave the directory before the
leftovers go to `pkgshare`. The script fails if the anchor line is
missing or appears more than once, so a dist upgrade that reshapes the
formula is caught instead of silently shipping no pages. The workflow
needed a second checkout, of irsync at the tag, to get the script; it runs
the script before the tap token is checked out.

Since [#558](https://github.com/irsync-dev/irsync/issues/558) (2026-12-14) the script inserts a third line,
`doc.install Dir["doc/*.html"]`, which puts the HTML copies in
`share/doc/irsync`, where `irsync man --html` looks.

Since [#367](https://github.com/irsync-dev/irsync/issues/367) (2026-12-20) it inserts two more, which install
tab completion for `irsync` and `fileset`
([ADR-0054](ADR-0054-shell-path-and-completion.md)).

The tap's formula then differs by those lines (five since #367) from the attested
`irsync.rb` on the release. The design asked for this to be recorded with
the supply-chain decisions; see
[ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).

### 5. deb and rpm (2026-11-16)

`packaging/nfpm.yaml` gained `/usr/share/man/man1/irsync.1.gz`,
`/usr/share/man/man1/fileset.1.gz` and
`/usr/share/man/man5/irsync.toml.5.gz`, mode 0644. The package build
takes the pages from the released tarball and compresses them with
`gzip -9n`, so the result is reproducible.

### 6. Checks (2026-11-16)

- `tools/ci.sh check` builds the pages and fails on any pandoc warning
  (`--fail-if-warnings`) and on any `mandoc -T lint` message at warning
  level or above. It runs for every code change on Linux and macOS.
- CI's "docs only" shortcut must not skip it when a source chapter, the
  headers or the script change. Those paths count as code in
  `.github/scripts/code-changed.sh`. That script covers pull requests
  only, and `ci.yml`'s push trigger ignores `book/**`; the push trigger
  was left as it is, because `main` only takes pull requests.
- `tools/dev-setup.sh` checks for pandoc and mandoc and says how to
  install them.
- `tools/ci.sh release-build` checks that the built tarball holds all
  three pages.

### 7. Addendum of 2026-11-16: after the first build of the pages

The maintainer read the built pages, and a review of them from a user's
point of view, and decided the following. They extend the design above.
Where text was missing, it went into the book's chapters when it helps the
book too, otherwise into the per-page header.

Installer:

- `--no-modify-path` is accepted and ignored, like
  `IRSYNC_NO_MODIFY_PATH`. dist's installer took it, and scripts may pass
  it.
- A shell running under Rosetta on an Apple Silicon Mac reports
  `x86_64`. The installer detects that (`sysctl -n
  sysctl.proc_translated` prints 1) and installs the
  `aarch64-apple-darwin` build. An Intel Mac is still refused.

The pages, by the addendum's numbers:

1. **Less reliance on the website.** `irsync(1)` also includes
   `book/src/reference/remote-addresses.md`,
   `book/src/reference/files-and-state.md` (as FILES) and
   `book/src/reference/limitations.md` (with its list of rsync options
   irsync does not have). Links among the chapters of one page become
   references to that page's sections. fileset's READ-ONLY MEDIA section
   and its opening paragraph say what they need to in words; URLs remain
   only as further reading.
2. **Options as tagged lists.** Tables of options, commands and
   configuration keys become the usual man layout: the term on its own
   line, the text indented below, so they reflow with the terminal. Small
   lookup tables whose rows fit on one line at 80 columns stay tables.
3. **No book phrasing.** No "the next table", "the page linked below",
   "see below". A reference to a section of the same page names the
   section.
4. **Line length.** No line of running text or synopsis is longer than 80
   columns at an 80-column terminal. Literal examples that cannot be
   shortened (a 64-digit hash) are exempt.
5. **`irsync(1)` DESCRIPTION** says what irsync is, that it runs on both
   ends, that the remote side runs a daemon, and introduces the terms the
   page uses: iroh, EndpointId, relay, export, grant, immediate grant.
6. **`irsync(1)` EXAMPLES:** a push, a pull, a listing, and a first sync
   over ssh.
7. **OPERANDS** gives the basic rules first; the ssh setup and its
   fallback follow under their own heading.
8. **`-h, --help`** moves out of the rsync-compatible table: in rsync
   `-h` is `--human-readable`. (Checked: `irsync -h` prints help.)
9. **FILES** in `irsync(1)`, from `files-and-state.md`.
10. **The rsync options irsync lacks**, from `limitations.md`.
11. **SYNOPSIS** uses the normal synopsis layout in all three pages.
    `fileset(1)` and `irsync.toml(5)` get a SYNOPSIS section.
12. **fileset terms.** The page says what a manifest is for and that fjall
    is a storage backend.
13. **Placeholders** are written the same way in all pages: `PATH`, `N`,
    not `<PATH>`, `<N>`.
14. **`irsync.toml(5)`:** every table of keys is laid out the same way,
    the `[daemon]` keys come in the order of the sample file, and the page
    has a FILES section.

All of this shipped in [#54](https://github.com/irsync-dev/irsync/pull/54), merged 2026-11-16.

### 8. The same page from any pandoc (2026-11-16 and 2026-11-17)

The design left the pandoc version to the builder, "as long as CI and the
release build agree closely enough". They did not.

The release gate for 0.1.0-beta.4 failed on the arm64 Linux runner. Its
pandoc (3.1.3, from Ubuntu 24.04) writes inline code in a font `V` and
code blocks with a font `C`. mandoc and groff know neither, so the man
page tests failed there. Nothing was published. Pull request CI had not
caught it: the man page tests ran only on runners with a newer pandoc.

[#58](https://github.com/irsync-dev/irsync/pull/58) fixed it. Every page now runs through
`packaging/man/normalize.awk`, which turns the old form into what newer
pandoc writes (`CR`/`CB` fonts, `.EX`/`.EE` code blocks) and drops the
comment that names the pandoc version. The `release-build` job, which
runs on both Linux runners for every pull request, now checks the pages in
the tarball with mandoc and groff.

A second difference showed in the released pages. pandoc before 3.1.11
leaves hyphens as they are; newer pandoc writes `\-`. So the arm64 pages
of 0.1.0-beta.4 had plain hyphens in flags such as `--delete`. groff
treats a plain `-` as a typographic hyphen, which on some systems does
not match when searched for or pasted into a shell. [#66](https://github.com/irsync-dev/irsync/pull/66) makes
`normalize.awk` write every hyphen in text and in section titles as
`\-`. Checked against the released pages: run on the arm64 pages of
0.1.0-beta.4, the result has the same words as the x86_64 pages for
`irsync(1)` and `fileset(1)`; only line wrapping and the spelling of
special characters (`\[aq]` or `\(aq`) differ. Run on the x86_64 pages,
it changes nothing.

### 9. Smaller follow-ups (2026-11-16 to 2026-11-30)

- [#63](https://github.com/irsync-dev/irsync/pull/63): better `PATH` advice from the installer. The design had left
  open how the installer detects the user's shell. It takes it from
  `SHELL`, the login shell; the parent process is no better a guess,
  because it is the `sh` of the install script. On Linux the first advice
  is to log in again, because most systems add `~/.local/bin` at login
  once it exists. The line to add is the fallback, per shell (zsh, bash,
  sh and its kin, fish, csh and tcsh).
- [#64](https://github.com/irsync-dev/irsync/pull/64): pandoc and mandoc became required in `tools/dev-setup.sh`.
  They were listed as optional, so a machine could pass the setup check
  and then fail the first step of `tools/ci.sh check`.
- [#104](https://github.com/irsync-dev/irsync/pull/104): each page ends with AUTHORS and LICENSE sections after SEE
  ALSO, and the installer's closing line names all three pages.
- [#426](https://github.com/irsync-dev/irsync/pull/426): `tools/build-man` moved from shell to Python under uv
  (`tools/build-man.py`, with `tools/build-man.sh` as its stand-in). The
  old and the new program wrote identical pages. The pages and their
  chapters are now data (`PAGES` in `tools/build-man.py`).

### 10. The manual on Windows, `irsync man`, and HTML copies (2026-12-09)

> **Changed by [ADR-0051](ADR-0051-ship-the-book-offline.md):** the three
> HTML pages are now built by mdbook, as part of the whole book, which every
> release ships in `doc/book/`. `--html` opens `doc/book/man/PAGE.html`,
> and `irsync pair` sends no HTML. The rest of this section stands.

Windows has no `man`, so a Windows install had no offline reference
beyond `--help`. [#546](https://github.com/irsync-dev/irsync/issues/546), a follow-up of [#369](https://github.com/irsync-dev/irsync/issues/369), set the following,
and [#555](https://github.com/irsync-dev/irsync/pull/555) built it.

- **One command, four spellings.** `irsync man`, `irsync --man`,
  `irsync help --man` and `irsync help --full` do the same. They show
  `irsync(1)` by default; a page name (`irsync`, `irsync.toml`,
  `fileset`) picks another. `fileset` has the same and shows
  `fileset(1)` by default.
- **HTML copies in every release.** Every archive gets `doc/` with
  `irsync.1.html`, `fileset.1.html` and `irsync.toml.5.html`. The
  installers put them in `~/.local/share/doc/irsync` on Unix and
  `%LOCALAPPDATA%\Programs\irsync\doc` on Windows, the deb and rpm
  packages in `/usr/share/doc/irsync`. `--uninstall` removes them. The
  program finds the files relative to its own executable; no installer
  records a path.
- **Unix:** the command runs the system `man`. `--html` opens the HTML
  copy with `xdg-open` or `open`.
- **Windows:** with a desktop, the command opens the HTML page in the
  default browser. Over SSH, when the output is not a terminal, or when
  the HTML is missing or cannot be opened, it prints the page as plain
  text, through `more` on a terminal. The text is built into the binary,
  so it works even when the HTML files are missing.
- **Exactly the man pages.** The HTML and the text come from the same
  source, headers and filter as the man pages:
  `tools/build-man.sh --format html|text --platform unix|windows`. The
  man pages came out byte for byte as before. In the HTML, links go to the
  released online book; in the text the link goes and its words stay.
- **As Windows-specific as it needs to be.** A chapter can mark text for
  one platform. The issue proposed `::: windows` blocks; the code uses
  `<div class="windows">` and `<div class="unix">`, and the filter keeps
  the blocks of the platform being built. This also serves [#377](https://github.com/irsync-dev/irsync/issues/377).
- **Text pages checked in, pandoc pinned.** The Windows text pages are
  generated and checked in (`crates/irsync-man/pages/`), so building
  irsync needs no pandoc. A test fails when they are out of date with the
  book. pandoc versions wrap plain text differently, so that test runs
  only under the version in `crates/irsync-man/pages/pandoc-version`
  (3.14), which Linux CI installs from pandoc's release page by hash;
  elsewhere it skipped. The text pages carry no version and no date, so they
  change only when the book does.
- **Stale text pages are caught before the commit** (2026-12-10,
  [#586](https://github.com/irsync-dev/irsync/pull/586), for [#585](https://github.com/irsync-dev/irsync/issues/585)). The skip let a book change reach a pull
  request with stale pages, which only CI then refused. Three things close
  that: `tools/dev-setup.sh` installs the pinned pandoc on Linux and macOS
  (see [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md));
  `.githooks/pre-commit` runs `tools/build-man.sh --format text --platform
  windows --check` on the staged files when a commit touches a source of
  the pages, and refuses a commit whose pages are stale or that it cannot
  check for want of that pandoc; and `tools/ci.sh check` requires the test
  on a developer's Linux or macOS machine instead of skipping it. A plain
  text build uses the pinned pandoc when it is installed, whatever `PATH`
  has first.
- **Release builds make the HTML with pandoc**, so the Windows release
  runners install it too (`[dist.dependencies.chocolatey]`).

This partly reverses a choice of 2026-11-16. Then, embedding the pages in
the binaries was rejected because it puts roff into the cargo build. The
rule that nothing generated is committed also gave way in one place. What
is embedded now is plain text, on Windows only, and a test holds the
checked-in copy to the book. On Unix the binary carries no page:
`Page::text` in `crates/irsync-man/src/lib.rs` returns `None` there.

The code lives in a new crate, `irsync-man`, which depends on no other
irsync crate, so `fileset` can use it and stay apart from irsync.

## Consequences

### What gets better

- The reference is offline and matches the installed version, on every
  install method but `cargo install`: as man pages on Unix, as HTML and
  built-in text on Windows.
- A change to a reference chapter changes the book and the pages at once.
  CI fails if the chapter no longer converts cleanly.
- The install script needs one download, never edits startup files, and
  can undo itself with `--uninstall`.
- The manual is reached the same way on every platform: `irsync man`.

### What gets worse, or harder

- The project owns and tests a shell installer (and, since [#507](https://github.com/irsync-dev/irsync/pull/507), a
  PowerShell one) instead of taking dist's.
- The reference chapters now serve two readers. They must read well as a
  book page and as a man page: no "see below", no links a man page cannot
  follow, tables the filter can turn into lists.
- pandoc and mandoc are required to build and to run `tools/ci.sh check`.
- A Markdown-only change to a source chapter runs the full CI.
- The list of source chapters is kept in three places that must agree:
  `PAGES` in `tools/build-man.py`, `packaging/man/filter.lua` and
  `MAN_INPUTS` in `.github/scripts/code-changed.py`.
- The Windows text pages must be rebuilt, with the pinned pandoc, whenever
  a source chapter changes. Without that pandoc, the pre-commit hook
  refuses such a commit and `tools/ci.sh check` fails, until
  `tools/dev-setup.sh` has run.

### Risks

- **A dist upgrade reshapes the Homebrew formula.** The formula script
  fails on a missing or repeated anchor line instead of pushing a formula
  without pages.
- **pandoc versions differ between runners.** This happened twice in the
  first day (decision 8). `normalize.awk` and the mandoc and groff checks
  in `release-build` on both Linux runners guard against it. One known
  difference remains: in `irsync.toml(5)`, new pandoc colours the TOML
  code blocks with bold and italic, and old pandoc does not ([#66](https://github.com/irsync-dev/irsync/pull/66)).
- **The tap's formula is not the attested file.** It differs by the two
  install lines; see
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).

### Open points

- `cargo install` installs no man pages. `TODO.md` holds the
  cargo-binstall follow-up.
- On an upgrade where the man directory is not writable, the old pages
  stay, and the warning does not say they are out of date (known gap of
  [#54](https://github.com/irsync-dev/irsync/pull/54)).
- Release notes no longer carry dist's install-script line (known gap of
  [#54](https://github.com/irsync-dev/irsync/pull/54)).
- [#54](https://github.com/irsync-dev/irsync/pull/54) added steps to the release rehearsal that had not been run when
  it merged: a real `brew install` of the edited formula, and an install
  in a Rosetta shell. Whether they have been run since is not recorded in
  the sources.
- [#557](https://github.com/irsync-dev/irsync/issues/557) made `irsync pair` send the HTML copies too, all three or
  none, from the release or from where this machine's `irsync man --html`
  finds them.
- [#558](https://github.com/irsync-dev/irsync/issues/558) taught the formula script to install the HTML copies;
  the release rehearsal's `brew install` checks them, but none had run
  it when it merged.
- [#519](https://github.com/irsync-dev/irsync/issues/519) (open): how subcommands behave with no arguments; [#546](https://github.com/irsync-dev/irsync/issues/546)
  asked that `man` fit in with it.
- [#555](https://github.com/irsync-dev/irsync/pull/555) did not try `irsync man` opening a real browser, and left the
  Unix installer, tarball, deb/rpm and mandoc tests to CI.

## Impact

- **Users:** `man irsync`, `man fileset` and `man irsync.toml` work
  after an install with the install script, Homebrew, apt or dnf. New
  commands `irsync man` and `fileset man` (also `--man`, `help --man`,
  `help --full`), with `--html`. The install script takes `--uninstall`
  and `--from DIR`, no longer edits shell startup files, and writes no
  receipt. It accepts and ignores `--no-modify-path`, `--quiet`,
  `--verbose` and `IRSYNC_NO_MODIFY_PATH`, and refuses dist's install
  directory variables (`IRSYNC_INSTALL_DIR`,
  `CARGO_DIST_FORCE_INSTALL_DIR`, `IRSYNC_UNMANAGED_INSTALL`), because
  it always installs under `~/.local`.
- **Wire protocol:** none.
- **Stored state:** none. The installer writes no receipt and leaves
  config and state alone.
- **Security:** the installer checks the tarball's SHA-256 against a value
  written into the script, downloads over HTTPS only, and changes nothing
  under the home directory until the check has passed. The formula script
  runs before the tap token is on disk.
- **Platforms:** man pages on Linux and macOS. The FreeBSD tarball,
  which is built by hand and is not a release target
  ([ADR-0027](ADR-0027-release-flow-and-branches.md)), carries the same
  three pages and their HTML copies; the install script does not serve
  FreeBSD, so the pages are placed by hand there. On Windows the
  archive's `man/` is empty; the HTML copies and the built-in text
  stand in.
- **Dependencies:** pandoc and mandoc as build and test tools (groff in
  `release-build`). The new crate `irsync-man` depends only on `clap`.
- **Performance:** none.
- **Documentation:** the reference chapters were edited so the pages stand
  on their own (a description, examples, the Operands order, the `-h`
  row, a `-P` correction in the limitations). README, the book's install
  sections, `book/src/how-to/clean-up.md`,
  `book/src/contributing/releasing.md`,
  `book/src/contributing/setup.md`, `book/src/contributing/website.md`
  and `AGENTS.md` describe the pages and the tools.

## Implementation

Where each part is today:

- The build: `tools/build-man.py` (run as `tools/build-man.sh`), with
  `packaging/man/filter.lua`, `packaging/man/normalize.awk` and the
  headers `packaging/man/irsync.md`, `packaging/man/fileset.md` and
  `packaging/man/irsync.toml.md`.
- The archives: `packaging/dist/build.py` and the `include` line in
  `dist-workspace.toml`.
- The FreeBSD tarball: `packaging/tarball.py`, run by
  `tools/ci.sh freebsd-build`; its `PAGES` list names the pages it must
  hold.
- The installer: `packaging/installer/irsync-installer.sh.in`,
  `packaging/installer/irsync-installer.ps1.in` and
  `packaging/installer/build-installer.py`.
- Homebrew: `.github/scripts/formula-man-pages.py`, run by
  `.github/workflows/publish-homebrew.yml`.
- deb and rpm: `packaging/nfpm.yaml` and `packaging/build-packages.py`.
- The commands: `crates/irsync-man/src/lib.rs`, used by
  `crates/irsync-cli` and `crates/fileset`.

What differs today from the design of 2026-11-16:

- `irsync(1)` is built from five chapters: `command-line.md`,
  `management.md`, `remote-addresses.md`, `files-and-state.md` and
  `limitations.md`. The filter moves ENVIRONMENT, FILES, EXIT STATUS and
  LIMITATIONS to the end, in that order.
- The scripts are Python under uv, with `.sh` and `.cmd` stand-ins. So
  the installer generator now needs uv, which a plain runner lacks:
  `.github/scripts/release-yml.py` adds the uv step to the
  `build-global-artifacts` job ([#389](https://github.com/irsync-dev/irsync/issues/389)).
- The date may also come from `IRSYNC_MAN_DATE=YYYY-MM-DD`, for tests and
  for builds outside a git checkout.
- The installer also takes `--from DIR`, which installs from an unpacked
  release directory without a download; `irsync pair` uses it
  ([#71](https://github.com/irsync-dev/irsync/pull/71), [#28](https://github.com/irsync-dev/irsync/issues/28);
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)). With
  `--from`, the pages are placed only if all three are there.
- Since [#71](https://github.com/irsync-dev/irsync/pull/71) the installer gives `PATH` advice only after asking the
  login shell whether it finds `irsync`, a check cut off after 5
  seconds. It also knows nushell.
- `--uninstall` no longer removes an old receipt or mentions `env.sh`
  ([#296](https://github.com/irsync-dev/irsync/pull/296)).
- [#546](https://github.com/irsync-dev/irsync/issues/546) said opening the HTML file is a platform call and belongs in
  `irsync-platform`. [#555](https://github.com/irsync-dev/irsync/pull/555) kept it in `irsync-man` instead. The
  reason is the one in the crate's own comment: `irsync-man` depends on
  no other irsync crate, so `fileset` can use it and stay apart from
  irsync. It only starts programs (`man`, `more.com`,
  `explorer.exe`, `xdg-open`, `open`) and chooses among them with
  `cfg(windows)`. It names no platform API, so the rule test
  (`crates/irsync/tests/platform_rule.rs`) passes.

### How we know it works

- `tools/tests/test_build_man.py` builds the pages and checks them with
  `mandoc -T lint -W warning` and with groff, and holds the page rules of
  the addendum (sections, order, line length).
  `tools/tests/test_build_man_formats.py` covers the HTML and text forms,
  the platform blocks, and that the checked-in Windows text is current.
- `packaging/tests/test_installer.py` and
  `packaging/tests/test_installer_ps1.py` run the installers against a
  local fake release with a temporary home directory.
  `packaging/tests/test_packaging.py` and
  `packaging/tests/test_tarball.py` cover the packages and archives.
- `.github/scripts/tests/test_workflow_policy.py` keeps the formula
  script ahead of the tap token checkout.
- `tools/ci.sh release-build` checks that each tarball holds the three
  pages and the HTML copies, that the pages are clean for mandoc and
  groff, and that dist's copy of the installer is ours.

### When to revisit

- A dist release that gives its installer or its formula a hook for extra
  files, or that changes the formula template.
- cargo-binstall packaging, which may bring the pages to cargo users.
- A book chapter that needs `{{#include}}`: the filter must learn to
  expand it first.
- A stable release: the docs can drop `--beta` from the uninstall line.

## References

- [#51](https://github.com/irsync-dev/irsync/issues/51): the request, with its acceptance criteria.
- [#54](https://github.com/irsync-dev/irsync/pull/54): the pages, the installer, Homebrew, deb and rpm, and the book
  edits.
- [#58](https://github.com/irsync-dev/irsync/pull/58), [#66](https://github.com/irsync-dev/irsync/pull/66): the same pages from old and new pandoc.
- [#63](https://github.com/irsync-dev/irsync/pull/63), [#64](https://github.com/irsync-dev/irsync/pull/64), [#104](https://github.com/irsync-dev/irsync/pull/104): `PATH` advice, required tools, AUTHORS
  and LICENSE.
- [#71](https://github.com/irsync-dev/irsync/pull/71), for [#28](https://github.com/irsync-dev/irsync/issues/28): the installer's `--from DIR` and the login-shell
  check.
- [#296](https://github.com/irsync-dev/irsync/pull/296): removal of the notes about dist's old installer.
- [#426](https://github.com/irsync-dev/irsync/pull/426): `build-man` in Python.
- [#507](https://github.com/irsync-dev/irsync/pull/507): the Windows zips and `install.ps1`.
- [#546](https://github.com/irsync-dev/irsync/issues/546), [#555](https://github.com/irsync-dev/irsync/pull/555): the manual on Windows, `irsync man`, HTML copies.
- [#585](https://github.com/irsync-dev/irsync/issues/585), [#586](https://github.com/irsync-dev/irsync/pull/586): the pre-commit hook for the text pages and the pinned
  pandoc in `tools/dev-setup.sh`.
- [#557](https://github.com/irsync-dev/irsync/issues/557), [#558](https://github.com/irsync-dev/irsync/issues/558): the HTML copies missing from `irsync pair` and
  from Homebrew.
- `book/src/contributing/setup.md`, `book/src/contributing/releasing.md`
  and `book/src/contributing/website.md`: how to build the pages, how a
  release carries them, and how to write chapters a man page can use.
