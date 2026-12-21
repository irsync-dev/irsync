# ADR-0063: One build and one look for the project's pages

- **Status:** Accepted
- **Date:** 2026-12-21
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:site`
- **Issues:** [#470](https://github.com/irsync-dev/irsync/issues/470)
- **Pull requests:** none yet
- **Supersedes:** none

## Summary

irsync.org gets a page each for `fileset` (`/fileset/`) and `filegen`
(`/filegen/`), next to the irsync page at `/`. These pages, the 404 page
and the page at dist.irsync.org are all built by `site/build.py`, from page
sources that hold only their own content and shared parts (head, header,
footer) that the build puts in. All of them use the one Tailwind stylesheet.
`packaging/repo/` loses its hand-written stylesheet and fonts; the release
job that signs the packages takes the dist page from a job that built it
without secrets.

pbwalk gets no page yet: it can only read irsync's own capture format.

## Context

### What the maintainer wants

- **A page of its own for each tool that people outside the project use,**
  with an address to link to, its own pitch and its install command,
  without crowding the irsync page.
  - **fileset** checks that a copy is exact. It ships next to irsync in
    every release (the installers, the archives, `.deb` and `.rpm`) and is on
    crates.io. `docs/PRODUCT.md` already names it, and the people who use it
    on its own to check copies made by rsync or rclone.
  - **filegen** puts a directory tree into a complex state that is exactly
    the same on every run with the same seed, and changes it over time. It
    is for anyone building a filesystem, or a tool that has to handle real
    trees: archivers, backup and transfer programs. It does not ship in the
    releases; people install it with `cargo install filegen`. Its
    documentation is in the contributor guide today
    (`book/src/contributing/filegen.md`, `filegen-internals.md`).
  - **pbwalk** is left out. It loads any `.proto` files (`--proto-path`,
    `--type`), but reads only pcapng captures in irsync's own format
    (`pbcap`). It gets a page once it reads plain protobuf files and streams;
    a separate issue tracks that.
- **One look for every project page.** dist.irsync.org belongs to the same
  family and must look the same, built the same way.

### How the pages are built today

- `site/index.html` and `site/404.html` are whole pages, each with its own
  copy of the head, header and footer. `site/build.py` copies `404.html`,
  fills the release versions into `index.html` (`site/tools/versions.py`,
  the `<!-- versions:NAME -->` regions), adds the book's version switcher
  (`switcher.py`), compiles `site/tailwind.css` with Tailwind and daisyUI
  (npm, pinned in `site/package-lock.json`), copies the fonts and drops
  `.html` from links (`pretty_urls.py`).
- `site/tools/check.py` checks the links of every `.html` in the build,
  so new pages are covered once they are in it.
- dist.irsync.org is a GitHub Pages site in the `irsync-dev/packages` repo.
  `packaging/update-repo.py` writes its page there on every release, through
  `packaging/repo_page.py`: `packaging/repo/index.html` with its own
  `<!-- page:NAME -->` regions filled for the most stable channel that has
  packages, a hand-written `style.css` on `tokens.css` (generated from
  `site/tokens.json`), and fonts checked in under `packaging/repo/fonts/`. It
  avoids npm because that job (`.github/workflows/packages.yml`) holds the
  packages' signing key.

## Decision

### 1. Pages and shared parts

- Page sources live under `site/pages/`: `index.html` (irsync), `fileset.html`
  (built to `fileset/index.html`), `filegen.html` (to `filegen/index.html`),
  `404.html` and `dist.html` (dist.irsync.org). Each holds its `<title>`,
  description and Open Graph lines, its `<main>` and its own scripts.
- The shared parts live under `site/parts/`: the `<head>` lines every page
  has (charset, viewport, colour scheme, icon, font preloads, stylesheet),
  the header and the footer.
- The build puts the parts into each page with the marker style the site
  already uses: `<!-- part:header -->` in a page source is replaced by
  `site/parts/header.html`. A part may hold the existing `versions:` and
  `switcher` markers; they are filled after the parts are in. A marker
  without its part, or a part never used, stops the build.
- Python's standard library only, as the other site tools. No template
  engine: replacing markers is all that is needed.

### 2. Links between the sites

The parts are the same on both hosts, but their links are not: on irsync.org
(and on staging, dev.irsync.org) they stay on the host the page is served
from, so staging links to staging; on dist.irsync.org they point to
`https://irsync.org/`. The build fills one value, the site root (`/` or
`https://irsync.org/`), into the parts for each page. Every link in a part
starts from that root, never relative to the page, because the pages sit at
different depths (`/`, `/fileset/`, any address of the 404 page).

### 3. The header and footer

- The header has the irsync logo and the beta badge (as today), then the
  project's pages (irsync, fileset, filegen), Documentation with its
  version switcher, and Source. The current page is marked with
  `aria-current="page"`.
