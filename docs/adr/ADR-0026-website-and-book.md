# ADR-0026: Publish a landing page and a Diátaxis book that share one set of styles

- **Status:** Accepted
- **Date:** 2026-11-08
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:site`, `area:book`, `type:docs`
- **Issues:** [#341](https://github.com/irsync-dev/irsync/issues/341),
  [#355](https://github.com/irsync-dev/irsync/issues/355),
  [#377](https://github.com/irsync-dev/irsync/issues/377),
  [#438](https://github.com/irsync-dev/irsync/issues/438),
  [#470](https://github.com/irsync-dev/irsync/issues/470),
  [#541](https://github.com/irsync-dev/irsync/issues/541),
  [#587](https://github.com/irsync-dev/irsync/issues/587),
  [#588](https://github.com/irsync-dev/irsync/issues/588),
  [#602](https://github.com/irsync-dev/irsync/issues/602),
  [#612](https://github.com/irsync-dev/irsync/issues/612),
  [#816](https://github.com/irsync-dev/irsync/issues/816)
- **Pull requests:** [#23](https://github.com/irsync-dev/irsync/pull/23),
  [#53](https://github.com/irsync-dev/irsync/pull/53),
  [#55](https://github.com/irsync-dev/irsync/pull/55),
  [#96](https://github.com/irsync-dev/irsync/pull/96),
  [#97](https://github.com/irsync-dev/irsync/pull/97),
  [#108](https://github.com/irsync-dev/irsync/pull/108),
  [#137](https://github.com/irsync-dev/irsync/pull/137),
  [#141](https://github.com/irsync-dev/irsync/pull/141),
  [#147](https://github.com/irsync-dev/irsync/pull/147),
  [#160](https://github.com/irsync-dev/irsync/pull/160),
  [#264](https://github.com/irsync-dev/irsync/pull/264),
  [#289](https://github.com/irsync-dev/irsync/pull/289),
  [#420](https://github.com/irsync-dev/irsync/pull/420),
  [#525](https://github.com/irsync-dev/irsync/pull/525),
  [#589](https://github.com/irsync-dev/irsync/pull/589),
  [#590](https://github.com/irsync-dev/irsync/pull/590),
  [#817](https://github.com/irsync-dev/irsync/pull/817)
- **Supersedes:** none

This record was written after the fact, on 2026-12-10. Its sources were three
design specs that no longer exist:
`docs/superpowers/specs/2026-11-08-website-design.md`,
`docs/superpowers/specs/2026-11-10-correctness-docs-design.md` and
`docs/superpowers/specs/2026-11-16-book-site-styles-design.md`. It also
draws on the commit history, the pull requests named above and the code as
it stands. It covers the landing page, the structure of the book, the
styles the two share, and the pages that make the case that irsync is
correct.

## Summary

irsync has one website, built from this repository: a landing page at
`irsync.org/` and an mdbook at `irsync.org/book/`, organised by Diátaxis
(tutorial, how-to guides, reference, explanation), which is the single home
of the user and contributor documentation. Both take their colours, fonts
and sizes from one file, `site/tokens.json`. The book states the
correctness claim with its conditions, and `fileset` has a part of the
book of its own, so a reader can check a copy without trusting irsync.

## Context

On 2026-11-08 irsync was about to be shown to people other than its
author. The first readers were to be close friends and peers with deep
unix knowledge, who come from rsync and distributed systems. After their
feedback, irsync was to be announced on social media and to spread by
word of mouth. The site had to serve both waves.

Those first readers judge a tool on its technical claims. The site earns
their trust by being precise and honest, including about where rsync is
still ahead.

At that time the documentation lived in many files: `README.md`,
`DEVELOPMENT.md`, `docs/daemon.md`, `docs/protocol.md`,
`docs/telemetry.md`, `docs/DELTA_RECEIVE.md`, `docs/IRSYNC_VS_RSYNC.md`,
`docs/NETSTRESS_HOW_IT_WORKS.md`, `docs/STRESS_BUG_HUNTING.md` and the
READMEs of the `fileset`, `filegen`, stress and netstress crates. Some of
them disagreed with the code or with each other. The spec named two
examples: the README gave `--parallel` a default of 32 files in flight,
while `docs/IRSYNC_VS_RSYNC.md` said files in flight go up to 4096; and
the exact layout of the live progress block was unsettled. (Today
`book/src/reference/command-line.md` gives `--parallel` as data streams
kept open, default 128; see
[ADR-0024](ADR-0024-performance-and-durability-defaults.md).)

The repository was hosted only at `git.wildpaner.net` and was about to
move to `https://github.com/irsync-dev/irsync`. `irsync.org` was already
registered with Cloudflare, with its DNS there.

Two days later, on 2026-11-10, a second gap showed. For a sync tool,
correctness comes first and speed second. The project already did a lot
to show that irsync is correct: engine tests with test hooks, the seeded
workload generator `filegen`, the independent verifier `fileset`, a
loopback stress loop, the same loop over a simulated bad network, and
long campaigns. But the evidence was spread over seven Contributing
pages, and nothing made the case to a reader. `fileset` was described as
"Optional", and its pages assumed the reader used irsync.

