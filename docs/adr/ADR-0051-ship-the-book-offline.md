# ADR-0051: Ship the whole book, and the man pages inside it, with every release

- **Status:** Accepted
- **Date:** 2026-12-18
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:packaging`, `area:book`, `irsync-man`
- **Issues:** [#842](https://github.com/irsync-dev/irsync/issues/842), [#843](https://github.com/irsync-dev/irsync/issues/843)
- **Supersedes:** the HTML part of [ADR-0032](ADR-0032-man-pages.md) (decision on HTML copies, from [#555](https://github.com/irsync-dev/irsync/pull/555))

## Summary

Every release archive carries the whole book as mdbook builds it, in
`doc/book/`, readable from disk with `file:///`. The HTML copies of
`irsync(1)`, `fileset(1)` and `irsync.toml(5)` move into that book, as
pages of a "Manual pages" part, so they share the book's theme and its
design (`site/tokens.json`). pandoc stays for the roff pages and the
Windows text pages, and still does the man-page work (`packaging/man/filter.lua`)
for the HTML copies: it writes them as chapters that mdbook renders.

## Context

- Releases ship only the three man pages and their HTML copies
  (`doc/*.html`, built by `tools/build-man.py --format html`). The rest
  of the book (tutorial, how-to guides, explanation, fileset, contributing)
  is online only, and online it describes the newest release, not the
  installed one.
