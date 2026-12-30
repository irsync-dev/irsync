# ADR-0073: Build irsync.org and dist.irsync.org with Zola, and draw blog and book pictures with one tool

- **Status:** Accepted
- **Date:** 2026-12-29
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:site`, `area:book`, `area:ci`
- **Issues:** [#1291](https://github.com/irsync-dev/irsync/issues/1291)
- **Pull requests:** [#1309](https://github.com/irsync-dev/irsync/pull/1309), [#1323](https://github.com/irsync-dev/irsync/pull/1323), [#1327](https://github.com/irsync-dev/irsync/pull/1327)
- **Supersedes:** none as a whole. It ends two points of older records: the
  "no blog" non-goal of [ADR-0026](ADR-0026-website-and-book.md), and "no
  template engine" in decision 1 of [ADR-0063](ADR-0063-project-pages.md).

## Summary

We will build the project's own pages with [Zola](https://www.getzola.org/), a
static site generator that is a single program: one Zola site for irsync.org,
now with a blog, and one for dist.irsync.org, on one shared set of templates.
A new page or post is one Markdown file. The book stays on mdbook. Diagrams in
posts, and charts in posts and in the book, are written as code blocks, and one
tool of ours draws them into the finished pages.

## Context

irsync.org is to grow beyond the book: more static pages, and a blog. The first
post introduces irsync to new users and invites them to test it.

Today each page is a hand-written HTML file in `site/pages/`. `site/build.py`
puts the shared parts in (`site/tools/parts.py`), then the release versions
(`site/tools/versions.py`), then the version switcher (`site/tools/switcher.py`),
compiles the stylesheet with Tailwind, and drops `.html` from links
(`site/tools/pretty_urls.py`). The dist.irsync.org page goes through
`site/tools/dist_page.py`. This has no Markdown, no lists of pages and no feed.

The book draws its diagrams from `d2` blocks at build time, through mdbook-d2.
It has no way to draw a chart. The book is built in two places:
`site/build.py` for the website, and `tools/build-book.py` for the offline book
inside every release (ADR-0051).

Constraints:

- **Staging and production serve the same files.** dev.irsync.org gets each
  push to `main`; irsync.org gets those files, less `dev/`, when someone starts
  the promote job.
- **npm stays away from what we sign.** It never runs next to the packages'
  signing key (ADR-0063), and the offline book is built without it.
- **`docs/PRODUCT.md`** says what the site may claim.

### What we tried

On 2026-12-29, with Zola 0.23.6, vl-convert 1.9.0 and the pinned mdbook, on a
throwaway site:

- Zola writes links between Markdown pages as full addresses starting with its
  one `base_url`. Links written `/fileset/` stay as they are.
- Zola drops the name of a code block's language when it does not know it: a
  `d2` block comes out as `data-lang="plain"`. With an empty grammar file of
  that name (`extra_grammars`), it comes out as `data-lang="d2"`. With
  `error_on_missing_language`, a misspelt language stops the build.
- A Zola component (a reusable piece a post can call) can read a local JSON
  file, so a box in a post can show the current install command.
- `draft = true` keeps a post out of the pages, the list and the feed. A date
  in the future does not.
- vl-convert keeps `var(--ir-aqua)` as a colour in the SVG, and Chrome draws it
  in light and in dark. Colours nobody set stay black or grey.
- vl-convert may load data from any address unless told otherwise, and reads a
  config file from the user's home by default. With `--allowed-base-url` set to
  an address that does not exist, it refuses remote data and exits 1.

### Requirements

- Must: the existing pages keep their addresses and their look, in light and
  dark, on phone and desktop.
- Must: a new static page or post is one Markdown file.
- Must: a post can hold highlighted code, `d2` diagrams and charts, written as
  in the book, and none of them needs a script in the browser.
- Must: the book can hold the same charts, on the website and offline.
- Must: a picture that cannot be drawn stops the build.
- Must: links between pages stay on the host the reader is on. The feed and
  the canonical links (the one official address of a page) name irsync.org.
- Must: `site/build.sh --dist` needs no mdbook, d2, vl-convert or git history.
- Must: a post can name several authors.
- Should: a post can call a "try irsync" box that always shows the current
  install command.

### Out of scope

- The text of the first post and of new pages. Each gets its own issue or pull
  request.
- A redesign, or moving the book off mdbook.
- Moving the book's `d2` diagrams off mdbook-d2.
- Comments, analytics, a newsletter and search on the blog.
- Full mdbook compatibility in posts.

## Options considered

All three use Zola and differ in who draws the pictures. We know of no way for
Zola to run another program during a build.

### Option 1: Draw after the pages are built

Zola and mdbook write the pages with the block's source in them. Then one tool
replaces each block with its drawing, as `switcher.py` and `tidy_diagrams.py`
already change finished pages.

- **Good:** the same tool serves the blog and the book.
- **Good:** errors from Zola name the file the author wrote.
- **Bad:** `zola serve` or `mdbook serve` alone shows a chart's source.
  `site/serve.sh` shows the drawing.
- **Bad:** the tool depends on how Zola and mdbook write a code block. Both are
  pinned, and the tool stops when it does not find what it expects.
- **Cost to build:** one Python tool, two small grammar files.
- **Cost to reverse:** low. Posts and book pages keep their blocks.

### Option 2: Draw before the pages are built

A step rewrites a copy of each Markdown file, with the drawing in place of the
block, and Zola builds the copy.

- **Good:** Zola never sees the blocks, so it needs no grammar files.
- **Bad:** errors name the copy, not the author's file.
- **Bad:** Zola reads its own template syntax inside Markdown, so a drawing or
  a block with `{{` in it can break the page.
- **Cost to build:** about the same, plus finding blocks in Markdown safely.
- **Cost to reverse:** low.

### Option 3: Commit the drawings

Authors run d2 or a chart tool by hand and check in the SVG.

- **Good:** the simplest build.
- **Bad:** drawings drift from their source, and nothing notices.
- **Bad:** every author needs the tools at the right versions, or the same
  source gives another picture.
- **Cost to build:** least.
- **Cost to reverse:** each picture has to be turned back into a block.

### Charts: vl-convert or the Vega packages from npm

Both draw [Vega-Lite](https://vega.github.io/vega-lite/), a way to describe a
chart as data. npm would bring Node into the offline book's build, whose result
ships in signed releases. vl-convert is one program with Vega-Lite built in,
for Linux, macOS and Windows, and can be pinned by hash as d2 is. It wins.

## Decision

We will take option 1: Zola builds the pages, and one tool draws the pictures
into the finished pages. It is the only option that gives posts and the book
the same charts from one piece of code. Points marked *(builder's call)* were
settled while writing this, not asked for by the maintainer.

### 1. Two sites, one set of templates

| Path | What it holds |
| --- | --- |
| `site/theme/` | What both sites share: the templates, the components and the grammar files |
| `site/irsync.org/` | `zola.toml` and `content/` of irsync.org |
| `site/dist.irsync.org/` | `zola.toml` and `content/` of dist.irsync.org |

The folder names are *(builder's call)*. The build makes a working copy of each
site under `target/`, puts `site/theme/` into it as its Zola theme, and runs
Zola there, as it does for the books. We use no symlinks: on Windows they need
extra rights.

The landing page, `/fileset/`, `/filegen/` and the 404 page keep their
hand-made HTML, as templates of their own. Other pages use one plain template
and hold only Markdown. `site/pages/`, `site/parts/` and
`site/tools/parts.py` go, and so does the filling-in half of `dist_page.py`.

dist.irsync.org is still built once per channel, into
`target/site-dist/CHANNEL/`, and `packages.yml` still builds it from `main` in
the job without secrets. Its links go to `https://irsync.org/`, and it loads
its stylesheet, fonts and icon from its own host. It stays a site of one page
for now *(builder's call)*: `packaging/repo_page.py` and `check.py` know only
that page, and a second one means extending both.

`site/tailwind.css` (where it looks for style classes) and `check.py` (where it
looks for `irsync` commands) name the old folders today and move to the new
ones. Neither would complain if that were forgotten.

### 2. The release versions become data

`versions.py` writes the versions into a JSON file in each working copy, and
the templates read it. The markup of a version line moves into a template. The
`<!-- versions:... -->` markers go. The rules for which version shows
(ADR-0034), the `VERSIONS` file and `promotable` stay as they are.
`versions.py` must go on working alone: the promote job checks out only that
file and `site/wrangler.jsonc`.

For dist.irsync.org, the file holds only the channel of that build. So
`--dist` still needs no git history.

The version switcher stays a step after the build, because it needs every book
to be there. `switcher.py` looks only one folder deep for the site's own pages
today, so it learns to find posts too.

### 3. Addresses

- Zola builds irsync.org with `base_url = "https://irsync.org"`, also for
  staging. The feed, the canonical links and the `og:url` lines use it.
- After Zola, a step turns every other link to `https://irsync.org/...` on
  those pages into `/...`, so staging links to staging. It leaves alone the
  links that name irsync.org on purpose: the version switcher, which is put in
  later, the install commands, which are text and not links, and `/chat`.
- Zola writes `sitemap.xml` for the pages outside the book *(builder's
  call)*. We keep our own `robots.txt`, `_headers` and `_redirects`.

### 4. The blog

- `/blog/` lists the posts, newest first. A post is at `/blog/NAME/`, from
  `site/irsync.org/content/blog/NAME.md`.
- Each post names its `title`, `date`, `description` and `authors`, a list. The
  build stops when one is missing. The page and the feed show every author.
- The feed is `/blog/atom.xml`. It holds each post's title, authors, date,
  link and description, not the full text *(builder's call)*: feed readers
  would show the drawings without our colours.
- A component, `try_irsync`, shows the current install command, the beta note
  while there is no stable release, and where to report back: GitHub issues and
  the Discord chat. A post calls it where it wants it.
- The header gets a "Blog" link. Until the first post is published, the blog
  section is a draft and the link is not there, so nobody lands on an empty
  list *(builder's call)*. One setting in `site/theme/` turns the link on for
  both sites. A release may publish the dist page before irsync.org is promoted;
  so promote right after the first post is merged, or that link leads nowhere.
- Code is highlighted at build time, with colours from `site/tokens.json`, in
  light and dark. An unknown language name stops the build.

### 5. Diagrams and charts

- A new tool in `site/tools/` takes finished pages, finds the blocks named
  `vega-lite`, and in Zola's pages also `d2`, and replaces each with an SVG.
- `site/build.py` runs it on Zola's pages and on every book, and
  `tools/build-book.py` on the offline book. mdbook-d2 goes on drawing the
  book's `d2` blocks.
- The colours, fonts and margins of charts come from one config file that uses
  the design tokens (`var(--ir-...)`). It sets every colour, because one left
  out stays black in the dark theme. The rules that repaint `d2` drawings in
  `book/theme/irsync.css` move to a file that the book and the site share.
- **A chart's numbers are in the block.** The tool refuses a chart that names a
  `url` anywhere, and also runs vl-convert with remote data blocked. It always
  passes our config, never the user's own.
- A chart needs a `description`, which becomes its text for screen readers. As
  with diagrams, the text around it says the same in words.
- A picture that cannot be drawn stops the build and names the page.
- vl-convert is pinned at 1.9.0, the newest stable version; 2.0 has only
  release candidates so far.
- The contributor page on the website gets the first chart, as the example.

### 6. Unfinished posts and publishing

- `draft = true` keeps a post off dev.irsync.org and irsync.org.
  `site/serve.sh --drafts` shows it locally. A build with drafts cannot be
  deployed: it carries a marker file, and `check.py` refuses a build that has it.
- Publishing a post is merging it without `draft` and then promoting, as for
  any change to the site. A promote ships everything on `main`. It is refused
  between a version bump and its release, unless started with
  `allow-unpublished`. We accept that for the blog.
- A date in the future does not hold a post back.

### 7. What posts may claim

`docs/PRODUCT.md` gets a section on the blog: posts follow the same rules as the
other pages. A post that gives a measurement says when it was made, with which
version and on what setup, and how to repeat it. A post is dated and is not
rewritten when irsync changes; a correction is marked, and `updated` is set.

`check.py` reads posts like other pages *(builder's call)*:

- **Links** are always checked. When a book page moves, the link in an old post
  is changed to follow it. That does not count as rewriting the post.
- **Flags** in `irsync` commands are checked too. When a flag goes away, an old
  post that shows it gets a line in its header naming the version it was
  written for. The check then skips its commands, and the page shows that
  version to the reader.

### 8. Tools and pins

Zola 0.23.6 and vl-convert 1.9.0 are pinned by version and SHA-256 in
`tools/dev-setup.py`, as mdbook and d2 are. The workflows get them like this:

| Where | Zola | vl-convert | How |
| --- | --- | --- | --- |
| `site.yml` (website and books) | yes | yes | pins of its own, held to `dev-setup.py` by its tests |
| `packages.yml` (the dist page) | yes | no | a new install step |
| `book.yml` (the offline book) | no | yes | `.github/scripts/install-book-tools.py`, which reads `dev-setup.py` |

Where the website and the book can be built:

| | Platforms | What it means |
| --- | --- | --- |
| Must work | Linux x86_64 | CI builds and publishes there |
| Should work | Linux arm64, macOS, Windows x86_64 | `dev-setup` installs the tools; no CI job tests it |
| Not supported | FreeBSD, Windows arm64 | may work, but we do nothing for it |

Every release archive takes the finished book from CI, FreeBSD's included.
Someone who builds one by hand, without `IRSYNC_BOOK_DIR`, builds the offline
book too, and then needs vl-convert as they need mdbook and d2 today. Without
it, the build stops, says so and names `IRSYNC_BOOK_DIR`; it never leaves a
chart out.

## Consequences

### What gets better

- A page or a post is one Markdown file.
- The header, footer and head stay in one place for both sites.
- The book gets charts, online and offline.
- Two home-made steps go: the part markers and the version markers.

### What gets worse, or harder

- Two more pinned programs to keep up to date.
- Zola is young: 0.22 replaced its highlighter and 0.23 removed shortcodes. An
  upgrade can mean work on the templates.
- GitHub, `mdbook serve` and the man pages show a chart's source.
- There are no downloads of Zola or vl-convert for FreeBSD or Windows on arm64.
  FreeBSD has a port of Zola, but vl-convert needs V8, a JavaScript engine with
  no ready-made files for FreeBSD. So once the book has its first chart, the
  site and the offline book can no longer be built there.

### Risks

- **The pages change by accident in the move.** We compare screenshots before
  and after (see below).
- **A link to irsync.org slips into staging, or a feed link loses its host.**
  `check.py` learns to check both. Today it reads only the links in `.html`
  files, not the feed or `og:url`.
- **vl-convert guesses text widths with its own fonts.** Labels could overlap in
  Barlow. We look at the example chart at phone and desktop width.
- **An untested point:** highlight colours taken from `tokens.json`. We tried
  only Zola's built-in themes. If its theme files cannot carry our colours, the
  site's stylesheet sets them on the classes Zola writes.

## Impact

- **Users:** a blog and a feed on irsync.org. Nothing changes in irsync.
- **Wire protocol:** None.
- **Stored state:** None.
- **Security:** npm runs where it does today and nowhere new. vl-convert runs in the job
  that builds the offline book. That job has no secrets, but its result ships in
  releases, so the program is pinned by hash and may not load anything.
- **Platforms:** None for irsync. Building the site and the offline book is not
  supported on FreeBSD and Windows on arm64 (decision 8).
- **Dependencies:** Zola (EUPL-1.2) and vl-convert (BSD-3-Clause), both build
  tools that we do not ship.
- **Performance:** the test site built in under 0.1 seconds.
- **Documentation:** `book/src/contributing/website.md`, `releasing.md`,
  `build-pipeline.md`, `docs/DESIGN.md` and `docs/PRODUCT.md`.

## Implementation

Three pull requests, stacked:

1. **Zola for the existing pages.** Both sites, the versions as data, the link
   step, the pins and the docs. Nothing a visitor can see changes.
2. **Charts and diagrams.** The drawing tool, vl-convert, both book builds and
   the example chart.
3. **The blog.** The list, the post page, the feed, the `try_irsync` box,
   drafts, and the sections in `docs/PRODUCT.md` and `docs/DESIGN.md`. No
   auto-merge: the maintainer reads those sections first.

### How we will know it works

- Screenshots of every existing page, dist.irsync.org included, before and
  after step 1: light and dark, at 390, 768 and 1280 px, with no difference.
- `site/tools/check.py` passes on the whole build, with the feed's links and the
  canonical links checked too.
- Tests for the drawing tool: a block from Zola and one from mdbook, two
  drawings on one page, a broken block, a chart with a `url`, and a chart
  without a `description`.
- A test site with a finished post and a draft: the finished one is in the list
  and the feed, with two authors, and has the version switcher. The draft is in
  neither.
- The offline book opens from disk with its chart drawn, and
  `site/build.sh --dist` runs without mdbook, d2 and vl-convert.

### When to revisit

- When posts come out often enough that waiting for a promote hurts.
- When a Zola upgrade costs more than the templates save.
- When vl-convert 2.0 is stable.

## References

- [ADR-0026](ADR-0026-website-and-book.md): the site and the book; its rule
  against marketing gloss still holds.
- [ADR-0034](ADR-0034-docs-per-release-channel.md): which versions show, and the
  switcher.
- [ADR-0051](ADR-0051-ship-the-book-offline.md): the offline book.
- [ADR-0063](ADR-0063-project-pages.md): one look for the project's pages.
- [Zola's documentation](https://www.getzola.org/documentation/).
- [vl-convert](https://github.com/vega/vl-convert).