On 2026-11-15 the landing page got a design of its own
([#23](https://github.com/irsync-dev/irsync/pull/23)): navy and aqua, a
yellow "signal" colour and, by the end of that day, Barlow headings
(the commits are in decision 9). Its values were written straight into
`site/tailwind.css`. The book still read the older warm grey-green palette and
system fonts from `site/tokens.json`. The two looked like different projects.

### Requirements

- Must: a landing page that makes the case for irsync in the first minute
  to someone who knows rsync, and links every claim to the book page that
  backs it.
- Must: one book that holds everything a user or contributor needs, and
  describes irsync as it is now.
- Must: each existing document is moved into the book, not copied. After
  the move there is exactly one place for each fact.
- Must: a staging site (`dev.irsync.org`) that tracks `main`
  automatically, and a production site (`irsync.org`) that changes only
  on a deliberate promote.
- Must: all content comes from this repository. When the code and a
  document disagree, the code wins and the book says what the code does.
- Must: the page works at phone width (one column, no sideways scroll)
  and in a light and a dark theme that follow `prefers-color-scheme`.
- Must (from 2026-11-10): a correctness page that says no more than the
  tests show, and names what the tests cannot see.
- Must (from 2026-11-10): the `fileset` part of the book works for an
  rsync or rclone user who has never heard of irsync.
- Must (from 2026-11-16): one file holds the design, and both the landing
  page and the book read it. No value is written down twice.
- Must (from 2026-11-16): moving the landing page onto the shared tokens
  changes nothing a visitor can see.

Anti-goals, each of which makes the site a failure even if it builds:

- Marketing gloss: superlatives, exclamation marks, claims without a
  number or a link to the mechanism.
- A claim the code does not support.
- The same fact in the book and in a file of the repository, which then
  drift apart.
- History in the book. Decision records, specs, plans and review
  narratives ("written on ... against commit ..., resolved ...") are not
  reproduced there.
- `fileset` reading as an accessory of irsync.

### Out of scope

The 2026-11-08 design set these non-goals. Several have since been
reversed by later decisions; this record does not hold them.

- Release notes and a changelog. Reversed: `CHANGELOG.md` exists; see
  [ADR-0027](ADR-0027-release-flow-and-branches.md).
- Binary downloads or packages; installing was to stay `cargo install`
  from source. Reversed on 2026-11-11, when `irsync.org/install.sh` was
  added; see [ADR-0027](ADR-0027-release-flow-and-branches.md) and
  [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md).
- A logo or a new visual identity. Reversed on 2026-11-20:
  [#160](https://github.com/irsync-dev/irsync/pull/160) added a mark (two
  stops joined by a line), used as the favicon and in the headers.
- A blog or news section, search engine work, analytics and any tracking.
  These still hold.

The 2026-11-10 design added: no new tests, harness features or `filegen`
operations; no rewrite of the netstress, stress and bug-hunting pages; no
promise of which `filegen` user journeys or file-system features come
next; `filegen` is not presented to users.

The 2026-11-16 design added: no redesign, no change to the book's content
or structure, and no pixel-identity check in CI.

Left to other records:

- The first-use story on the site and in the book (ssh setup, `irsync
  pair`): [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md).
- The book once per release channel, the version switcher and the release
  versions on the landing page:
  [ADR-0034](ADR-0034-docs-per-release-channel.md).
- Man pages built from book chapters: [ADR-0032](ADR-0032-man-pages.md).
- What the tools named on the correctness pages do:
  [ADR-0016](ADR-0016-fileset-manifest-and-verbs.md) (`fileset`),
  [ADR-0018](ADR-0018-filegen-seeded-workload-model.md) (`filegen`),
  [ADR-0020](ADR-0020-stress-harness.md) (the stress loop),
  [ADR-0025](ADR-0025-network-fault-testing.md) (netstress) and
  [ADR-0015](ADR-0015-source-changes-during-sync.md) (files that change
  during a sync).
- The protocol and networking pages of the book:
  [ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md).

## Options considered

The specs recorded choices more often than full comparisons. Where an
alternative was named, it is here with the reason it lost. Where none was
named, this says so.

### The landing page's direction (2026-11-08)

Direction A, "terminal first", was chosen from the directions shown while
brainstorming, with the rsync comparison added further down. The other
directions and why they lost: not recorded at the time. The mockup was
never committed.

### Hosting: Cloudflare Pages or Cloudflare Workers (2026-11-08, changed 2026-11-09)

- **Cloudflare Pages, two projects.** The first choice, because the domain
  was already on Cloudflare. **Bad:** a Pages API token can change every
  Pages project in the account, so the token that deploys staging could
  also change production.
- **Cloudflare Workers that serve static files, two Workers.** **Good:** a
  token can be limited to one Worker. **Bad:** such a token cannot create
  the Worker or attach its domain, so that is a one-time step by hand.

Workers won, one day after the first deploys (commit `376f51d5`).

### Staging: public with `noindex`, or behind access control (2026-11-08)

Public with `noindex` was chosen. Why access control lost: not recorded at
the time.

### Crate READMEs: shorten or delete (2026-11-08)

Shortened to one paragraph and a link, not deleted, because crates.io and
code hosts show them.

### The correctness claim's framing and evidence (2026-11-10)

The author chose the framing "a completed `-a --delete` sync of a source
that is not changing leaves the destination exactly matching the source",
and chose "option b" from the review for the evidence: for each item that
"exactly" covers, the page says what backs it. The other framings and
options: not recorded at the time.

### The landing page's layout for correctness and fileset (2026-11-10)

Layout B was chosen from three mockups: one correctness sentence in the
hero and a section for `fileset` of its own. The mockups showed placement
only. The other two layouts and why they lost: not recorded at the time.

### Where the shared design lives (2026-11-16)

- **`site/tokens.json` as the one source, edited in this repository.**
  Chosen.
- **Keep `tokens.json` as a verbatim copy of an outside design system's
  `project/tokens.json`.** This was the rule from 2026-11-08. It lost
  because the landing page had already left that design system, and its
  values had moved into a stylesheet: two homes for one design is how the
  site and the book drifted apart.

### The book's title link: script or template override (2026-11-16)

[#55](https://github.com/irsync-dev/irsync/pull/55) linked the book's title to
the landing page with a small script, `book/theme/home-link.js`. A template
override would work without JavaScript, but it freezes a copy of mdbook's
whole page template, and the book's sidebar and search need JavaScript anyway.

## Decision

### 1. Two parts, one build (2026-11-08)

We publish a landing page at `/` and an mdbook at `/book/`, built from
`site/` and `book/` into one output directory. The site is static, with
no server code. The author decided the two parts, mdbook and Diátaxis;
the source layout and the single build output were calls made during the
design.

### 2. The book is organised by Diátaxis and describes the present (2026-11-08)

The book's parts were Introduction, Tutorial, How-to guides, Reference,
Explanation and Contributing, in that order. On 2026-11-10 a `fileset`
part joined them, between Explanation and Contributing (decision 8). Within each part the four
Diátaxis kinds stay separate: a page is one kind. The chapter list in the
design was a draft; the builder firmed it up against the code. The
current list is `book/src/SUMMARY.md`.

The book describes the current state. History stays out of it. In
particular, the rewrite of the rsync comparison did not carry over its
review history (dated findings, "Resolved" notes, ranked remedies).

The 2026-11-10 design wrote down the house style of the pages: short,
plain sentences; home directories written as `~`, never `/home/you`;
the example roles client and server; and the example hosts `myclient`
and `myserver`.

### 3. Documents move into the book; nothing is duplicated (2026-11-08)

"Moved" means: the content goes into book pages, rewritten where needed
to describe the current state and to fit one Diátaxis kind; the original
file is deleted; and every link to it in the repository is updated.

| Then | Into the book as |
| --- | --- |
| `README.md` (all but a short pitch) | tutorial, reference (flags, addresses, subcommands), how-to, known limitations |
| `docs/daemon.md` | how-to (daemon), reference (files, state directory), explanation (relays, DHT, discovery) |
| `docs/protocol.md` | reference (wire protocol), explanation (sessions and resume) |
| `docs/telemetry.md` | how-to (collect telemetry), reference (metrics, spans) |
| `docs/DELTA_RECEIVE.md` | explanation |
| `docs/IRSYNC_VS_RSYNC.md` | explanation, rewritten for the current algorithm |
| `DEVELOPMENT.md` | contributing |
| `crates/fileset/README.md` | `fileset` how-to and reference |
| the `filegen`, stress and netstress READMEs | contributing |
| `docs/NETSTRESS_HOW_IT_WORKS.md` | contributing (explanation) |
| `docs/STRESS_BUG_HUNTING.md` | contributing (how-to) |

`README.md` stays as a pitch, the install line and links to the site and
the book. The crate READMEs are shortened the same way. The telemetry
config files stay as files (`docs/telemetry/collector.yaml`,
`docs/telemetry/compose.yaml`, `docs/telemetry/prometheus.yml`); the
how-to links to them.

The decision records, the specs and plans, and `TODO.md` stayed where
they were. The book may link to the records from a contributing page, and
may restate in the present tense what a record says about current
behaviour, but does not reproduce them. That page is
`book/src/contributing/design-records.md`. (The records themselves have
since become the ADRs in `docs/adr/`, of which this is one.)

The eight files that moved whole are gone today: `DEVELOPMENT.md` and the
seven under `docs/`. `README.md` and the crate READMEs remain, shortened.
`site/tools/check.py` still fails the build when a file names one of the
eight moved paths.

### 4. The landing page makes claims that link to their proof (2026-11-08)

The first landing page, direction A, had from top to bottom: a top bar
with the name in plain type; the headline "rsync, rebuilt for today's
networks" with the README's opening paragraph; one primary action, "Read
the book", and a quiet "Install"; a terminal frame showing a real session
from the quick start; three claim cards that link into the book (no port
forwarding, survives a bad link, fills the link); "If you know rsync", a
short table of differences that deliberately holds at least one row where
rsync is ahead (compression: rsync has `-z`, irsync has none); the
install line; and a map of the book's parts.

The landing page's final copy was left to the builder, within the rules
above. It has changed several times since:

- 2026-11-10: the first-use steps became tabs for ssh and manual setup
  ([ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)), and
  correctness and `fileset` were added (decision 8).
- 2026-11-13: the page was cut down to one screen (commit `8ffc49c1`). It
  now did two jobs: get a newcomer started with one install command and
  one sync command, and show contributors where to begin. The setup
  walkthroughs, the claim cards, the rsync comparison and the book map
  were left to the book, which already covered them. The same day it was
  extended again (commit `1bc73d5f`), because the one-screen page left
  newcomers guessing how irsync connects and what it cannot do yet.
- 2026-11-15: [#23](https://github.com/irsync-dev/irsync/pull/23) rebuilt the
  page with Tailwind CSS and daisyUI and gave it its own look. The first
  screen became a short headline, one sentence, four linked facts (no open
  ports, survives outages, private and authenticated, correctness first) and,
  beside them, the install and sync steps with a short beta note. The "How it
  connects", "Before you rely on it", "Help" and `fileset` sections went;
  their links moved into the facts, the steps, the beta note and the footer.

What is true now: the headline is "Resilient file sync over any network". The
page has the four facts, two steps (Install, Sync), the beta note and a
footer. Since [#525](https://github.com/irsync-dev/irsync/pull/525) the
Install step also shows the Windows command. It has no rsync comparison table, no terminal session and no book map;
the comparison, with the compression row, is in
`book/src/explanation/transfer-algorithm.md`. The rule that survived every
rewrite is the one that matters: each fact links to the book page that backs
it. `docs/PRODUCT.md` ([#264](https://github.com/irsync-dev/irsync/pull/264))
now holds that rule ("Every claim links to its proof"), the audiences and what
must not be made up.

### 5. Visual design from tokens; content from the repository (2026-11-08)

The first look came from the irsync design system, an outside artifact:
its colour, type, spacing, radius and shadow tokens, its focus ring, its
terminal conventions and its rule of one accent per view. It was used for
the visual design only. Its voice and terminology rules were not adopted
where they conflict with the code: the book says *client* and *daemon*,
and `EndpointId`, not *source/destination peer* or *node id*.

A copy of the design system's `project/tokens.json` was vendored as
`site/tokens.json`, and `site/tools/gen_tokens.py` generated CSS custom
properties from it for both the landing page and the book, so a token
change was one file replaced and a rebuild. Both type families were
system font stacks: no font files shipped and nothing was loaded from a
third party. Dark was the primary theme, light the second.

Decisions 9 and 10 changed most of this.

### 6. Staging on every push, production by promote (2026-11-08, hosting changed 2026-11-09)

`dev.irsync.org` is staging: every push to `main` updates it.
`irsync.org` is production: it changes only when someone promotes by
hand. Promotion ships exactly what staging serves: the staging build's
output is kept and the same files are uploaded, not rebuilt.

One exception came later. Since
[#289](https://github.com/irsync-dev/irsync/pull/289) the promote leaves
out `dev/`, the book built from `main`, which only `dev.irsync.org`
serves; see [ADR-0034](ADR-0034-docs-per-release-channel.md).

The design named Cloudflare Pages, as two Pages projects. On 2026-11-09
the site moved to two Cloudflare Workers, `irsync-dev` and `irsync-pub`,
each with its own deploy token (see the options above). The production
project had been renamed from `irsync-org` to `irsync-pub` the same day:
"pub" says what it is rather than repeating the domain.

Until the move to GitHub, the build and both deploys ran from a developer
machine with `wrangler`. Since the move, `.github/workflows/site.yml`
builds, checks and deploys staging on each push, and promotes when
started by hand; `site/deploy.sh` remains for when GitHub Actions is not
available. The repository was to be public on GitHub before the site
went to production, so that install and source links were live from the
first public day.

### 7. Staging is public but not indexed (2026-11-08, amended)

The design said: every response from `dev.irsync.org` carries
`X-Robots-Tag: noindex`, and its `robots.txt` disallows everything.

The header stayed; the staging `robots.txt` did not. Promotion uploads
staging's files unchanged, and identical files cannot carry a different
`robots.txt` per host. A `Disallow: /` would not help either: a crawler
that may not fetch a page never sees its `noindex` header, and can still
list the URL. So there is one `site/robots.txt`, which allows everything,
and `site/_headers` sets the header per host.

### 8. The book makes the correctness case, and fileset stands alone (2026-11-10)

What a skeptical user should believe after reading, in the author's
words: every sync leaves the destination exactly matching the source, and
they have a second line of defence in `fileset`, which lets them check
independently whether a transfer was correct. On the page, the claim is
stated with its conditions. Five things were decided.

**A correctness page in Explanation.**
`book/src/explanation/correctness.md` states the claim: a completed
`-a --delete` sync of a source that is not changing leaves the
destination exactly matching the source. It says what "exactly" covers
and, for each item, what checks it: `fileset`'s default check for type,
content, symlink target, device numbers, mode, mtime and size;
`fileset --require nlink` or `--paranoid` for hard links; engine tests
and the `sparse` campaign row only for holes in sparse files, which
`fileset` does not record. It then shows how to check a copy with
`fileset`, walks through the test layers, points to the bugs the harness
has found, and ends with what lies outside the claim: a sync without
`-a`, a sync without `--delete`, an interrupted sync or one that exits
23, files that change during the sync, and a power cut soon after a sync
with `--fsync` off. It also names the three filters a bug must pass to be
seen (`filegen` must provoke it, `fileset` must observe it, a known bug
must not hide it). The page is written for an advanced user, not a
contributor.

Before writing it, the builder had to find out from the code what irsync
does when source files change during a sync, and stop and report if the
behaviour was unclear or looked wrong. A review then found that the first
draft claimed more than the code checks: a deleted file is noticed only
when irsync still has to read it, and a change after hashing only in
chunks the sender reads. The page was narrowed the same day (commit
`0f867d9f`). On 2026-11-11 the code itself was changed and closed the
second gap: the sender now looks at the source again before the receiver
places a file, so a change after hashing is caught in every chunk. The
first gap still holds in a default run: a file deleted after it was listed
is noticed only when irsync still has to read it. With `--paranoid`, the
final re-check reports it and the run ends with exit 24. That story is in
[ADR-0015](ADR-0015-source-changes-during-sync.md).

The working title was "How we know irsync is correct".
[#23](https://github.com/irsync-dev/irsync/pull/23) renamed the page "How we
verify irsync's correctness".

**fileset as a top-level part of the book.** `fileset` is useful without
irsync: to verify transfers and backups made with rsync, rclone or cp,
and to check stored data for bitrot. So it got a part of its own in
`book/src/SUMMARY.md`, next to irsync's parts and not nested in them,
written for someone who never uses irsync. The two existing `fileset`
pages moved there. Everything else points into this part instead of
describing `fileset` itself. The irsync tutorial and the introduction got
only a one-line link; the tutorial got no new step, because it had just
been reworked. The pages are in `book/src/fileset/`.

**Correctness and fileset on the landing page (layout B).** The hero got a
correctness sentence that links to the correctness page and claims no more
than it does. `fileset` got a section of its own ("fileset: check any copy,
made by any tool") with a terminal example using rsync, a link in the top bar
and an entry in the book map, and the word "Optional" was dropped from the
install section. This part did not last in that form: the section and the nav
link went with the 2026-11-13 and 2026-11-15 rewrites (decision 4). Today the
page has the "Correctness first" fact, with the claim's conditions, and one
sentence in the Install step that says the installer also installs `fileset`,
"which checks that a copy is exact".
[#470](https://github.com/irsync-dev/irsync/issues/470) asks for a landing
page for `fileset` of its own.

**How filegen works.** A new Contributing page,
`book/src/contributing/filegen-internals.md`, sits next to "How netstress
works". It explains why `filegen` uses a Markov chain: real file-system
use comes in patterns (create then append, make a directory then fill it,
write then rename), and independent random operations rarely build the
situations where sync bugs hide. It describes the chain as the code has
it, and how to tune it without code changes. How to extend `filegen` was
left open on purpose: the page says where each kind of change goes in the
code, and that a new behaviour is only useful if `fileset check` can see
its effect, but names no planned journeys or features. `filegen` stays
out of the landing page and the user-facing parts of the book.

**Testing as the hub.** `book/src/contributing/testing.md` opens with the
four layers from fast to slow (engine tests, the loopback stress loop,
netstress, campaigns), says what each catches, and maps the kind of
change to the test to add or run. The `filegen`, stress, bug-hunting and
netstress pages are nested under it in the sidebar, and each opens with a
line that says where it fits. The hub and the correctness page link to
each other. Each fact lives on one page: in particular the table "Bugs
the harness has found" stays on `book/src/contributing/stress.md`.

### 9. The landing page gets its own design (2026-11-15)

[#23](https://github.com/irsync-dev/irsync/pull/23) replaced the hand-written
stylesheet with `site/tailwind.css`, compiled with the Tailwind CLI and
daisyUI, pinned in `site/package-lock.json`. The site build has needed Node.js
and npm since then. The same pull request left the outside design system
behind. The look comes from network cabling: deep navy ink, aqua (the jacket
colour of multimode fibre) for links, buttons and the route line that joins
the steps, and single-mode yellow kept for the beta warning.

The fonts changed in four steps:

1. 2026-11-15 (commit `5ab3e874`): headings in a DIN-style system face,
   body text in a book serif, commands in monospace; still no font files.
2. 2026-11-15 (commit `a1dfbe18`): Barlow as a web font. DIN Alternate
   only comes in bold, so the header and footer could not use a lighter
   weight. Barlow is modelled on road signs like DIN and ships in regular
   and semibold, with Barlow Semi Condensed for the small labels. This
   ended the 2026-11-08 rule that no font files ship. Three WOFF2 files
   and the SIL Open Font License were copied into `fonts/`, preloaded and
   cached for 30 days.
3. 2026-11-16 (commit `7033be18`, in
   [#53](https://github.com/irsync-dev/irsync/pull/53)): running text in Inter
   and code in JetBrains Mono, both as web fonts, Latin only. The serif and
   the system monospace looked different on every platform (on Linux they fell
   back to DejaVu), and a serif sat poorly next to commands.
4. 2026-12-17 ([#816](https://github.com/irsync-dev/irsync/issues/816),
   [#817](https://github.com/irsync-dev/irsync/pull/817)): running text in Atkinson Hyperlegible Next instead of Inter. In Inter,
   `I` and `l` look nearly the same, and irsync's text is full of names,
   flags and IDs. Atkinson Hyperlegible Next was made for readers with low
   vision, keeps such characters apart and goes well with Barlow. It was
   compared with Inter, Barlow, Source Sans 3 and IBM Plex Sans on the
   irsync hub. Barlow, JetBrains Mono and the text sizes stayed.

Today the build copies ten WOFF2 files and three licence files into
`target/site/fonts/`: one each for Barlow, Atkinson Hyperlegible Next and
JetBrains Mono.
Barlow Semi Condensed comes from a package of its own but is part of
the Barlow family and is covered by the same Barlow licence. Nothing is loaded from a third party, which still
holds from 2026-11-08. `site/tools/check.py` refuses any other font file.
The landing page is now light first and dark by the system setting, not
dark first.

### 10. One tokens file for both; the book takes the site's look (2026-11-16)

[#53](https://github.com/irsync-dev/irsync/pull/53) made `site/tokens.json`
the one source of the design for the landing page and the book. The author's
decisions:

- `tokens.json` is the shared source, and it is edited in this
  repository. The rule that it is a verbatim copy of an outside file is
  dropped.
- The book follows the system's light or dark setting. Its theme picker
  offers Auto (the default), Light and Dark.
- The book may use a few colours the site does not.
- The landing page must be pixel-identical after the change. Any visible
  change to it, however small, is a failure, even if the code is cleaner.

What that came to:

- `tokens.json` holds every colour (light and dark), the font stacks, the
  type scale and the radius values. The old grey-green tokens are gone.
- `site/tools/gen_tokens.py` writes two git-ignored files of `--ir-*`
  custom properties. Without selectors it writes the landing page's form,
  `site/tokens.css`: light on `:root`, dark under
  `prefers-color-scheme: dark`. With `--light` and `--dark` it writes
  the book's form, `book/theme/tokens.css`, keyed on mdbook's theme
  classes.
- `site/tailwind.css` imports the generated file and has no values of its
  own.
- **Book-only colours.** The site's signal yellow and error red only work
  where the site uses them. As text, the yellow on the light ground is
  about 1.5:1, and the red on the dark ground about 3.4:1. The site also
  has no pale tints, which the book needs for search matches, footnote
  highlights and menu hover. So `tokens.json` has a few book-only entries
  (`warn-ink`, `danger-ink` and the `-soft` tints), each with a `usage`
  note that says the site does not use them. Text colours must reach
  4.5:1 on the grounds they are used on.
- **The book's look.** `book/theme/irsync.css` maps mdbook's variables
  onto the tokens. Headings, the sidebar, menus and the search bar are in
  Barlow, code in monospace. The spec set running text in "the serif";
  the same pull request then moved both the site and the book to Inter,
  since replaced by Atkinson Hyperlegible Next (decision 9). Yellow stays for
  warnings and aqua-ink is the link colour, as on the site.
- **Fonts are shared, not copied.** The book loads the site's files from
  `../../fonts/`. Its `@font-face` block is hand-written in its
  stylesheet: these are file paths, not design values, so they do not go
  in `tokens.json`. A bare `mdbook serve` has no `fonts/` and falls back
  to the next faces in each stack; that is accepted.
- **Theme picker.** `book/theme/picker.js` removes Rust, Coal and Ayu and
  shows Navy as "Dark". `book/book.toml` sets `default-theme = "light"`
  and `preferred-dark-theme = "navy"`. A reader with a stored choice of a
  removed theme still gets a correct page: every mdbook theme class maps
  onto the light or dark tokens.

[#55](https://github.com/irsync-dev/irsync/pull/55) followed the same day: 17
older highlight.js classes that the dark highlight sheet still coloured now
take palette colours, and the book's title links to the landing page.

## Consequences

### What gets better

- One place for each fact. A reader does not have to guess whether the
  README, a file in `docs/` or the book is current.
- A claim on the landing page can be followed to the page that backs it.
- The correctness case is stated once, with its limits, and a user can
  test it with a tool that is not irsync.
- `fileset` is usable, and documented, without irsync.
- A design change is one edit to `site/tokens.json`, and the landing page
  and the book cannot drift apart again.
- Production never shows a build that staging did not serve first.

### What gets worse, or harder

- The site build needs mdbook at the pinned version (0.5.4 since
  2026-12-10, [#589](https://github.com/irsync-dev/irsync/pull/589); 0.5.2 before; as CI uses,
  [#96](https://github.com/irsync-dev/irsync/pull/96),
  [#97](https://github.com/irsync-dev/irsync/pull/97)), Python, and Node.js
  with npm.
- The site ships web fonts, against the first design.
- Every change to what irsync does must find its book page; the checker
  catches a broken link or an unknown flag
  ([#108](https://github.com/irsync-dev/irsync/pull/108)), not a stale
  sentence.
- Changing a landing page colour means changing
  `site/tools/test_gen_tokens.py` too, on purpose.
- The landing page no longer holds the rsync comparison. A reader who
  knows rsync has to go into the book for it.

### Risks

- **Overclaiming.** The first correctness draft did it (see decision 8).
  It is reduced by the rule that the page says no more than the tests
  show, and by `docs/PRODUCT.md`. Nothing checks it mechanically.
- **A `noindex` on irsync.org** would drop the site from search engines.
  `site/tools/test_headers.py` pins the header rules, and the promote
  steps in `book/src/contributing/website.md` end with a check for it.
- **The book's look depends on mdbook's markup.** `picker.js` and
  `home-link.js` reach into mdbook's page. The mdbook pin limits the
  surprise to a deliberate upgrade; `site/tools/test_book_theme.py` tests
  the theme.

### Open points

- One point from the correctness page still reads two ways. The page says
  `fileset` "shares none of irsync's code"; the 2026-11-10 review found
  that it shares irsync's hashing library and system calls, just not its
  logic, and `book/src/fileset/introduction.md` says the wildcard matcher
  of `fileset list` is shared.
- From [#53](https://github.com/irsync-dev/irsync/pull/53): `warn-soft` and
  `danger-soft` were defined with nothing using them yet, and the book's print
  view was not checked.
- From [#160](https://github.com/irsync-dev/irsync/pull/160): not tested in
  Safari, on a real phone or with a screen reader; the favicon is SVG only.
- Whether moved pages get mdbook redirects was left to the builder.
  `book/book.toml` has none.
- Open issues: [#470](https://github.com/irsync-dev/irsync/issues/470)
  (landing pages for `fileset`, `filegen` and `pbwalk`),
  [#377](https://github.com/irsync-dev/irsync/issues/377) (present irsync as
  multi-platform), [#355](https://github.com/irsync-dev/irsync/issues/355)
  (make the README stand on its own, which reopens how short it should be),
  [#541](https://github.com/irsync-dev/irsync/issues/541) (follow-ups from the
  documentation review),
  [#438](https://github.com/irsync-dev/irsync/issues/438) (an architecture
  section for contributors) and
  [#341](https://github.com/irsync-dev/irsync/issues/341) (figures in the
  book).

## Impact

- **Users:** documentation at `irsync.org` and `irsync.org/book/`. No
  flag, config key, output or exit code changed.
- **Wire protocol:** None.
- **Stored state:** None.
- **Security:** each Worker has its own deploy token
  (`CLOUDFLARE_API_TOKEN_DEV`, `CLOUDFLARE_API_TOKEN_PUB`), so the token
  that deploys staging cannot touch production. The site loads nothing
  from a third party and has no analytics or tracking.
- **Platforms:** None for irsync. The site scripts are Python run by uv, with
  `.sh` and `.cmd` stand-ins, since
  [#420](https://github.com/irsync-dev/irsync/pull/420).
- **Dependencies:** mdbook; the Tailwind CLI, daisyUI and the
  `@fontsource` packages for Barlow, Barlow Semi Condensed, Atkinson
  Hyperlegible Next and JetBrains Mono, pinned in
  `site/package-lock.json`; `wrangler` for deploys. The fonts ship with the SIL Open Font License.
- **Performance:** None for irsync.
- **Documentation:** this decision is the documentation's shape. How the
  site is built, checked and deployed is in
  `book/src/contributing/website.md`; the look is described in
  `docs/DESIGN.md`, and the product rules in `docs/PRODUCT.md`.

## Implementation

The first site and book were built on 2026-11-08, before the project had
pull requests: the token generator, the book scaffold and link checker,
then the book part by part as each source file moved (tutorial and
command line from the README; daemon and telemetry; explanation;
`fileset`; contributing), then the landing page and the deploys. The
correctness work followed on 2026-11-10 in the order the design set:
correctness page, `fileset` part, landing page, "How filegen works",
testing hub. Each step had to leave the book building with no broken
internal links.

Later work came through pull requests:
[#23](https://github.com/irsync-dev/irsync/pull/23) (the landing page's own
design), [#53](https://github.com/irsync-dev/irsync/pull/53) and
[#55](https://github.com/irsync-dev/irsync/pull/55) (shared tokens and the
book's look), [#137](https://github.com/irsync-dev/irsync/pull/137),
[#141](https://github.com/irsync-dev/irsync/pull/141) and
[#147](https://github.com/irsync-dev/irsync/pull/147) (links without `.html`),
[#160](https://github.com/irsync-dev/irsync/pull/160) (the audit fixes and the
logo), [#264](https://github.com/irsync-dev/irsync/pull/264)
(`docs/PRODUCT.md` and `docs/DESIGN.md`) and
[#420](https://github.com/irsync-dev/irsync/pull/420) (the site scripts in
Python).

Where things are today:

- The landing page: `site/index.html`, `site/404.html`,
  `site/tailwind.css`.
- The tokens: `site/tokens.json`, `site/tools/gen_tokens.py`.
- The book: `book/book.toml`, `book/src/`, `book/theme/`.
- Build, serve and deploy: `site/build.sh`, `site/serve.sh`,
  `site/deploy.sh`, `site/wrangler.jsonc`, `.github/workflows/site.yml`.

### How we know it works

- `site/tools/check.py` checks the built site: every link and anchor, no
  font file but the allowed ones, no reference to a moved file, and that
  the flags the book names exist in the built `irsync`. The site workflow
  runs it after the push to `main`. Since 2026-12-10 `tools/ci.sh check`
  runs the flag check alone (`check.py --irsync BINARY`, no site needed),
  so a pull request that changes the flags fails before the merge
  ([#590](https://github.com/irsync-dev/irsync/pull/590), for [#588](https://github.com/irsync-dev/irsync/issues/588): the site workflow had failed on `main` for a
  day over `--man`, unseen by any pull request). Since the same day the
  site workflow's `build` job also runs on a pull request that touches the
  site's files, without the deploy, so a book-only change that names a
  wrong flag or breaks a link shows before the merge too ([#602](https://github.com/irsync-dev/irsync/issues/602)).
  Since 2026-12-11 CI runs that job itself, as its `site` job, so `CI
  result` waits for it and a failure blocks the merge
  ([#612](https://github.com/irsync-dev/irsync/issues/612)).
- The tool tests in `site/tools/` (`python3 -m unittest discover -s
  site/tools -p 'test_*.py'`). `test_gen_tokens.py` pins the landing
  page's colours and checks contrast at 4.5:1.
- The staging job runs the tool tests, the build and the checker, and
  deploys nothing if one fails.
- The move of the landing page onto `tokens.json` was checked once, by hand,
  to be pixel-identical: full-page screenshots of `index.html` and `404.html`,
  light and dark, at 390, 768 and 1280 px, before and after, in headless
  Chrome ([#53](https://github.com/irsync-dev/irsync/pull/53)). The screenshot
  script was a throwaway and is not in the repository. The font change that
  followed changed the page on purpose.
- The audit behind [#160](https://github.com/irsync-dev/irsync/pull/160)
  scored the site 16/20 before its fixes, with one contrast failure (step "2"
  at 2.69:1 in light mode). After them, measured in headless Chrome at 1440,
  768, 390 and 320 px, light and dark: no overflow and no text below 4.5:1 on
  the checked pages.

### When to revisit

- When irsync gets a stable release and a wider audience: the landing
  page was written for rsync-literate peers first.
- When a second tool gets a public face of its own
  ([#470](https://github.com/irsync-dev/irsync/issues/470)).
- When an mdbook upgrade changes the theme picker or the page template.
- When the correctness claim or its conditions change: the landing page,
  `docs/PRODUCT.md` and the correctness page must change together.

## References

- `book/src/contributing/website.md`: how the site is laid out, built,
  checked, deployed, promoted and rolled back.
- `book/src/explanation/correctness.md`: the claim and its evidence.
- `book/src/fileset/introduction.md`: `fileset` for someone who does not
  use irsync.
- `docs/PRODUCT.md` and `docs/DESIGN.md`: the product rules and the look,
  written down in [#264](https://github.com/irsync-dev/irsync/pull/264).
- [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md): the first-use
  story on the site and in the book.
- [ADR-0015](ADR-0015-source-changes-during-sync.md): what irsync does
  when the source changes, which the correctness page reports.
- [ADR-0020](ADR-0020-stress-harness.md) and
  [ADR-0025](ADR-0025-network-fault-testing.md): the test loops the
  correctness page rests on.
- [ADR-0032](ADR-0032-man-pages.md): man pages built from book chapters.
- [ADR-0034](ADR-0034-docs-per-release-channel.md): the book once per
  release channel, and the version switcher.
- [Diátaxis](https://diataxis.fr/): the framework the book's parts follow.