- The HTML copies use pandoc's default style and look nothing like the
  book or irsync.org ([#843](https://github.com/irsync-dev/irsync/issues/843)).
- mdbook's normal output works from `file:///`: its links are relative
  and end in `.html`, and search loads its index as a script
  (`searchindex-*.js`), not with `fetch`. A trial build of `book/` on
  2026-12-18: 82 files, 8.4 MB, sidebar, search and theme menu working.
- What `site/build.py` adds for the website does not work from disk:
  `pretty_urls.py` drops `.html` from links (Cloudflare serves them
  without), `irsync.css` loads the web fonts from `../../fonts/` (the
  site's folder, copied from npm), and `switcher.js` links the versions
  on irsync.org.
- `site/tools/label_book.py` already turns links into the source tree
  (`../../tools/dev-setup.sh`, about 300 in the contributing chapters)
  into GitHub links at the book's tag, and labels the book with its
  version. The offline book needs exactly that.
- The book's only diagrams (```d2 blocks) are in
  `contributing/build-pipeline.md` and `contributing/website.md`, so
  building the whole book needs mdbook-d2 and d2.
- The release builds (`packaging/dist/build.py`, run by dist on five
  runners: Linux musl x86_64 and arm64, macOS arm64, Windows x86_64 and
  arm64) have pandoc and uv today, nothing for the book. The Tier 3 builds
  (`freebsd.yml`, the Intel Mac in `prerelease-extra.yml`) and
  `tools/ci.sh release-build` run the same script.
- Browsers do not open a local `.html.gz`, so the pages ship
  uncompressed; the archives and packages compress them.

## Goals

- Every release, on every platform, ships the whole book of its own
  version, readable offline from a file manager or `irsync man --html`.
- The HTML man pages look like the book: same theme, colours, type,
  code blocks and tables.
- One source for each page: the book's Markdown, and `filter.lua` for
  what makes a chapter a man page.

## Non-goals

- Changing the roff pages or the Windows text pages.
- Web fonts offline: the book falls back to the system font stacks the
  tokens already name.
- A command that opens the book itself (such as `irsync man --book`);
  a possible follow-up.
- Putting the "Manual pages" part into the online book.

## Anti-goals

- A second Markdown-to-man converter next to `filter.lua`: the HTML and
  roff pages would start to disagree.
- An offline book whose links lead to the source tree on disk, to
  irsync.org's other versions, or that opens a print dialog.
- Hand-written lists of the book's ~80 files in the installers.

## Approaches

Asked and decided with the maintainer on 2026-12-18.

1. **pandoc for all HTML**, one page for the book and the man pages, with a
   stylesheet built from the tokens. No new tools on the release runners,
   but only the book's colours and type, not its look.
2. **mdbook for all HTML, pandoc for roff and text.** The HTML is the
   book's own. Costs mdbook, mdbook-d2 and d2 at release time; building the
   book once on Linux (decision 3) keeps them to one runner. **Chosen.**
3. **Drop pandoc altogether.** mdbook writes neither roff nor plain
   text, so this means a converter of our own. Not now.

For the book itself, one page (mdbook's `print.html` with its CSS and
scripts filled in, ~1.4 MB) against the whole book as a folder (~8 MB,
~80 files). **The folder was chosen**: it reads like the website, search
works, and mdbook's output needs no rework; the installers change once,
from file lists to a folder.

## Decision

### 1. What a release carries

`doc/` in each archive becomes:

```
doc/book/index.html          the book, as mdbook builds it
doc/book/...                 its pages, CSS, scripts and search index
doc/book/man/irsync.1.html   the man pages, in the book's "Manual pages" part
doc/book/man/fileset.1.html
doc/book/man/irsync.toml.5.html
```

The three `doc/*.html` files go. The whole book, contributing part
included. The book is the same on every platform, Unix and Windows text
side by side, as online. The man pages are the platform's own, as now
(`--platform windows` on Windows).

### 2. How it is built

A new script, `tools/build-book.py` (with `.sh` and `.cmd` stand-ins,
see AGENTS.md "Scripts"), builds `OUTDIR` for one platform:

1. A working copy of `book/` under `target/`, as `site/build.py` makes
   one; nothing under `book/` changes.
2. `label_book.py` labels it with the version and turns links into the
   source tree into GitHub links at the release's tag (the commit for an
   unreleased build).
3. `tools/build-man.py --format book` (new) writes the three man pages
   as chapters into `src/man/` of the copy; the script adds a
   "Manual pages" part to its `SUMMARY.md`. `filter.lua` does for this
   format what it does for HTML today, but links a book chapter
   relatively (`../reference/configuration.html#…`) and another man page
   by its chapter in `man/`.
4. `book.toml` of the copy drops what only the website needs:
   `switcher.js`, the edit link, `site-url`. Search stays.
5. `mdbook build`, then drop mdbook's own `fonts/` and the link to it
   (`strip_font_link.py`), and the 404 page.

The tokens come from `site/tools/gen_tokens.py`, as for the website.
mdbook, mdbook-d2 and d2 must be the versions pinned in `site.yml`;
`build-book.py` checks them as `site/build.py` does (share the code).

### 3. Built once, on Linux

The book is built once per release, on one Linux runner, and every
archive takes it from there; no other runner needs mdbook, mdbook-d2 or
d2. Only the man pages in it differ by platform, so that step builds two
trees: the Unix one, for the Linux, macOS and FreeBSD archives, and the
Windows one (maintainer's request for the Unix tree; the Windows tree there
too is the builder's call, so no Windows runner needs the tools).

- `release.yml`: `.github/scripts/release-yml.py`, which already
  rewrites dist's output, adds a `book` job that installs the pinned
  tools by hash (as `site.yml` does), runs `tools/build-book.sh` for
  both platforms and uploads them as an artifact.
  `build-local-artifacts` needs it and downloads the tree for its
  platform before dist runs `packaging/dist/build.py`.
- `packaging/dist/build.py` copies a given tree
  (`IRSYNC_BOOK_DIR`, say) into `packaging/dist/doc/book`, and checks
  it is for its platform and version. Without one, as in
  `tools/ci.sh release-build` on a development machine, which has the
  tools, it builds the tree itself.
- The Tier 3 builds (`freebsd.yml`, the Intel Mac in
  `prerelease-extra.yml`) and any other workflow that runs
  `packaging/dist/build.py` get the Unix tree the same way: a Linux job
  first, its artifact handed to the build.

### 4. Installers and packages

Each copies `doc/book` as a folder where it copies `doc/*.html` today:

| Where | Today | Then |
| --- | --- | --- |
| `packaging/tarball.py` | checks 3 `doc/` files | checks `doc/book/index.html` and the 3 man pages |
| `packaging/nfpm.yaml` | 3 files in `/usr/share/doc/irsync/` | `/usr/share/doc/irsync/book/` as a tree |
| `irsync-installer.sh.in` | 3 files in `~/.local/share/doc/irsync` | the folder there; `--uninstall` removes it |
| `irsync-installer.ps1.in` | 3 files in `doc\\` | the folder, `doc\\book\\` |
| Homebrew (`formula-man-pages.py`) | `doc.install Dir["doc/*.html"]` | `doc.install "doc/book"` |
| winget | the zip as is | the zip as is |

### 5. `irsync man --html`

`html_candidates` in `crates/irsync-man/src/lib.rs` looks for
`doc/book/man/PAGE.html` beside the program and
`share/doc/irsync/book/man/PAGE.html` beside its `bin`. Its tests and
the messages that name the paths change with it.

### 6. `irsync pair` stops sending HTML

The ssh install (`crates/irsync-cli/src/ssh/payload.rs`) sends the
programs and the roff pages only. The three HTML files leave `DOCS`,
`from_release`'s list of known names and `from_local`; a server reached
over ssh has no browser, and `irsync man` there shows the roff page (Unix)
or the built-in text (Windows). `crates/irsync/tests/ssh_client.rs`
changes with it. The rule that only known names are taken from a release
stays as it is.

### 7. Upgrades

On install and on uninstall, `irsync-installer.sh` and
`irsync-installer.ps1` also delete the three old `doc/*.html` files, so
an upgrade leaves nothing behind and the folder can be removed.
`irsync man --html` looks only in the new place: a program and its docs
always come from the same release. The release notes say, under
`### Upgrading`, where the docs moved.

### Done when

- `tools/ci.sh release-build` (Linux and Windows) builds archives with
  `doc/book/`; its smoke run opens nothing but checks the files are there.
- A link checker over `doc/book/` finds no link to a missing local file and
  no link into the source tree; no page loads `print.html`'s auto-print
  (or `print.html` is dropped).
- The tests in `tools/tests`, `packaging/tests` and `.github/scripts/tests`
  cover the new format, the folder in each installer and the formula line.
- The book chapter on installing, `contributing/releasing.md` and the
  man page ADR say where the offline book is.

## Consequences

- Each install grows by about 8 MB on disk (about 1–2 MB in the download).
- Three more pinned tools in one Linux job of each release, and a release
  fails if the book does not build, as the site does today. The build jobs
  now wait for that job.
- `irsync pair` no longer puts HTML pages on a server.
- The offline man pages get the sidebar and search, and link into the
  whole book instead of irsync.org.
- `filter.lua` gets a fourth output format to keep in step.

## Left to the builder

- Whether `filter.lua`'s book format writes Markdown (`gfm` or
  `commonmark_x`) or an HTML fragment inside the chapter file; pick what
  keeps the man pages' definition lists and tables intact.
- Whether to keep or drop `print.html` (it auto-prints; the folder needs
  no single page).
- How to share the tool checks and the working-copy step between
  `site/build.py` and `tools/build-book.py`.