- The footer is today's footer of the irsync page.
- The version switcher stays on every irsync.org page that has the
  Documentation link; on dist.irsync.org the Documentation link goes to
  `https://irsync.org/book/` without the switcher, because the switcher's
  lists are written for irsync.org.

### 4. What the new pages say

- `docs/PRODUCT.md` gets a section each for fileset and filegen first,
  drafted from what the book and the crates' READMEs show and read by the
  maintainer before it merges (no auto-merge on that pull request):
  who it is for, what it may claim, and what must not be made up. The
  pages claim only what those sections allow, and each claim links to its
  proof in the book (Product Principle 3).
- **fileset:** what it checks, that it comes with irsync (the same install
  commands as the irsync page), that it checks copies made by other tools
  too, and links into `book/fileset/`.
- **filegen:** the deterministic, complex tree and who needs one; the
  install command `cargo install filegen@VERSION`, with the main version
  filled in by `versions.py`; links to the contributor guide's filegen
  chapters, through the released book (`book/contributing/filegen`). Its
  claims are limited to what those chapters show.

### 5. dist.irsync.org

- `site/build.py` builds the dist page into its own directory of the
  output (`target/site-dist/`, not inside the irsync.org build), once per
  channel (`stable/`, `beta/`, `alpha/`, each a complete page with the
  stylesheet, fonts and icon). The `page:` regions become regions the
  build fills by channel.
- `packaging/repo/` keeps only the files that are not the page: `CNAME`
  and the `.repo` files. `packaging/repo/index.html`, `style.css` and
  `fonts/` go.
- The dist page is built from `main`, as the irsync.org pages are, not
  from the release tag. So a release from an older `release-X.Y` branch, or
  a run started by hand on an old tag, cannot bring back an older look.
- `site/build.py --dist OUT` builds only the dist pages: the parts, the
  stylesheet, the fonts and the icon, without the books. So the release job
  needs Node and Python, not mdbook, d2 or the git history.
- In `.github/workflows/packages.yml`, a new job without secrets checks
  out `main`, runs `site/build.py --dist` (npm included) and uploads the
  three pages as an artifact. The signing job downloads it, and
  `update-repo.py` copies the page of the channel it picks into the
  packages repo, where `repo_page.py` writes one today. npm never runs in
  a job that can read the signing key.
- The page is copied on every run, also when the repo already has the
  version, so running the workflow again brings a changed header to
  dist.irsync.org without a new release. Today the page is written only
  when packages are added.
- `packaging/repo_page.sh OUT`, run by hand to look at the page, builds it
  the same way.

### 6. Checks

- `check.py` covers the new pages as part of the build. The full build
  (CI's `site` job) also builds the dist pages and checks their links to
  irsync.org against the irsync.org pages, as `README.md`'s are. The
  release job's `--dist` build is not link-checked again.
- A test builds a page from a source and the parts, and fails on a
  missing or unused part.
- `site/tailwind.css` reads its classes from `site/pages/` and
  `site/parts/`.
- CI's `site` job builds and checks it all on every pull request that
  touches the site, as today. `packaging/repo/` changes now count as site
  changes there.

## Not part of this

- pbwalk's page (later, see above).
- The book's look (`book/theme/`): it keeps its own top bar.
- Moving filegen's chapters out of the contributor guide.
- Any new install route for filegen beyond `cargo install`.

## Considered

- **Whole pages, copied, with a test that the copies match.** No build
  step, and each source is a page you can open. Turned down: dist.irsync.org
  must share the same parts, and four or five copies of the head, header
  and footer cost more than a marker step.
- **Shared parts with their own plain CSS,** so the dist page keeps a
  build without npm. Turned down by the maintainer: dist.irsync.org is to
  be built exactly like irsync.org.
- **Building the dist stylesheet with Tailwind ahead of time and checking
  it in.** Leaves a generated file to keep in step, and the page is still
  built in a different way.
- **Running npm in the signing job.** Simplest, but puts every npm
  package next to the signing key; a separate job costs one artifact.

## Consequences

- A change to the header or footer is made once and appears on every
  page, dist.irsync.org included (with its next release).
- The page sources are no longer whole pages; `site/serve.sh` and the
  build are how to look at them.
- The packages workflow gets a second job and needs Node; the release
  testing in `book/src/contributing/releasing.md` changes with it.
- `book/src/contributing/website.md`, `releasing.md` and `docs/DESIGN.md`
  describe the new layout.

## Left to the builder

- The exact marker names, and whether `dist.html` lives in `site/pages/`
  or next to the packaging files, as long as it is built by `build.py`.
- The order of the pull requests. A sensible one: the parts and the build
  change with the two existing pages; then fileset and filegen with their
  PRODUCT.md sections; then dist.irsync.org and the workflow.
- The layout of the fileset and filegen pages within DESIGN.md's parts.
