# ADR-0034: Publish the book once per release channel, with a switcher and a source link

- **Status:** Accepted
- **Date:** 2026-11-19
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:site`, `area:book`, `area:ci`
- **Issues:** [#105](https://github.com/irsync-dev/irsync/issues/105), [#123](https://github.com/irsync-dev/irsync/issues/123), [#288](https://github.com/irsync-dev/irsync/issues/288), [#318](https://github.com/irsync-dev/irsync/issues/318), [#322](https://github.com/irsync-dev/irsync/issues/322), [#331](https://github.com/irsync-dev/irsync/issues/331), [#338](https://github.com/irsync-dev/irsync/issues/338), [#339](https://github.com/irsync-dev/irsync/issues/339), [#524](https://github.com/irsync-dev/irsync/issues/524), [#602](https://github.com/irsync-dev/irsync/issues/602), [#612](https://github.com/irsync-dev/irsync/issues/612)
- **Pull requests:** [#107](https://github.com/irsync-dev/irsync/pull/107), [#118](https://github.com/irsync-dev/irsync/pull/118), [#122](https://github.com/irsync-dev/irsync/pull/122), [#134](https://github.com/irsync-dev/irsync/pull/134), [#137](https://github.com/irsync-dev/irsync/pull/137), [#261](https://github.com/irsync-dev/irsync/pull/261), [#289](https://github.com/irsync-dev/irsync/pull/289), [#319](https://github.com/irsync-dev/irsync/pull/319), [#323](https://github.com/irsync-dev/irsync/pull/323), [#332](https://github.com/irsync-dev/irsync/pull/332), [#343](https://github.com/irsync-dev/irsync/pull/343), [#345](https://github.com/irsync-dev/irsync/pull/345), [#420](https://github.com/irsync-dev/irsync/pull/420), [#525](https://github.com/irsync-dev/irsync/pull/525)
- **Supersedes:** none

This record was written after the fact, on 2026-12-10, from five design
specs that no longer exist:
`docs/superpowers/specs/2026-11-19-site-release-versions-design.md`,
`docs/superpowers/specs/2026-11-19-docs-per-channel-design.md`,
`docs/superpowers/specs/2026-11-19-book-version-switcher-design.md`,
`docs/superpowers/specs/2026-11-26-switcher-commit-label-design.md` and
`docs/superpowers/specs/2026-11-27-book-source-link-design.md`. It also
draws on the issues and pull requests named above, and on the code as it
stands. It covers the release versions on the landing page, the book per
release channel, the version switcher, the Dev book's commit label and the
source link in each book's title.

## Summary

The site reads the current irsync versions from git when it is built. It
shows them on the landing page and publishes the book once per release
channel (`/stable/`, `/beta/`, `/alpha/`), once for the main version
(`/book/`) and once from `main` (`/dev/`), so someone who runs a release
reads the documentation of that release. A switcher in every book's top
bar moves between the books, and each book's title links to the branch,
commit or tag it was built from. irsync.org changes only by a manual
promote, and the promote refuses a build that holds a version nobody can
install yet.

## Context

On 2026-11-19 the site had a landing page and one book, built from `main`
and served at `/book/` (see
[ADR-0026](ADR-0026-website-and-book.md)). Two things were missing.

- The landing page did not say which irsync versions were current.
  Someone who already had irsync could not tell from it whether it was
  worth installing again. The install command, the "beta" badge and the
  beta warning were written by hand.
- The book described `main`. Someone on a released irsync read about
  flags they did not have and behaviour that had changed
  ([#105](https://github.com/irsync-dev/irsync/issues/105)).

The site is served by two Cloudflare Workers: staging (dev.irsync.org),
deployed on every push to `main` that touches the site, the book or what
the site check reads, and production (irsync.org), which changes only when
someone promotes a staging build by hand. Releases are made by a gate and a resume run, and a release is
published by `.github/scripts/sign-release.sh --publish` (see
[ADR-0027](ADR-0027-release-flow-and-branches.md) and
[ADR-0031](ADR-0031-release-gate-and-verifiable-files.md)).

Git already carries the two facts the site needs. A `v*` tag exists
exactly for a published release: GitHub creates it on publish, and the tag
ruleset stops anyone moving or deleting one. After a bump pull request is
merged, the version in `Cargo.toml` is ahead of the newest tag: that is
the release being built.

### Requirements

The specs listed goals and "anti-goals" (things that must never happen).
Together:

- Must: show the newest version of each channel that is not obsolete,
  with its date, including a release that is being built.
- Must: no hand edits to the site for a release cut from `main`.
- Must: the install command, the badge and the beta warning follow the
  same data as the versions shown, so they cannot drift.
- Must: irsync.org never changes without the manual promote.
- Must: irsync.org never shows a version that is not published.
- Must: the page looks nothing up in the browser. What is deployed
  already holds the versions.
- Must: the build needs no network and no GitHub token to work out the
  versions or to fetch a version's pages.
- Must: every book says which version it documents, and no book claims a
  version it was not built from.
- Must: only `/book/` is indexed by search engines.
- Must: no link on the landing page leads nowhere in the published
  `/book/`.
- Must: `book/` stays plain mdbook. `mdbook serve book` and
  `mdbook build book` keep working with no generated file present, and
  the build changes nothing under `book/`.
- Should: a reader gets from one book to another in one click and stays
  on the page they were reading ([#123](https://github.com/irsync-dev/irsync/issues/123)).
- Should: a reader sees which source a book was built from and gets
  there in one click ([#331](https://github.com/irsync-dev/irsync/issues/331)).

### Out of scope

- No change list and no "What's changed" link on the landing page, and no
  hint to run `irsync --version`.
- More than the newest version of a channel: one book per channel, no
  list of older releases.
- Redirects from old addresses. `/book/` keeps every address it had, as
  long as the released book has the page.
- Checking the links in `README.md` and other files on GitHub against
  the released book.
- Checking the flags of a released book: that would need that release's
  binary.
- The man pages, the release tarballs and `site/install.sh`, which keeps
  picking the release itself, from GitHub, when it runs. Man pages are in
  [ADR-0032](ADR-0032-man-pages.md).
- The landing page's design and the book's structure and look:
  [ADR-0026](ADR-0026-website-and-book.md).
- How a release is cut, the release branches and the signing script
  itself: [ADR-0027](ADR-0027-release-flow-and-branches.md) and
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md). This record
  holds only what those do for the site.

## Options considered

### Where the versions come from (2026-11-19)

**Option A: look up the GitHub release list when the site builds.** The
gate and the resume run would each start a site build, the first one
passing the version being built.

- **Good:** works for every branch, and has the real publish date.
- **Bad:** the build needs the network and a token; `site.yml` needs a
  new "build for a release" start next to "promote", and the promote has
  to accept those builds.

**Option B: a versions file in the repository**, written by the bump
script.

- **Good:** simple and offline.
- **Bad:** a patch release's bump goes to `release-X.Y`, so the file on
  `main` needs a second pull request, and an abandoned release leaves a
  wrong file.

**Option C: look it up in the browser.** Ruled out: it changes irsync.org
without the manual promote, cannot show a release that is still building,
and needs JavaScript.

**Option D: read git (chosen).** Tags are published releases; a
`Cargo.toml` version ahead of the tags is a release being built.

- **Good:** no network; the page is the same before and after publishing,
  so one build is enough; for a release from `main` the trigger is just
  the merge of the bump pull request.
- **Bad:** the date is the release commit's date, not the publish time.

### How each channel's book is built (2026-11-19)

**Option A: released content, current look (chosen).** For each version
the build takes only the book's pages (`book/src`) from that version's
commit and builds them with today's `book/book.toml`, theme, tokens and
mdbook.

- **Good:** all books look the same; one recipe covers every old and
  future version; the build can set the title, the address and the
  version line because it owns the settings.
- **Bad:** old pages are rendered by newer tooling. A breaking change
  there would show in the link check or by eye.

**Option B: each tag builds itself**, whole, with its own recipe.

- **Good:** most faithful.
- **Bad:** the site build at `v0.1.0-alpha.4` is a different script;
  every tag may want its own mdbook; tags are frozen, so the version line
  and the edit links would be patched in afterwards; and `/alpha/` would
  look like an older site (its theme was 320 lines behind).

**Option C: build each book once at release time and store it.** Ruled
out: the existing releases have no stored book, it needs GitHub at build
time, and the versions had been decided to come from git.

### How the switcher knows the other books (2026-11-19)

**Option 1: everything written in at build time (chosen).** The build
already builds all five books together, so it can write the list into
each one. No requests, nothing that depends on the server, testable in
Python like the other site tools.

**Option 2: the browser asks.** The page fetches `/VERSIONS` for the
list, and on a click checks whether the target page exists. Books stay
unchanged, but every page makes an extra request, each switch waits, and
it breaks wherever the site is not served from the root.

**Option 3: a mix:** the list at build time, the page checked on click.
It has the wait of option 2 without saving much over option 1.

Placement was also a choice. "Placement B" won: a separate button on the
right of the top bar, with the title keeping its link home. The other
placements were not recorded.

### Where the Dev entry's commit comes from (2026-11-26)

**Option 1: read it from `VERSIONS` (chosen).** The build already
writes the working tree's commit there, and `site/tools/switcher.py`
already reads the file. No new git calls.

**Option 2: ask git again in `switcher.py`.** It repeats what
`site/tools/versions.py` already worked out, and could disagree with it.

### How the title carries the source link (2026-11-27)

**Chosen: a script per book copy.** `site/tools/label_book.py` writes
`theme/source.js` into the build copy and loads it before
`book/theme/home-link.js`, which shows it. `book/` is not changed.

**Rejected: put it in the book's title in `book.toml`.** mdbook writes
the title as plain text, so it could not hold links, and every page title
would carry it.

**Rejected: `irsync@...` as the label.** The repository name never
changes and says nothing; the branch does.

### How the dev book stays current (2026-11-24)

From [#288](https://github.com/irsync-dev/irsync/issues/288). **Chosen: split by host**, irsync.org for releases and
dev.irsync.org for `main`. **Dropped: promote staging to irsync.org on
a timer** (for example the newest build that is at least 12 hours old).
That ships unreviewed `main` to irsync.org on a delay, and a problem
found on staging has to be fixed before the clock runs out.

## Decision

The decisions follow in time order. Where a later one changed an earlier
one, the earlier text says so.

### 1. Release versions on the landing page, read from git (2026-11-19)

Pull request [#107](https://github.com/irsync-dev/irsync/pull/107). We read the versions from git at build time and
write them into the built landing page.

**Channels and order.** The shape of the version gives the channel:
`X.Y.Z` is stable, `X.Y.Z-beta.N` is beta, `X.Y.Z-alpha.N` is alpha.
Anything else is ignored. Versions are ordered as in semver: by `X.Y.Z`
first; for the same `X.Y.Z`, alpha is older than beta and beta is older
than stable; then by `N`.

**Which are shown.**

1. Take the newest version of each channel. A channel may have none.
2. The stable is shown if there is one.
3. The beta is shown only if it is newer than the stable, or there is no
   stable.
4. The alpha is shown only if it is newer than the stable and newer than
   the beta, whichever exist. It is compared with the beta even when that
   beta is itself hidden.

The **main version** is the first shown one in the order stable, beta,
alpha. It is the one the install command installs.

| Newest stable / beta / alpha | Shown | Main |
| --- | --- | --- |
| none / 0.1.0-beta.5 / 0.1.0-alpha.4 (on 2026-11-19) | beta | beta |
| 0.1.0 / 0.1.0-beta.7 / 0.1.0-alpha.4 | stable | stable |
| 0.1.0 / 0.2.0-beta.1 / 0.2.0-alpha.3 | stable, beta | stable |
| 0.1.2 / 0.2.0-beta.1 / 0.3.0-alpha.1 | stable, beta, alpha | stable |
| 0.1.0 / 0.1.0-beta.7 / 0.2.0-alpha.1 | stable, alpha | stable |
| none / none / 0.1.0-alpha.4 | alpha | alpha |
| none / none / none | nothing | none |

**The candidates.** Every `v*` tag in the checkout whose name is a
release version, plus the `[workspace.package]` version in `Cargo.toml`
at `HEAD` and at the tip of every `origin/release-X.Y` branch the
checkout knows. A `Cargo.toml` version that equals a tag adds nothing.
The two old stray tags (`v0.1.0-alpha.1`, `v0.1.0-alpha.2`) need no
special case: they are ordinary old alphas.

**The date.** For a tagged version, the committer date of the commit the
tag points at (the commit, not the tag object, also for the old annotated
tags). For an untagged `Cargo.toml` version, the committer date of the
commit that brought that version onto the branch. So the date does not
move when later commits land, and stays the same or nearly the same once
the tag exists. It is the calendar day recorded in the commit, in the
commit's own time zone, as `git log` shows it (`%cs`), not UTC. It is
written as `19 Nov 2026`.

**What the page shows.** This was decided with a clickable demo. On the
line of the "Install" heading, at the right, one line per shown version:
channel label, version, `·`, date, in the order stable, beta, alpha, with
no word "Latest".

- The line is in Barlow Semi Condensed at the `text-small` size, in the
  muted colour. The label is semibold; the version and the date are
  regular weight. The version is not in the monospace font. This needed
  the regular (400) Latin face of Barlow Semi Condensed as one more font
  file, the tenth on the site.
- The version is a button that copies the install command of its channel:
  the curl line ending in `| sh` for stable, `| sh -s -- --beta` for
  beta, `| sh -s -- --alpha` for alpha. It says "Copied" for about 1.5
  seconds. Without JavaScript or clipboard access it is plain text.
- The install command in the strip installs the main version, with the
  same endings.
- The badge next to "irsync" in the header, and the yellow note under the
  steps, show only while there is no stable. They name the main version's
  channel ("beta" or "alpha").
- With nothing released there are no version lines, no badge and no note,
  and the command ends in `| sh`. This cannot happen any more; it only
  has to not break.

**The build.** `site/index.html` stays a complete page that opens as it
is; it marks the places the build fills in (today with comment pairs,
`<!-- versions:NAME -->`). A checkout with no release tags, such as a
shallow clone, fails the build with a message to run `git fetch --tags`.
It does not quietly build a page with no versions. The version logic is a
pure function with unit tests over the table above; reading git is a thin
layer around it.

**The workflow.** The staging job of `.github/workflows/site.yml` checks
out the full history with tags (`fetch-depth: 0`) and also runs for a
push to `main` that changes `Cargo.toml`. The merge of a bump pull
request is such a push, so dev.irsync.org shows the new version from then
on. The release gate, the resume run and the promote job did not change
in this step.

**The signing script.** `.github/scripts/sign-release.sh --publish` ends
by printing how to promote the site (`gh workflow run site.yml --ref
main`). The ref is always `main`, for a patch release too: the promote
job runs only there. The script only prints the command. Without
`--publish`, or when a step fails, it prints nothing about the site.

**Patch releases, left open then.** A patch's bump lands on
`release-X.Y`, and a push there cannot deploy the site: the deploy tokens
open only on `main`. The build reads the `release-X.Y` tips, so the
next site build on `main` picks a patch up, but nothing triggered one.
This was deferred "before the first patch release". Decision 2 closed it
the same day.

### 2. A book per release channel (2026-11-19)

Issue [#105](https://github.com/irsync-dev/irsync/issues/105), pull request [#118](https://github.com/irsync-dev/irsync/pull/118). The site publishes the book five
times:

| Path | Which book |
| --- | --- |
| `/book/` | The main version: the one the landing page's install command installs |
| `/stable/` | The newest stable release |
| `/beta/` | The newest beta |
| `/alpha/` | The newest alpha |
| `/dev/` | The working tree: `main` in CI, uncommitted edits included when built locally |

- A channel's book is published whenever the channel has a version, even
  one older than the main version. The landing page hides an obsolete
  beta or alpha; the books do not, so links to `/beta/` keep working. A
  channel with no version has no directory. On 2026-11-19 that gave
  `/book/` and `/beta/` with 0.1.0-beta.5, `/alpha/` with
  0.1.0-alpha.4, `/dev/`, and no `/stable/`.
- `/book/` is a full copy of its channel's book, built with `site-url`
  `/book/`, not a redirect. With no version at all, `/book/` is the book
  from `main`.
- A version's pages are read from the commit that carries it: the tag of
  a published release, or, for a release being built, the commit
  `site/tools/versions.py` found its `Cargo.toml` version on. Committed
  content only, never the working tree. If that commit has no
  `book/src`, the build fails and names the version.
- The build works in copies under `target/site-books/`.

**What each book shows.**

- The title page says, under its heading, `This is the documentation of
  irsync 0.1.0-beta.5.` In `/dev/`: `This is the documentation of the
  unreleased development version of irsync.`, followed by a link
  `Released documentation` to `/book/`.
- The top bar's title named the version (`irsync 0.1.0-beta.5`, in
  `/dev/` `irsync unreleased`). Decision 3 took the version out of the
  title again.
- "Edit this page" is only in `/dev/`. A released page cannot be edited
  at its tag.
- mdbook's `site-url` follows the path, so each book's `404.html` and
  search work under its own address.

**The landing page.** General links go to `/book/`. On each version
line the channel label links to that channel's book and the date links to
the release page on GitHub; the version stays the copy button. For a
release still being built, the release page appears when it is published;
until then only dev.irsync.org shows the link. The footer's "Contributor
guide" link and the three links in `CONTRIBUTING.md` go to the dev book,
because contributors work on `main`. `README.md` keeps its `/book/`
links.

**A landing page link the released book lacks.** The landing page is
built from `main`, `/book/` from a release. A landing page link to a
book page or anchor that the released book does not have fails the build
and names the link. `site/tools/check.py` already checked every relative
link, so this needed no new rule, only that the check runs over the built
`/book/`. The author waits for the release or links to the dev book for
now.

**Indexing.** `site/_headers` gives `/stable/*`, `/beta/*`, `/alpha/*`
and `/dev/*` the header `X-Robots-Tag: noindex` on every host, so a
copy or an old channel never outranks `/book/`.
`site/tools/test_headers.py` pins this.

**The checks.** Links, anchors and fonts are checked over the landing
page and all five books as built. irsync flags are checked only for the
working tree's pages (the source of `/dev/`), `site/index.html` and
`README.md`, against the binary built from the same tree.

**A book must come from its release.** While a release is being built,
its book is read from a branch tip. That tip can move before the release
is published: another pull request that touches the book merges, the site
rebuilds, and the book that says "0.1.0-beta.6" holds pages the release
does not have. The tag then lands on the earlier commit, and nothing
rebuilds the site. Promoting that build would put a wrongly labelled book
on irsync.org. We closed this fully, in three parts:

1. **The build records what it built.** A file `VERSIONS` at the root of
   the built site, next to `BUILD`: one line per book with its path, the
   version, the commit its pages were read from, and `published` (read
   from a tag) or `unpublished` (read from a branch). It is deployed and
   public, like `BUILD`.
2. **`sign-release.sh --publish` rebuilds staging.** After it has
   published the release and started the resume run, it re-runs the
   newest push run of `site.yml` on `main` (`gh run rerun`). The tag
   exists by then, so every book is read from its tag. This also
   refreshes the site after a patch release, which closes the gap left
   open in decision 1. If the re-run cannot be started, the script says
   so and prints the commands to do it by hand. It does not fail: the
   release is already published.
3. **The promote refuses a build with an unpublished version.** The
   promote job reads `VERSIONS` from the build it is about to ship. If
   any line says `unpublished`, it stops, names the version, and says to
   publish the release and re-run the staging build first.

With that came:

- A way out, for an abandoned bump or a fix that cannot wait: starting
  the promote with the input `allow-unpublished` set to true skips the
  refusal. It is off by default.
- The promote job takes the newest push run of `site.yml` on `main`
  whatever its state, and stops if that run is not a finished success.
  Before, it took the newest successful one, which would quietly ship an
  older build while a re-run was going.
- `site/deploy.sh promote` applies the same refusal to
  `target/site-staging/VERSIONS`, with `--allow-unpublished` as the
  same way out.
- A build without a `VERSIONS` file is refused too, with a message to
  rebuild staging.

**Amendment, same day** ([#122](https://github.com/irsync-dev/irsync/pull/122)): the `dev` line of `VERSIONS` was
`dev - - dev`. It now names the commit that was built, the same one
`BUILD` holds, and the branch: `dev - <commit> main` on staging, with
`-` for the branch when none is checked out. A book of the working tree
is told by its missing version (`-`). The promote check still accepts
the old line.

### 3. A version switcher in the book's top bar (2026-11-19)

Issue [#123](https://github.com/irsync-dev/irsync/issues/123), pull request [#134](https://github.com/irsync-dev/irsync/pull/134). Every book has a button on the
right of the top bar, before the print and GitHub buttons. It shows the
channel of the book the reader is in and opens a list.

- **The list:** Stable, Beta, Alpha, each with its exact version, then
  Dev. Only channels that have a book are listed.
- **`/book/` is not listed.** A reader in `/book/` sees the channel it
  copies on the button and ticked in the list. With no release at all,
  `/book/` is the working tree: then Dev. The ticked entry in `/book/`
  is a link to the channel's own book, like every other entry.
- **Switching keeps the page**, and any `#anchor`. If the other book
  does not have the page, the entry opens that book's title page. The
  fallback was the agreed addition to the issue.
- **The title** in the top bar became `irsync Documentation` in every
  book, with no version: the button and the title page say which version
  it is. Decision 7 shortened it to `irsync`.
- **Every book gets the same list**, whatever its version: it is today's
  list, from the same build. An old release's book shows today's newer
  versions.
- **Real links.** The entries are `<a href>` links, so open-in-new-tab
  and copy-link work.
- **The theme picker's look and behaviour:** the same popup styling,
  closes on Escape and on a click elsewhere, keyboard reachable,
  `aria-haspopup` and `aria-expanded` on the button, design tokens for
  light and dark. At phone width the button must not push the title off
  the bar.
- **Pages outside `SUMMARY.md`.** `print.html` is in every book, so
  switching from the print page keeps it. `404.html` is not a page to
  switch to: from there, an entry opens the other book's title page.
  Draft chapters make no page and stay out.
- **A release being built** (`unpublished` in `VERSIONS`) has a book on
  staging and is listed like any other. The promote already refuses such
  a build.

**Changed while planning.** The design first had page lists written
before mdbook runs and resolved in the browser, at a cost of about 50
pages per book and a few KB. Instead, once mdbook has built all books,
`site/tools/switcher.py` adds the switcher's markup to every page that
has the top bar, with each link worked out for that page from the HTML
files mdbook wrote. Nothing guesses mdbook's file names, no page lists
ship, the browser runs less code, and `check.py` checks every switcher
link like any other. `book/theme/switcher.js` only opens and closes the
list and keeps the `#anchor`. On a page without the markup, as in a bare
`mdbook serve book`, it does nothing.

The links were relative (`../beta/…`) at first, so a copy of the site
served below the root would still work. Decision 5 made them absolute.

Non-goals then: no switcher on the landing page (reversed by decision
4), no request to the server, no change to `VERSIONS` or the promote.

### 4. The switcher on the landing page (2026-11-23)

Pull request [#261](https://github.com/irsync-dev/irsync/pull/261); no issue and no spec. This reverses a non-goal of
decision 3. The landing page header has the same switcher, in parentheses
after "Documentation". `switcher.py` writes it between the
`<!-- switcher -->` markers in `site/index.html`, with links to each
book's title page and the main version's channel ticked, as in `/book/`.
The page remembers the pick for the browser tab (`sessionStorage`); back
on the page, "Documentation" opens that book. The page's other links into
the book stay on `/book/`, because the build checks them against that
book only. Reasons and alternatives: not recorded at the time.

### 5. The dev book on dev.irsync.org only (2026-11-24)

Issue [#288](https://github.com/irsync-dev/irsync/issues/288), pull request [#289](https://github.com/irsync-dev/irsync/pull/289); no spec. irsync.org changed only
on a promote, so `irsync.org/dev/`, the book as on `main` with the
contributor guide, was often behind. We split by host: **irsync.org is
the releases, dev.irsync.org is `main`.**

- The switcher links each book on the site that serves it: Stable, Beta
  and Alpha to `https://irsync.org/…`, Dev to
  `https://dev.irsync.org/dev/…`, from either site and from the landing
  page. The links are absolute and without `.html` ([#137](https://github.com/irsync-dev/irsync/pull/137)). This
  replaces the relative links of decision 3. `site/build.sh --local`
  keeps them inside the build, for `site/serve.sh`.
- The promote, in the job and in `site/deploy.sh promote`, deletes
  `dev/` before deploying, so `irsync.org/dev/` answers 404. A redirect
  is not possible, because both hosts get the same files.
- The contributor guide links, in the landing page's footer and in
  `CONTRIBUTING.md`, moved from `/dev/…` to
  `https://dev.irsync.org/dev/…`.
- `check.py` checks links to the two sites against the build. It refuses
  a link to `https://irsync.org/dev/…`, and a relative link into `dev/`
  from outside the dev book. So it also refuses a `--local` build, which
  must never be deployed.
- The issue asked either to have `sign-release.sh --publish` start the
  promote once the staging run is green, or to document "publish, then
  promote" as the routine. The routine was documented; the promote stays
  by hand.

Side effects accepted in the issue:

- Right after a release is published and before it is promoted, Stable,
  Beta and Alpha on dev.irsync.org point to irsync.org, which still has
  the previous release. A page that is new in the release gives a 404
  until the promote.
- The landing page remembers the picked book only per host.
- Outside links to `irsync.org/dev/…` break. No backward compatibility
  was needed yet.

### 6. The Dev book's commit in the switcher (2026-11-26)

Issue [#318](https://github.com/irsync-dev/irsync/issues/318), pull request [#319](https://github.com/irsync-dev/irsync/pull/319). After a merge to `main`,
dev.irsync.org is rebuilt, but the Dev entry said `unreleased`, so
nothing on the page told whether the new build was live.

- The Dev entry shows `irsync@SHORTSHA`, for example `irsync@a3cdcd6`.
  SHORTSHA is the first 7 characters of the commit. `irsync` is a fixed
  word, not read from git.
- `/book/` before any release is built from the same commit and its
  entry is Dev, so it shows the same label. The landing page's switcher
  shows it too.
- A `VERSIONS` file whose working-tree line has `-` for the commit
  still shows `unreleased`.

Non-goals: no branch name (dev.irsync.org is always built from `main`);
no mark for uncommitted changes (the deployed site is built from a
commit); the button still reads `Dev`; the title page keeps its sentence;
released books are unchanged.

### 7. Where each book was built from, in its title (2026-11-27)

Issue [#331](https://github.com/irsync-dev/irsync/issues/331), pull request [#332](https://github.com/irsync-dev/irsync/pull/332). It needed a release branch for
every release line ([#322](https://github.com/irsync-dev/irsync/issues/322), [#323](https://github.com/irsync-dev/irsync/pull/323); see
[ADR-0027](ADR-0027-release-flow-and-branches.md)).

```
Dev:      irsync Documentation (main@b5618f4)
Release:  irsync Documentation (release-0.1@v0.1.0-beta.7)
```

- Two links; the `@` and the brackets are plain text.
  - Dev: the branch links to `tree/BRANCH`, the short commit to
    `commit/FULLSHA`. The branch is the one checked out for the build.
    With no branch checked out, only the commit shows.
  - Release books (`/book/`, `/stable/`, `/beta/`, `/alpha/`):
    `release-X.Y` links to `tree/release-X.Y`, the tag `vVERSION` to
    `tree/vVERSION`.
- The title itself keeps linking to the landing page.
- The bracket is smaller and muted, has no mark, and is hidden on a
  narrow screen with the rest of the title.
- No commit known: no label. A commit that is not a full 40-character
  hash, or a branch name with characters outside `A-Z a-z 0-9 . _ / -`,
  is refused.
- A bare `mdbook serve` shows the title as before.

The issue had asked for `irsync@SHORTSHA` and `irsync@vX.Y.Z`; the
design replaced the fixed word with the branch (see Options considered).
The switcher's Dev entry still reads `irsync@SHORTSHA`.

**Amendment, same day** ([#338](https://github.com/irsync-dev/irsync/issues/338), [#343](https://github.com/irsync-dev/irsync/pull/343)): "Documentation" said
nothing a reader did not know and took space, and the bracket was small,
grey, hard to read and cut off in a smaller window. The top bar now reads
`irsync • release-0.1@v0.1.0-beta.7` (Dev: `irsync • main@b5618f4`).
The book's title is `irsync`, so a browser tab reads "Introduction -
irsync". An aqua dot replaces the brackets. The title and the label are
the size of the version picker, the label in the title's colour at
regular weight. On a screen narrower than 520px only "irsync" shows.

**Follow-on, same day** ([#339](https://github.com/irsync-dev/irsync/issues/339), [#345](https://github.com/irsync-dev/irsync/pull/345); no spec): a book page that
names a file of the repository links to it by relative path, and
`label_book.py` turns each such link into a GitHub link at the book's
own version: the tag for a release, the commit for `/dev/`, `main` when
the commit is not known. It stops the build on a path that is missing in
that version. The chapters the man pages are built from name files
without links. The rules are in "Linking to the source" in
`book/src/contributing/website.md`.

### What is true now

Checked against the code on 2026-12-10:

- The build is `site/build.py`, started by `site/build.sh`; the site
  and packaging scripts moved to Python under uv in [#420](https://github.com/irsync-dev/irsync/pull/420). The same
  holds for `site/serve.py`, `site/deploy.py` and
  `.github/scripts/sign-release.py`.
- `book/book.toml` has `title = "irsync"`. `label_book.py` does not
  touch the title; it sets `site-url`, the edit link, the title page
  sentence, `theme/source.js` and the source links.
- `switcher.py` writes absolute links (`PUB_URL`, `DEV_URL`), or
  links inside the build with `--local`, and labels Dev
  `irsync@SHORTSHA` or `unreleased`.
- `site.yml` has the `allow-unpublished` input; the promote job removes
  `dev/` and runs `site/tools/versions.py promotable` on the build's
  `VERSIONS`.
- `site/_headers` carries the four `noindex` rules.
- The landing page also shows the Windows install command
  ([#524](https://github.com/irsync-dev/irsync/issues/524), [#525](https://github.com/irsync-dev/irsync/pull/525)). It follows the main version like the curl line:
  `versions.py` fills a `versions:ps` region, and the command ends in
  `-Beta` or `-Alpha` while there is no stable.

## Consequences

### What gets better

- Someone who runs a release reads the documentation of that release.
- A release cut from `main` needs no hand edit to the site. The install
  command, the badge and the note cannot drift from the versions shown.
- irsync.org cannot show a version nobody can install, on the landing
  page or in a book.
- A patch release reaches the site: publishing re-runs the staging build.
- A reader moves between books in one click and keeps their page.
- A glance at dev.irsync.org tells whether a merge is live, and every
  book links to its source.

### What gets worse, or harder

These were accepted when decided:

- `/book/` no longer follows `main`. A fix to the docs shows in the
  dev book at once and in `/book/` with the next release.
- `README.md` on `main` may link to a `/book/` page that only the next
  release has.
- Old pages get today's theme and mdbook.
- dev.irsync.org shows a new version, and its book, from the bump merge
  on, before it is published. The manual promote was the only guard at
  first; since decision 2 the promote refuses such a build.
- Nothing can be promoted between a bump merge and the publish, not even
  an unrelated site fix, short of `allow-unpublished`.
- A bump that is abandoned stays on dev.irsync.org until the next bump.
- The date can be a day early when signing happens the day after the
  bump.
- With a stable out, the whole yellow note goes, including its sentence
  on Windows, extended attributes and ACLs. The "Known limitations" page
  still says it.

### Risks

- A newer mdbook or theme breaks an old release's pages. The link check
  over all five books, or a look at staging, would show it. mdbook stays
  at the one version CI pins (see
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md)).
- Pull-request CI does not run the site tool tests or `check.py`; only
  `site.yml` does, after the merge. A failure there blocks the staging
  deploy, and nothing is deployed. Run both locally before the push.
  (Since 2026-12-10 `site.yml` builds and checks a pull request that
  touches the site's files too, without the deploy, and since 2026-12-11 it
  is a CI job and blocks the merge.
  [#602](https://github.com/irsync-dev/irsync/issues/602),
  [#612](https://github.com/irsync-dev/irsync/issues/612).)
- A promote during a re-run would ship an older build. The promote job
  stops unless the newest staging run is a finished success.

### Open points

- [#118](https://github.com/irsync-dev/irsync/pull/118) had not verified which files `gh run download` returns after
  a staging run was re-run: no site run had a second attempt then. If it
  returned the first attempt's files, a promote after a release would be
  refused until a push redid the build. The pull request asked for one
  real re-run before a release relies on it. It has held since: for
  v0.1.0-beta.7 (2026-11-27) and v0.1.0-beta.8 (2026-12-05) the bump's
  staging run was re-run after the publish, and the promote that followed
  passed the check. So `gh run download` returns the newest attempt's
  files, and this point is closed.
- The landing page's copy buttons have no test in the repository: the
  site has no JavaScript test setup. They were checked by hand in
  headless Chrome with a stubbed clipboard. The real clipboard over https
  was not exercised.
- `site/deploy.sh` had no tests when the refusal was added; its change
  calls the tested check. It still has none as `site/deploy.py`: only
  `versions.py promotable`, which it calls, is tested.
- Small follow-ups noted in [#318](https://github.com/irsync-dev/irsync/issues/318) and not needed for it: a menu-level
  test for `/book/` before any release, and a check of the wider Dev
  label (14 characters) at phone width.

### Calls made by the writer of the specs

The specs marked which calls the maintainer made and which the writer
did. For the release versions, the writer's calls were: the whole yellow
note goes with a stable; the label is semibold and the rest regular,
which needs the extra font file; a build without tags fails; the date is
the commit's own calendar day; the patch-release trigger is deferred. The
same pull request carried two small edits the maintainer asked for on the
side: the sentence "In scripts, `irsync sync -av …` is the same command
with its name spelled out" left `site/index.html` and `README.md`.

For the books, the maintainer agreed to these as a list, not one by one:
the version in the top bar, "Edit this page" only in `/dev/`, the
contributor guide links going to the dev book, flags checked only for
`/dev/`, and `/book/` as a copy. Not discussed, the writer's own: the
`VERSIONS` file and that it is public; `allow-unpublished`, and that a
build without `VERSIONS` is refused; that a failed re-run is a message,
not an error; that the promote stops unless the newest staging run is a
finished success; the exact title page sentences and the "Released
documentation" link; the look of the two links on the version lines;
`/dev/` as the working tree; and `/book/` from `main` when there is no
version.

For the switcher, the maintainer chose that Dev is listed, `/book/` is
not, and switching keeps the page ([#123](https://github.com/irsync-dev/irsync/issues/123)). The writer settled the
ticked entry being a link, the handling of `print.html` and
`404.html`, listing a release being built, and that `label_book.py` no
longer checks or changes the title.

## Impact

- **Users:** the landing page shows the current versions and installs
  the main one; each release channel has its own book; irsync.org has no
  `/dev/`. No change to irsync itself.
- **Wire protocol:** None.
- **Stored state:** None in irsync. The built site gains the public file
  `VERSIONS` next to `BUILD`.
- **Security:** None for irsync. The deploy tokens still open only on
  `main`, and the build needs no token to find the versions.
- **Platforms:** None.
- **Dependencies:** one more font file (Barlow Semi Condensed regular,
  Latin), from the `@fontsource/barlow-semi-condensed` package the site
  already used. No new package.
- **Performance:** a full build of the five books took about 1.3 seconds
  ([#118](https://github.com/irsync-dev/irsync/pull/118)). The spec allowed `site/serve.sh` to rebuild only `/dev/`
  on a change if a full build took more than about ten seconds; it did
  not, and `site/serve.py` rebuilds everything.
- **Documentation:** `book/src/contributing/website.md` ("The release
  versions", "The books", "Linking to the source", "Promoting to
  irsync.org", "Indexing") and `book/src/contributing/releasing.md`.
  `AGENTS.md` warns that `/book/` is the released book, not `main`.

## Implementation

Everything is merged. The code:

- `site/tools/versions.py`: the versions from git, the books and their
  commits, the `VERSIONS` file, the version lines of the landing page,
  and the `promotable` check.
- `site/tools/label_book.py`: labels each working copy of the book.
- `site/tools/switcher.py`, `book/theme/switcher.js`,
  `book/theme/home-link.js`, `book/theme/irsync.css`: the switcher and
  the title.
- `site/build.py`, `site/serve.py`, `site/deploy.py`,
  `.github/workflows/site.yml`, `.github/scripts/sign-release.py`.
- `site/_headers` and `site/tools/check.py`.

No migration was needed. Each step went straight in; the first staging
run after each merge was the proof.

### How we know it works

- The site tool tests: `python3 -m unittest discover -s site/tools -p
  'test_*.py'`. They cover the version rules over the table above, git
  reading against a throwaway repository, the labels, the switcher and
  the headers (`test_versions.py`, `test_label_book.py`,
  `test_switcher.py`, `test_book_theme.py`, `test_headers.py`,
  `test_build.py`). The count grew with the work: 97 tests at [#107](https://github.com/irsync-dev/irsync/pull/107),
  156 at [#118](https://github.com/irsync-dev/irsync/pull/118), 199 at [#289](https://github.com/irsync-dev/irsync/pull/289), 220 at [#345](https://github.com/irsync-dev/irsync/pull/345). The staging job
  runs them before it deploys.
- The release script tests in `.github/scripts/tests/` cover what
  `sign-release.sh --publish` prints, the re-run and its failure (213
  tests at [#118](https://github.com/irsync-dev/irsync/pull/118)); the workflow policy tests cover the promote.
- `site/tools/check.py` over a full build: every link and anchor of the
  landing page and the five books, every switcher link included. A
  landing page link to a page that does not exist was used to prove the
  stop ([#118](https://github.com/irsync-dev/irsync/pull/118)).
- By eye, in headless Chrome: the landing page with one version and with
  three, what each button copies, `/alpha/` and `/dev/`, and the
  landing page switcher's back-button and reload behaviour.
- After a promote, `curl -sI https://irsync.org/dev/ | head -1` shows
  `HTTP/2 404`.

### When to revisit

- The first stable release: the badge and the yellow note go, `/book/`
  becomes the stable book, and `/stable/` appears for the first time.
- A reader needs the documentation of an older release of a channel. One
  book per channel does not keep it.
- A new mdbook renders old pages wrongly, or changes its HTML so that
  `switcher.py` or `label_book.py` no longer find their places.
- The window between a bump merge and the publish blocks site fixes too
  often for `allow-unpublished` to be the answer.
- The site grows towards the limits of Cloudflare Workers static assets.
  At decision time it was far below them: five books of about 75 files
  and 6 MB each.

## References

- [#105](https://github.com/irsync-dev/irsync/issues/105), [#107](https://github.com/irsync-dev/irsync/pull/107), [#118](https://github.com/irsync-dev/irsync/pull/118), [#122](https://github.com/irsync-dev/irsync/pull/122): the release versions, the
  books per channel and `VERSIONS`.
- [#123](https://github.com/irsync-dev/irsync/issues/123), [#134](https://github.com/irsync-dev/irsync/pull/134), [#261](https://github.com/irsync-dev/irsync/pull/261): the switcher, in the books and on the
  landing page.
- [#288](https://github.com/irsync-dev/irsync/issues/288), [#289](https://github.com/irsync-dev/irsync/pull/289): the dev book on dev.irsync.org only, with the
  dropped timer idea.
- [#318](https://github.com/irsync-dev/irsync/issues/318), [#319](https://github.com/irsync-dev/irsync/pull/319): the Dev entry's commit.
- [#331](https://github.com/irsync-dev/irsync/issues/331), [#332](https://github.com/irsync-dev/irsync/pull/332), [#338](https://github.com/irsync-dev/irsync/issues/338), [#343](https://github.com/irsync-dev/irsync/pull/343): the source link in the
  title and its shorter form.
- [#339](https://github.com/irsync-dev/irsync/issues/339), [#345](https://github.com/irsync-dev/irsync/pull/345): source paths linked at the book's version.
- [#322](https://github.com/irsync-dev/irsync/issues/322), [#323](https://github.com/irsync-dev/irsync/pull/323): the release branch per line that the source link
  needs.
- [#524](https://github.com/irsync-dev/irsync/issues/524), [#525](https://github.com/irsync-dev/irsync/pull/525): the Windows install command on the landing page,
  filled in from the same versions.
- [#137](https://github.com/irsync-dev/irsync/pull/137): addresses without `.html`. [#420](https://github.com/irsync-dev/irsync/pull/420): the scripts' move to
  Python.
- [ADR-0026](ADR-0026-website-and-book.md): the landing page and the book.
- [ADR-0027](ADR-0027-release-flow-and-branches.md): the release flow and
  the release branches.
- [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md): the pinned
  mdbook.
- [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): the release
  gate and the signing script.
- [ADR-0032](ADR-0032-man-pages.md): the man pages built from the book.
- `book/src/contributing/website.md` and
  `book/src/contributing/releasing.md`: how it works today.
