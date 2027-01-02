# This website

irsync.org has two parts, built from this repository into one directory: a
landing page at `/` and this book. The book is there several times, once
per release channel: see [The books](#the-books). The book as on `main`
lives on [dev.irsync.org/dev/](https://dev.irsync.org/dev/), which is
deployed on every push to `main` that touches the site, the book or what
the site check reads; irsync.org holds the releases and changes only when
someone promotes.

## Layout

| Path | What it holds |
| --- | --- |
| [`site/irsync.org`](../../../site/irsync.org) | The site's own pages, as a [Zola](https://www.getzola.org/) site: its settings (`zola.toml`) and one Markdown file per page in `content/` (see [The pages](#the-pages)). |
| [`site/theme`](../../../site/theme) | What irsync.org and dist.irsync.org share: the templates, with the lines of the `<head>`, the header and the footer. |
| [`site/chart-fonts/`](../../../site/chart-fonts) | The fonts in which vl-convert measures the labels of [charts](#charts). Not deployed. |
| [`site/dist.irsync.org`](../../../site/dist.irsync.org) | The page at dist.irsync.org, a Zola site of its own on the same templates (see [The page at dist.irsync.org](#the-page-at-distirsyncorg)). |
| [`site/favicon.svg`](../../../site/favicon.svg), [`robots.txt`](../../../site/robots.txt), [`_headers`](../../../site/_headers), [`_redirects`](../../../site/_redirects), [`install.sh`](../../../site/install.sh), [`install.ps1`](../../../site/install.ps1) | The files served next to the pages, copied as they are. |
| [`tailwind.css`](../../../site/tailwind.css) | The pages' stylesheet: the Tailwind CSS and daisyUI source that the build compiles into `style.css`. |
| [`package.json`](../../../site/package.json), [`package-lock.json`](../../../site/package-lock.json) | The npm packages the stylesheet is built with, pinned. Not deployed. |
| [`tokens.json`](../../../site/tokens.json) | The design tokens of the landing page and the book: colours, font stacks, text sizes, radius. |
| [`site/tools/`](../../../site/tools) | [`pages.py`](../../../site/tools/pages.py) (see [The pages](#the-pages)), [`posts.py`](../../../site/tools/posts.py) (see [Writing a post](#writing-a-post)), [`draw_blocks.py`](../../../site/tools/draw_blocks.py) (see [Charts](#charts)), [`gen_tokens.py`](../../../site/tools/gen_tokens.py) (tokens to CSS), [`strip_font_link.py`](../../../site/tools/strip_font_link.py) (see [Building](#building)), [`tidy_diagrams.py`](../../../site/tools/tidy_diagrams.py) (see [Diagrams](#diagrams)), [`versions.py`](../../../site/tools/versions.py) (see [The release versions](#the-release-versions)), [`label_book.py`](../../../site/tools/label_book.py) (see [The books](#the-books)), [`check.py`](../../../site/tools/check.py) (the checker) and their tests. Not deployed. |
| [`build.py`](../../../site/build.py), [`serve.py`](../../../site/serve.py), [`deploy.py`](../../../site/deploy.py) | Build, serve locally and deploy, each started by its `.sh` (or, on Windows, `.cmd`) stand-in, which runs it under uv (see [The scripts](setup.md#the-scripts)). Not deployed. |
| [`wrangler.jsonc`](../../../site/wrangler.jsonc) | The settings both Cloudflare Workers are deployed with. Not deployed. |
| [`site/github/`](../../../site/github) | The org avatar and the repo's social preview on GitHub, with their sources (see [The pictures on GitHub](#the-pictures-on-github)). Not deployed. |
| [`book/`](../../../book) | The mdbook: [`book.toml`](../../../book/book.toml), the pages in [`book/src/`](../../../book/src), theme overrides in [`book/theme/`](../../../book/theme) ([`irsync.css`](../../../book/theme/irsync.css); [`drawings.css`](../../../book/theme/drawings.css), the look of diagrams and charts, which the site's own pages use too; [`picker.js`](../../../book/theme/picker.js), which trims the theme picker; [`home-link.js`](../../../book/theme/home-link.js), which links the title to the landing page; [`a11y.js`](../../../book/theme/a11y.js), which adds the skip link; [`theme/favicon.svg`](../../../book/theme/favicon.svg), the same icon as the landing page's). |

## The design tokens

[`tokens.json`](../../../site/tokens.json) holds the design of both the landing page and the book:
every colour (light and dark), font stack, text size and corner radius.
Edit it here. The build turns it into CSS custom properties named `--ir-*`,
in two git-ignored files:

- `site/tokens.css`, which [`tailwind.css`](../../../site/tailwind.css) imports: light on `:root`,
  dark under the system's dark setting.
- `book/theme/tokens.css`, keyed on the theme class mdbook puts on
  `<html>`: Light and Rust take the light values, Coal, Navy and Ayu the
  dark ones.

A few colours are for the book only (`warn-ink`, `danger-ink` and the
`-soft` tints); their `usage` says so. [`test_gen_tokens.py`](../../../site/tools/test_gen_tokens.py)
pins the landing page's colours and checks that text colours are readable
(4.5:1) on the grounds they are used on. Changing a landing page colour
means changing that test too, on purpose.

## The landing page design

The landing page is styled with [Tailwind CSS](https://tailwindcss.com/)
and [daisyUI](https://daisyui.com/), from [`tailwind.css`](../../../site/tailwind.css). Its look comes
from network cabling: deep navy ink, aqua (the jacket colour of multimode
fibre) for the route through the steps and for every link and button, and
single-mode yellow kept for the beta warning only.

- **Colours** come from [`tokens.json`](../../../site/tokens.json) (see [The design
  tokens](#the-design-tokens)), light first and swapped for dark by the
  system setting. One daisyUI theme, `irsync`, refers to them, so it needs
  no dark twin. Colours with no daisyUI name are Tailwind colours of their
  own: `muted`, `aqua`, `link`, `signal`, `on-signal` and the `term`
  colours of the command strips. Write `text-muted` or `bg-base-200`, not
  a raw colour.
- **Type** is three families, all shipped as web fonts, Latin only.
  [Barlow](https://github.com/jpt/barlow) (`font-display`), a typeface
  modelled on road signs, for the headline, buttons, the header and the
  footer, in regular (400) and semibold (600); its narrower Barlow Semi
  Condensed (`font-condensed`), in semibold for the labels in running
  text, at the size of the text around them ("No open ports.", "Beta."),
  and for the step headings, and in regular (400) for the release
  versions.
  [Atkinson Hyperlegible Next](https://github.com/googlefonts/atkinson-hyperlegible-next)
  (`font-body`) for running text: it was made for readers with low vision
  and keeps `I`, `l` and `1` apart. And
  [JetBrains Mono](https://www.jetbrains.com/lp/mono/) (`font-mono`) for
  commands. The stacks and the text sizes are in [`tokens.json`](../../../site/tokens.json). Text
  sizes are the named steps `text-display`, `text-heading`, `text-lede`,
  `text-body`, `text-small` and `text-label`; inline code is 0.9 of the
  text around it (`code` in the scale, in `em`).
- **The route.** The steps under Get started are stations on one aqua line
  (the `station` utility); keep it for content that really is a sequence.

## The pages

[Zola](https://www.getzola.org/documentation/), a static site generator,
builds the pages outside the books: it puts Markdown files into templates.
There are two Zola sites, [`site/irsync.org`](../../../site/irsync.org) and
[`site/dist.irsync.org`](../../../site/dist.irsync.org). Both use the templates in
[`site/theme`](../../../site/theme), so the head, the header and the footer are written once.
Why it is built this way is in
[ADR-0073](../../../docs/adr/ADR-0073-zola-sites.md).

**To add a page,** write `site/irsync.org/content/NAME.md`. It is served at
`/NAME/`:

```markdown
+++
title = "The page's title"
description = "One sentence, for search engines and link cards."
+++
The text, in Markdown.
```

The lines between the `+++` are the page's settings. A page without a
`template` line gets [`page.html`](../../../site/theme/templates/page.html), which shows its title and its text.
The landing page, `fileset` and `filegen` have a layout of their own: their
Markdown file holds only the settings, and the page itself is the template it
names, such as [`index.html`](../../../site/theme/templates/index.html). The 404 page is
[`404.html`](../../../site/theme/templates/404.html).

**Links.** Link to another page as `[fileset](@/fileset.md)`, and to the book
as `[Known limitations](/book/reference/limitations)`. Zola gives a link of the
first kind its full address, `https://irsync.org/fileset/`. Staging serves the
same files, so the build makes it `/fileset/` (`local_links` in
[`pages.py`](../../../site/tools/pages.py)). The canonical link, the link card's address and
`sitemap.xml` keep the full one, also on staging.

**The templates.** [`base.html`](../../../site/theme/templates/base.html) is the frame of every page, and the parts it
includes are in [`site/theme/templates/parts`](../../../site/theme/templates/parts). A part writes a link to the site as
`{{ config.extra.root }}book/` and a file the page loads as
`{{ config.extra.assets }}style.css`, because the two sites are served from
different hosts; both values are in each site's `zola.toml`. The header marks
the page the reader is on with `aria-current="page"`.
[`copy-script.html`](../../../site/theme/templates/parts/copy-script.html) gives each command on a terminal strip its
copy button.

The build ([`pages.py`](../../../site/tools/pages.py)) runs Zola on a copy of each site under
`target/site-zola/`, with `site/theme/` in it as its theme and the release
versions in `versions.json`. So `zola serve` does not work in `site/` itself:
look at the pages with `site/serve.sh`. A broken `@/` link, or a page that
would replace another file of the build, stops the build.

### Writing a post

The blog is at `/blog/`, a post at `/blog/NAME/`. A post is one Markdown
file, `site/irsync.org/content/blog/NAME.md`. With pictures, make it a
folder instead: `NAME/index.md`, and the pictures next to it.

```markdown
+++
title = "The post's title"
date = 2027-01-15
description = "One or two sentences, for the list, the feed and link cards."
authors = ["Ada Example", "Bob Example"]
draft = true
+++
The text, in Markdown.

{{ <try_irsync /> }}
```

1. **Write it** with `draft = true`, and look at it with
   `site/serve.sh --drafts`. What a post may claim is in
   ["The Blog" in `PRODUCT.md`](../../../docs/PRODUCT.md).
2. **Finish it.** Set the date to the day it comes out, and take out
   `draft = true`. The build stops when the title, the date, the description
   or the authors are missing. For the first post, also turn the blog on (below).
3. **Merge it.** It is then on [dev.irsync.org](https://dev.irsync.org/).
4. **Promote** (see [Promoting to irsync.org](#promoting-to-irsyncorg)). This
   publishes the post, with everything else on `main`. Between a version bump
   and its release the promote is refused.

A date in the future does not hold a post back; only `draft = true` does. A
draft can be merged: it is on neither site.

What a post can hold:

- **The "Try irsync" box:** `{{ <try_irsync /> }}` on a line of its own. It
  shows the install commands, the beta note while there is no stable release,
  and where to report back. The commands are those of the current release, in
  an old post too. The box is [`try-irsync.html`](../../../site/theme/templates/components/try-irsync.html).
- **Code,** in a block that names its language, such as ` ```sh ` or
  ` ```rust `. The build colours it, from the [design tokens](#the-design-tokens)
  (`code_theme` in [`pages.py`](../../../site/tools/pages.py)). A language Zola
  does not know stops the build.
- **[Diagrams](#diagrams) and [charts](#charts),** as in the book.

**Later changes.** A post is not rewritten when irsync changes. For a
correction, change the text, mark it there, and add `updated = 2027-02-01` to
the settings. When a flag that a post shows goes away, the
[checker](#the-checker) fails. Then add these lines at the end of the settings:

```toml
[extra]
written_for = "0.1.0-beta.11"
```

The checker then skips the post's commands, and the page tells the reader
which version it was written for.

**The feed** is `/blog/atom.xml`: each post's title, link, date, authors and
description, not its text. The blog's pages point feed readers to it.

**Turning the blog on.** Until the first post is out, the blog is a draft
itself, and the header has no "Blog" link. With the first post, take
`draft = true` out of
[`_index.md`](../../../site/irsync.org/content/blog/_index.md) and set
`blog = true` in [`theme.toml`](../../../site/theme/theme.toml); the build
stops when only one of them is done. The link is also on dist.irsync.org, which
the next release updates. So promote soon after the merge, or that link
leads nowhere.

### The page at dist.irsync.org

[`dist.html`](../../../site/theme/templates/dist.html) is the page of the apt and dnf repositories. It is served
from another host, so its links start at `https://irsync.org/`, and its
stylesheet, fonts and icon sit next to it. The build runs Zola once per
channel, with that channel's apt line and dnf file and the beta badge and note
for a beta or an alpha.
`site/build.sh` puts the copies in `target/site-dist/CHANNEL/`, next to
the site, and `site/build.sh --dist` builds only them, without the
books. `check.py --dist target/site-dist` checks their links to irsync.org
against the build. How the release puts the page online is in
"The page at dist.irsync.org" in [Releasing](releasing.md). The release takes
this one page only: a second one needs a change to
[`repo_page.py`](../../../packaging/repo_page.py) too.

## The release versions

On the line of the "Install" heading, the landing page shows the current
irsync versions, one per release channel: the channel, the version and its
date. They are for someone who has irsync already and wants to know
whether to install again. Each version is a button that copies the install
command of its channel. The channel's name links to that channel's book
(`stable/`, `beta/`, `alpha/`), and the date to the release on GitHub.

Of each channel only the newest version counts. Then:

- The stable is shown.
- The beta is shown if it is newer than the stable.
- The alpha is shown if it is newer than the stable and the beta, even a
  beta that is itself not shown.

| Newest stable / beta / alpha | Shown |
| --- | --- |
| none / 0.1.0-beta.5 / 0.1.0-alpha.4 | beta |
| 0.1.0 / 0.1.0-beta.7 / 0.1.0-alpha.4 | stable |
| 0.1.0 / 0.2.0-beta.1 / 0.2.0-alpha.3 | stable, beta |
| 0.1.2 / 0.2.0-beta.1 / 0.3.0-alpha.1 | stable, beta, alpha |

The first one shown is the main version. The install commands on the page
install it. The curl command ends in `| sh` for a stable, and in
`| sh -s -- --beta` or `| sh -s -- --alpha` otherwise. The Windows command
is `irm https://irsync.org/install.ps1 | iex` for a stable, and otherwise
the script-block form that ends in `-Beta` or `-Alpha`. The "beta" badge in
the header and the yellow note under the steps show only while there is no
stable release, and name the main version's channel.

[`versions.py`](../../../site/tools/versions.py) works this out when the site is built, from git.
The page looks nothing up in the browser.

- A published release is its `v*` tag. GitHub creates the tag when the
  release is published.
- A release that is being built is the version in [`Cargo.toml`](../../../Cargo.toml), on the
  checked-out commit and on every `origin/release-X.Y` branch, when no tag
  has it yet. So a build of the site shows a release as soon as `main` or
  `release-X.Y` holds its version.
- The date is the day of the commit the tag points at, as `git log` shows
  it. For a release that is being built, it is the day its version came
  onto the branch.

The build hands the versions to the templates as `versions.json` (`data` in
[`versions.py`](../../../site/tools/versions.py)), and a template reads it:

```text
{% set v = load_data(path="versions.json") %}
curl ... https://irsync.org/install.sh | {{ v.main.tail }}
```

`v.main` is the main version: its `channel` and `version`, the end of the
install command (`tail`), the Windows install command (`ps`), and
`prerelease`, true for a beta or an alpha: the badge and the yellow note show
only then. With a stable release, a plain line says instead that things may
still change, but stay backward compatible. `v.shown` lists the version lines. A `cargo install` command names the
version (`@{{ v.main.version }}`), because cargo picks no beta on its own.

The build stops with an error when the checkout has no release tags. Fetch
them with `git fetch --tags`.

## The books

The site holds the book five times, so that someone who runs a release
reads the documentation of that release:

| Path | Which book |
| --- | --- |
| `/book/` | The main version: the one the install command on the landing page installs |
| `/stable/` | The newest stable release |
| `/beta/` | The newest beta |
| `/alpha/` | The newest alpha |
| `/dev/` | The working tree: `main` on the site, your edits when you build locally |

The build holds all five, and dev.irsync.org serves them all. irsync.org
serves all but `/dev/`: the promote leaves it out. So the dev book is
always `https://dev.irsync.org/dev/`, up to date with `main` within
minutes of a push, and irsync.org changes only when someone promotes, at a
release or for a change to the landing page.

A channel's book is there whenever the channel has a version, also when the
landing page hides that version as obsolete. A channel with no version has
no directory. `/book/` is a full copy of its channel's book, not a
redirect.

The versions come from git, as for the landing page ([`versions.py`](../../../site/tools/versions.py)). Each
book is built from the pages ([`book/src`](../../../book/src)) of its version's commit: the tag
of a published release, or the branch tip of a release that is being built.
Everything else is today's: [`book.toml`](../../../book/book.toml), the theme, mdbook. So an old
book has the current look.

The build makes a working copy of each book under `target/site-books/` and
never changes [`book/`](../../../book) itself. [`label_book.py`](../../../site/tools/label_book.py) labels the copy:

- The title page says which version it documents, under its heading.
- "Edit this page" is only in `/dev/`. A released page cannot be edited at
  its tag.
- mdbook's `site-url` is the book's own path.
- The title in the menu bar says where the book was built from, after an
  aqua dot: `main@b5618f4` for `/dev/` (the branch checked out and the
  commit; the commit alone when no branch is), `release-0.1@v0.1.0-beta.7`
  for a release (its release branch and its tag). Each part links to that
  branch, commit or tag on GitHub. [`label_book.py`](../../../site/tools/label_book.py) writes them into the
  copy's `theme/source.js`, which [`home-link.js`](../../../book/theme/home-link.js) reads.
- Links to files of the repository point at the book's own version on
  GitHub (see [Linking to the source](#linking-to-the-source)).

The build stops with an error when a version's commit has no [`book/src`](../../../book/src),
when its title page does not start with a heading, or when a page links to
a file of the repository that is not in that version.

### Linking to the source

A page that names a file or a directory of the repository links to it
with a relative path from the page up to the top of the repository, as
GitHub reads it:

```markdown
The codec is [`delta.rs`](../../../crates/irsync-engine/src/delta.rs).
```

From `book/src/contributing/`, that is three `../`; from a page directly in
`book/src/`, two. The link text is the shortest path that is unique on the
page: `delta.rs` alone, `tests/delta.rs` when the page also names
`src/delta.rs`, and always with its directory for `lib.rs` and `mod.rs`
(`common/mod.rs`). A directory keeps its whole path.

[`label_book.py`](../../../site/tools/label_book.py) turns each such link into a link to GitHub at the
book's version: the tag for a release (`blob/v0.1.0-beta.7/…`), the commit
for `/dev/`, `main` when the commit is not known. It checks each path
against that version, the working tree for `/dev/`, and stops the build on
one that is missing, that climbs above the top of the repository, or that
has a `.` or `..` in it. Links between pages, code spans and fenced blocks
are left alone. On GitHub the same links work as they are.

The chapters the man pages are built from (see [`build-man.py`](../../../tools/build-man.py))
name files without links: a man page cannot follow them.

Once mdbook has built all of them, [`switcher.py`](../../../site/tools/switcher.py) adds the
version switcher to the top bar of every page: a button with the book's
channel (`Beta`), which opens the list of the books, Stable, Beta and Alpha
with their versions (those that exist), then Dev with the commit it was
built from (`irsync@a3cdcd6`), so a glance at dev.irsync.org tells whether
a merge is live. `/book/` is not in the
list; there, the channel it copies is ticked. Each link is written for the
page it is on: the same page in the other book if that book has it, else
that book's title page. Each names the site that serves its book: Stable,
Beta and Alpha link to `https://irsync.org/…`, Dev to
`https://dev.irsync.org/dev/…`, from either site. So the dev book always
opens on dev.irsync.org, and a release book on irsync.org. [`check.py`](../../../site/tools/check.py)
checks every one of these links against the build, like any other link. [`switcher.js`](../../../book/theme/switcher.js) only opens and closes the list, and
keeps the `#anchor` when the link stays on the same page. A plain
`mdbook build book` or `mdbook serve book` has no switcher.

The site's own pages (the landing page, the 404 page and the tool pages,
all in [`site/irsync.org/`](../../../site/irsync.org)) have the same switcher in their header, in
parentheses after "Documentation". [`switcher.py`](../../../site/tools/switcher.py) writes it between the
`<!-- switcher -->` markers in the header ([`header.html`](../../../site/theme/templates/parts/header.html)) of every page of the
build outside the books that has them, with links to each book's title
page and the main version's channel ticked, as in `/book/`. The build
copies [`switcher.js`](../../../book/theme/switcher.js) to the site's root, and each page loads it with the
[`switcher-script.html`](../../../site/theme/templates/parts/switcher-script.html) part. dist.irsync.org has no books, so its page has no switcher.

Each of these pages remembers the book picked there for the browser tab
(`sessionStorage`). Back on the page, the button names that book, it is
ticked, and "Documentation" opens it. The page's other links into the book
stay on `/book/`: the build checks them against that book only, and
another book may not have those pages.

The build also writes `VERSIONS` next to `BUILD`: one line per book, with
its path, version, commit and `published` or `unpublished` (a release that
is being built). The `dev` line has no version (`-`). Its commit is the one
the site was built from, the same as in `BUILD`, and its last field is the
branch that was built, `main` on staging.
`https://dev.irsync.org/VERSIONS` shows what staging holds. The promote reads it (see
[Promoting to irsync.org](#promoting-to-irsyncorg)).

### The offline book

Every release archive also carries the book, to read without a network, in
`doc/book/` ([ADR-0051](../../../docs/adr/ADR-0051-ship-the-book-offline.md)).
[`tools/build-book.sh [--platform unix|windows] OUTDIR`](../../../tools/build-book.py)
builds it into `OUTDIR/book/`, with a `book.json` that names its version,
platform and commit. It is the same book as on the site, with these
differences:

- the man pages are inside it, under `man/`, as pandoc builds them
  (`tools/build-man.sh --format book`) for that platform;
- no version switcher, no print page, no "edit this page" links, and the
  web fonts are left out, so it opens from `file:///`;
- the logo links to `https://irsync.org/`, and links to the repository go
  to GitHub at the release's tag, as on the site.

[`book.yml`](../../../.github/workflows/book.yml) builds the Unix and the
Windows book once, on Linux, for every release build, which takes it
through `IRSYNC_BOOK_DIR`. To look at it, open `OUTDIR/book/index.html` in
a browser.

It takes the version from `packaging/dist/dist.toml` and the commit from
git. `--version VERSION` and `--commit COMMIT` (the full 40 characters)
name them instead, for a book of another version, or where there is no git
checkout, such as an unpacked source archive. Without git, give the man
pages' date too, as `IRSYNC_MAN_DATE=YYYY-MM-DD`, and the links to the
repository are checked against the files on disk:

```sh
IRSYNC_MAN_DATE=2026-12-19 tools/build-book.sh --version 0.1.0 \
    --commit 0123456789abcdef0123456789abcdef01234567 OUTDIR
```

### Linking from the landing page

The landing page is built from `main`, and `/book/` from a release. Link
to `book/…` as before. If the released book does not have the page or the
heading yet, the checker fails and names the link. Then link to
`https://dev.irsync.org/dev/…` until the release has it, or wait for the
release. Never link to `dev/…` from outside the dev book: irsync.org has
no `/dev/`, and the checker refuses such a link.

The contributor guide is linked at `https://dev.irsync.org/dev/`, from the
landing page's footer and from [`CONTRIBUTING.md`](../../../CONTRIBUTING.md): contributors work on
`main`.

## Building

The build needs Zola (for [the pages](#the-pages)), mdbook, mdbook-d2 and d2
(for the [diagrams](#diagrams)), vl-convert (for the [charts](#charts)),
Python 3 and Node.js with npm. It reads the release versions from git, so it
needs a checkout with the release tags. Zola, mdbook, d2 and vl-convert must
be the versions CI builds the site with, so the pages come out the same everywhere;
the build stops on any other. [`dev-setup.sh`](../../../tools/dev-setup.sh) installs those versions:

```sh
site/build.sh
```

It works on Linux, macOS and x86_64 Windows. CI builds on x86_64 Linux only.
FreeBSD and Windows on arm64 have no download of Zola or vl-convert, and
building the site or the offline book is not supported there.

It empties `target/site/`, generates the token CSS for both, builds the
books into `target/site/book/`, `target/site/beta/` and so on, copies the files served next to the pages into `target/site/`,
builds [the pages](#the-pages) with the release versions in them
and compiles [`tailwind.css`](../../../site/tailwind.css) into `target/site/style.css`. Tailwind
keeps only the classes that the templates and the pages use. The
Tailwind CLI, daisyUI and the fonts (`@fontsource/barlow`,
`@fontsource/barlow-semi-condensed`, `@fontsource/atkinson-hyperlegible-next`
and `@fontsource/jetbrains-mono`) come from `site/node_modules/` (git-ignored);
the build runs `npm ci` there first when it is missing or older than
[`package-lock.json`](../../../site/package-lock.json). To move to newer versions, change them in
[`package.json`](../../../site/package.json) and run `npm install` in [`site/`](../../../site), which updates the lock
file.

The build copies the WOFF2 files that the stylesheets name, ten in all,
and the licence of each of the three families (the SIL Open Font
License, which must ship with the fonts; Barlow's one file covers
Barlow Semi Condensed too) into `target/site/fonts/`. They are the only font files on
the site. The book shares them: [`irsync.css`](../../../book/theme/irsync.css) loads them from
`../../fonts/`, the site's `fonts/`. A bare `mdbook serve` has no `fonts/`
and falls back to the next faces in each stack. The empty
[`fonts.css`](../../../book/theme/fonts/fonts.css) keeps mdbook from copying its own web fonts,
and the build removes that stylesheet and its link from every book page.
To use another weight or style, add its `@font-face` rule, the file to
the copy list in [`build.py`](../../../site/build.py), and, for the landing page, a preload
link if it shows on the first screen.

### Addresses without `.html`

Cloudflare serves a page `x.html` at the address `x`, and answers `x.html`
with a redirect to `x`; `dir/index.html` is served at `dir/`. mdbook writes
every link with `.html` and has no setting for it, so each click in the
book cost a redirect. So the last step of the build, [`pretty_urls.py`](../../../site/tools/pretty_urls.py), drops
`.html` from every link inside the site: in the pages (the landing page
too), in each book's sidebar script (`toc-HASH.js`) and in its search index
(`searchindex-HASH.js`). The files keep their names. Write links in
the pages and the book's pages with `.html` (or `.md`) as before;
the build rewrites them. If a newer mdbook writes the sidebar script or the
search index so that the tool finds no link in it, the build stops.

`site/build.sh OUT` builds into `OUT` instead; `OUT` must be under `target/`,
because the build deletes it first. The check is on the resolved path, so a
`target/` that is a symlink to somewhere outside the checkout is refused too.

## The book's look

The book takes the landing page's design from the same tokens:
[`irsync.css`](../../../book/theme/irsync.css) maps mdbook's variables onto them. Running text
is in Atkinson Hyperlegible Next, headings and the book's controls (sidebar,
menu bar, search) in Barlow, code in JetBrains Mono; bold is semibold (600),
the weight that ships. mdbook sets the root font size to
62.5%, so the token sizes, in `rem`, are multiplied by `--ir-book-rem`
(1.6). Page titles use the landing page's `heading` size.

The theme picker offers Auto (follow the system setting, the default),
Light and Dark; [`picker.js`](../../../book/theme/picker.js) removes Rust, Coal and Ayu and
shows Navy as Dark. A reader who chose one of the removed themes earlier
still gets the light or dark look.

The book's title in the menu bar ("irsync", the same in every book) links
to the landing page at
`/`, as the landing page's own "irsync" links home; mdbook has no setting
for this, so [`home-link.js`](../../../book/theme/home-link.js) adds the link. A click on the bar
around the title still scrolls to the top. A bare `mdbook serve` has no
landing page, so the link leads nowhere there. The same script stops the
title being a heading (mdbook makes it an `h1` beside the page's own). The
title is the size of the version picker. After it, behind an aqua dot and
in the title's colour at regular weight, come the links to where the book
was built from (see [The books](#the-books)); a bare `mdbook serve` has
none, and a screen narrower than 520px shows only "irsync". The mark before
the title is the favicon's ([`theme/favicon.svg`](../../../book/theme/favicon.svg)), drawn in [`irsync.css`](../../../book/theme/irsync.css) as a mask
in the theme's aqua; the landing page and the 404 page have the same mark
as inline SVG before their "irsync".

Running text is at most 35em wide, about 75 characters a line; code blocks
and tables use the full 750px, which holds an 80-column line of code.

[`a11y.js`](../../../book/theme/a11y.js) adds two things for keyboard users: a "Skip to
content" link as the first stop of the Tab key, before the chapters in the
sidebar, and a place in the Tab order for every code block and table that
scrolls sideways. On a touch screen the chapter links and the bar's
controls are 44px targets.

The version switcher (see [The books](#the-books)) reads like the bar's
other controls, and its list looks like the theme list ([`irsync.css`](../../../book/theme/irsync.css),
`#irsync-book-toggle` and `#irsync-book-list`). On the landing page,
the button reads like the header's links ([`tailwind.css`](../../../site/tailwind.css)).

## Diagrams

A page draws a diagram from a ` ```d2 ` block, written in the
[D2 language](https://d2lang.com/tour/intro). The block below is drawn
from these lines:

````markdown
```d2
direction: right
page: "page.md\nwith a d2 block"
mdbook-d2
d2
html: "the page,\nwith an SVG drawing"
page -> mdbook-d2: mdbook hands it the book
mdbook-d2 -> d2: each d2 block
d2 -> mdbook-d2: SVG
mdbook-d2 -> html: mdbook writes it
```
````

```d2
direction: right
page: "page.md\nwith a d2 block"
mdbook-d2
d2
html: "the page,\nwith an SVG drawing"
page -> mdbook-d2: mdbook hands it the book
mdbook-d2 -> d2: each d2 block
d2 -> mdbook-d2: SVG
mdbook-d2 -> html: mdbook writes it
```

[mdbook-d2](https://github.com/danieleades/mdbook-d2), an mdbook
preprocessor (a program mdbook runs on the pages before it writes them),
hands each block to [d2](https://github.com/terrastruct/d2) and puts the
SVG it gets back into the page. The drawing is part of the HTML, so it
needs no script in the browser, and search and the reader's zoom work on
it as on the rest of the page. [`book.toml`](../../../book/book.toml) turns it on, under
`[preprocessor.d2]`, with `fail-on-error = true`: a diagram that d2 cannot
draw stops the build, with d2's message, instead of leaving a gap in the
page.

Both tools are pinned in [`site.yml`](../../../.github/workflows/site.yml)
(`MDBOOK_D2_VERSION`, `D2_VERSION`) and checked against SHA-256s there and in
[`dev-setup.py`](../../../tools/dev-setup.py), as mdbook is. d2 is held to its version,
because another version lays out the same diagram differently. mdbook-d2
prints no version, so `dev-setup.sh` installs it when it is missing and
takes any copy it finds; to replace an older one, delete it and run
`dev-setup.sh` again. CI always installs the pinned one.

What to know when you draw one:

- d2 draws in its own colours, but marks each colour with a class named
  after its place in d2's theme (`fill-N1`, `stroke-B1` and so on).
  [`drawings.css`](../../../book/theme/drawings.css), which the book and the site's
  own pages share, repaints those classes
  with the [design tokens](../../../docs/DESIGN.md), so a drawing follows the
  book's light and dark themes like the rest of the page. The text is
  Barlow. d2 measures it in its own font, which is about as wide, and
  puts that font into each drawing;
  [`tidy_diagrams.py`](../../../site/tools/tidy_diagrams.py) takes it out
  after the build, since the page never uses it.
- Colour comes from classes, never from the diagram itself: a
  `style.fill` or `style.stroke` stays the same in the dark theme, where
  it no longer fits. Give the line or box the data takes `class: route`
  (aqua), and a box that stands out `class: aqua-soft` (the outcome you
  want), `warn-soft` (slow or costly) or `danger-soft` (stops or is
  refused). A class needs no `classes:` block in the diagram.
- d2 leaves a margin of 10 of its pixels around each drawing, not its
  usual 100: [`build.py`](../../../site/build.py) sets `D2_PAD` for it.
  A bare `mdbook build` draws the wide margin.
- A drawing keeps its natural size, and one wider than the text shrinks
  to fit. mdbook-d2 gives a drawing no width, so the browser would stretch
  a narrow one, text and all, to the width of the text;
  [`tidy_diagrams.py`](../../../site/tools/tidy_diagrams.py) writes it in after the build.
- Start a new diagram with `vars: { d2-config: { layout-engine: elk } }`.
  ELK, one of d2's layout engines, draws straight lines with square bends.
  Leave it out of a diagram built on a grid (`grid-rows`,
  `grid-columns`): ELK sets the grid's rows side by side and runs the lines
  through the boxes.
- Say the same in words next to it, so the page still makes sense without
  the drawing. [`docs/DESIGN.md`](../../../docs/DESIGN.md), under
  "Diagrams", has the rest of the rules.
- The man pages are built from some of the book's chapters (see
  [`build-man.py`](../../../tools/build-man.py)), and pandoc shows a d2 block there as
  code. Keep diagrams out of those chapters, or say the same in words
  next to them.

## Charts

A page draws a chart from a ` ```vega-lite ` block, written in
[Vega-Lite](https://vega.github.io/vega-lite/docs/), a way to describe a
chart as data: which numbers, which kind of mark, and what goes on each
axis. The chart below is drawn from these lines:

````markdown
```vega-lite
{
  "description": "Bar chart: seconds to push /usr. tar over nc 24.7, rsync over ssh 24.9, irsync with the address given 27.2, irsync found by discovery 56.9.",
  "width": 260,
  "data": {"values": [
    {"tool": "tar | nc", "who": "other", "s": 24.7},
    {"tool": "rsync over ssh", "who": "other", "s": 24.9},
    {"tool": "irsync, address given", "who": "irsync", "s": 27.2},
    {"tool": "irsync, by discovery", "who": "irsync", "s": 56.9}
  ]},
  "encoding": {
    "y": {"field": "tool", "type": "nominal", "sort": null, "title": null,
          "axis": {"domain": false, "ticks": false}},
    "x": {"field": "s", "type": "quantitative", "axis": null}
  },
  "layer": [
    {"mark": "bar", "encoding": {"color": {"field": "who", "type": "nominal", "legend": null}}},
    {"mark": {"type": "text", "align": "left", "dx": 6},
     "encoding": {"text": {"field": "s", "format": ".1f"}}}
  ]
}
```
````

```vega-lite
{
  "description": "Bar chart: seconds to push /usr. tar over nc 24.7, rsync over ssh 24.9, irsync with the address given 27.2, irsync found by discovery 56.9.",
  "width": 260,
  "data": {"values": [
    {"tool": "tar | nc", "who": "other", "s": 24.7},
    {"tool": "rsync over ssh", "who": "other", "s": 24.9},
    {"tool": "irsync, address given", "who": "irsync", "s": 27.2},
    {"tool": "irsync, by discovery", "who": "irsync", "s": 56.9}
  ]},
  "encoding": {
    "y": {"field": "tool", "type": "nominal", "sort": null, "title": null,
          "axis": {"domain": false, "ticks": false}},
    "x": {"field": "s", "type": "quantitative", "axis": null}
  },
  "layer": [
    {"mark": "bar", "encoding": {"color": {"field": "who", "type": "nominal", "legend": null}}},
    {"mark": {"type": "text", "align": "left", "dx": 6},
     "encoding": {"text": {"field": "s", "format": ".1f"}}}
  ]
}
```

It shows the seconds one push of a `/usr` tree (113,299 entries, 2.5 GB)
took on 2026-12-21, from a Mac to a Linux machine over a 1 Gbit/s LAN, as the
median of 3 runs. `tar | nc` took 24.7, rsync over ssh 24.9, irsync 27.2 with
the server's address given and 56.9 when it found the server by itself. The
setup and the other trees are in [Performance](performance.md).

After mdbook or Zola has written the pages,
[`draw_blocks.py`](../../../site/tools/draw_blocks.py) hands each block to
[vl-convert](https://github.com/vega/vl-convert) and puts the SVG it gets back
into the page, in the books on the website, in the offline book and in the
site's own pages. The drawing needs no script in the browser. In the site's
own pages it draws ` ```d2 ` blocks the same way; in the book,
mdbook-d2 does that.

What to know when you draw one:

- **The numbers go in the block.** A chart that names a `url` stops the
  build, and vl-convert may load nothing from the network.
- **Give it a `description`.** Screen readers read it out in place of the
  drawing, so it says what the chart shows, with the numbers when they are
  few. Without one the build stops. Say the same in words next to it too, with
  when and how a measurement was made.
- **Leave the colours and fonts out.** They come from
  [`charts.json`](../../../site/theme/charts.json), which uses the
  [design tokens](../../../docs/DESIGN.md), so a chart follows light and dark. The
  first series is aqua, the second ink. When you do need another colour, write
  the token (`var(--ir-muted)`). Any other colour stops the build, and
  so does a colour scale that runs from one colour to another.
- **Keep it narrow,** about 500 pixels with its labels. A wider one shrinks to
  fit a phone, its text too.
- The build also stops, and names the page, when the JSON is broken or
  Vega-Lite warns, for example about a misspelt channel. It does not notice a
  misspelt field name: the chart comes out empty. So look at it, with
  `site/serve.sh`. A bare `mdbook build`, GitHub and the man pages
  show the block as code.

vl-convert measures the labels in Barlow, from the two files in
[`site/chart-fonts/`](../../../site/chart-fonts), because it reads `.ttf`
only and says nothing when it cannot use a font. They are copies of the site's web
fonts and are not deployed. When a new version of the npm package brings
another Barlow, `site/build.sh` stops and says to run
[`chart-fonts.sh`](../../../site/tools/chart-fonts.py), which makes them again.
The offline book has no web fonts, so there the labels show in a font the
reader has, which can be a little wider.

vl-convert is pinned in [`site.yml`](../../../.github/workflows/site.yml) and
[`dev-setup.py`](../../../tools/dev-setup.py), as d2 is.

## The checker

```sh
cargo build -p irsync
python3 site/tools/check.py --irsync target/debug/irsync --dist target/site-dist target/site
python3 -m unittest discover -s site/tools -p 'test_*.py'
```

[`check.py`](../../../site/tools/check.py) prints one line per problem and exits non-zero if there is any.
It enforces these things:

- **Links and anchors.** Every relative `href` and `src` in the built HTML
  resolves to a file (`x` to `x.html`, as Cloudflare serves it), and every
  `#fragment` to an `id` on the target page. A link to
  `https://irsync.org/…` or `https://dev.irsync.org/…` is checked the same
  way, against the build: both sites serve it. An address that
  [`_redirects`](../../../site/_redirects) sends elsewhere, such as `/chat`, counts as present. Because irsync.org has no
  `/dev/`, a link to `https://irsync.org/dev/…` is refused, and so is a
  relative link into `dev/` from a page outside it. Other external links
  are not fetched. This covers the landing page and all five books, and
  the links to the two sites in [`README.md`](../../../README.md) and [`SECURITY.md`](../../../SECURITY.md), which
  GitHub shows (`REPO_DOCS` in [`check.py`](../../../site/tools/check.py)). It also covers the address each page gives
  for link cards (`og:url`), those in `sitemap.xml` and those in the blog's
  feed, which must name irsync.org in full.
- **No drafts.** A build made with `--drafts` is refused.
- **No `.html` addresses.** No link inside the built site ends in `.html`
  (see [Addresses without `.html`](#addresses-without-html)).
- **No fonts but the site's own.** No font file and no `fonts/` directory
  is in the build, except Barlow, Atkinson Hyperlegible Next and JetBrains Mono
  in the top-level `fonts/`.
- **Moved files.** Documents that moved into the book (the list is
  `MOVED_FILES` in [`check.py`](../../../site/tools/check.py)) are not referred to, by path or by bare name,
  from any tracked file once they are gone. [`docs/adr/`](../../../docs/adr) records that
  history, names them on purpose, and is skipped.
- **irsync flags.** With `--irsync`, every `--flag` on a documented `irsync`
  command line (in a code block, or an inline code span starting with
  `irsync `) and in the first column of the tables in
  [Command line](../reference/command-line.md) is one that the given binary
  lists in `--help`, of the top-level command or a subcommand. A command
  that the help hides, such as `irsync verify-signature`, counts once a
  page uses it: the checker asks for that command's own `--help`. The book
  in the working tree (the source of `/dev/`), the templates and pages of the
  site and
  [`README.md`](../../../README.md) are checked. A released book's flags are not: that would
  need that release's irsync. Nor are those of a post with `written_for` (see
  [Writing a post](#writing-a-post)).

Without the site directory, `check.py --irsync BINARY` checks the flags
alone, which needs no build of the site. `tools/ci.sh check` runs that, so a
pull request that changes irsync's flags fails there when the book still
shows an old one. A pull request that touches the book, the site or what
the checker reads also gets CI's `site` job, which runs the whole check and
blocks the merge when it fails (see [Deploying from GitHub](#deploying-from-github)).

## Serving locally

```sh
site/serve.sh
```

It builds the site with `site/build.sh --local`, serves `target/site/` at `http://localhost:9999/` and
rebuilds whenever a file under [`book/`](../../../book) or [`site/`](../../../site) changes; open pages reload
on their own. The last good build is served until the next one is done, also
when a build fails: the terminal then says why. `site/serve.sh PORT` serves
on another port. It needs Node.js: it runs `chokidar-cli` (the watcher) and `browser-sync` (the server) through
`npx`, at the versions pinned at its top. Ctrl-C stops both.

The local server ignores [`_headers`](../../../site/_headers) and [`_redirects`](../../../site/_redirects); they apply on Cloudflare only.
Like Cloudflare, it serves `x.html` at `x` (browser-sync's `--extensions
html`).

`--local` makes the version switcher link to the books in the build
instead of on irsync.org and dev.irsync.org, so you can move between
your local books. The checker refuses such a build, because its links
into `dev/` would break on irsync.org; never deploy one. The landing
page's "Contributor guide" link still goes to dev.irsync.org.

`site/serve.sh --drafts` also shows unfinished pages and posts, and the blog
while it is hidden. Such a build carries a file named `DRAFTS`; the checker and
`site/deploy.sh` refuse it.

## Staging and production

The site is served by two Cloudflare Workers that hold only static files, no
code. Both are deployed with the settings in [`wrangler.jsonc`](../../../site/wrangler.jsonc):

| Worker | Domain | Role |
| --- | --- | --- |
| `irsync-dev` | [dev.irsync.org](https://dev.irsync.org/) | Staging. Every deploy of `main` lands here. |
| `irsync-pub` | [irsync.org](https://irsync.org/) | Production. Changes only when a staging build is promoted. |

Promotion ships the files staging served: the staging build's output is
kept and uploaded to `irsync-pub` unchanged, nothing is rebuilt, except
that `dev/` is left out. The dev book is served from dev.irsync.org only
(see [The books](#the-books)). Each build
carries a `BUILD` file at its root holding the commit it was built from, so
`https://irsync.org/BUILD` and `https://dev.irsync.org/BUILD` show what each
one serves.

Workers rather than Cloudflare Pages, because a Cloudflare API token can be
limited to a single Worker, while a Pages token can change every Pages
project in the account. Each Worker gets its own deploy token, so the token
that staging deploys with cannot touch production.

### One-time setup

A token limited to one Worker can deploy new files to it, but cannot create
the Worker or attach its domain. So these steps are done once by someone with
full access to the Cloudflare account (`npx wrangler login`), and
[`wrangler.jsonc`](../../../site/wrangler.jsonc) leaves the domains out, so deploys never try to change
them.

1. Create both Workers by deploying to them once, from a checkout with a
   built site:

   ```sh
   site/build.sh
   npx wrangler deploy --config site/wrangler.jsonc --name irsync-dev --assets target/site
   npx wrangler deploy --config site/wrangler.jsonc --name irsync-pub --assets target/site
   ```

2. Attach the domains: in the dashboard, Workers & Pages, the Worker,
   Settings, Domains & Routes, Add, Custom domain: `dev.irsync.org` on
   `irsync-dev` and `irsync.org` on `irsync-pub`. Cloudflare creates the DNS
   records; `irsync.org` must be a zone in the same account.

3. Create two API tokens, each with the Workers role Editor on one Worker
   only: one for `irsync-dev`, one for `irsync-pub`. Editor can deploy new
   versions of that Worker and nothing else.

4. Store them, with the account ID (`npx wrangler whoami` prints it), as
   repository secrets:

   ```sh
   gh secret set CLOUDFLARE_API_TOKEN_DEV
   gh secret set CLOUDFLARE_API_TOKEN_PUB
   gh secret set CLOUDFLARE_ACCOUNT_ID
   ```

### Deploying from GitHub

This is the normal way. [`site.yml`](../../../.github/workflows/site.yml) has three jobs.

The `build` job runs on every push to `main` that touches [`book/`](../../../book), [`site/`](../../../site), [`README.md`](../../../README.md), the workflow, or what the
checker reads beyond them ([`crates/`](../../../crates), [`docs/`](../../../docs), [`.githooks/`](../../../.githooks),
[`tools/`](../../../tools)). It also runs when [`Cargo.toml`](../../../Cargo.toml) changes: the merge of a version
bump is such a push, and staging then shows the new version. It checks out
the full history, for the release tags the build reads. It runs the tool
tests, builds the site and runs the checker. On a push to `main` it keeps
`target/site` as the run artifact `site`. It sees no secret.

CI runs the same job on a pull request that touches those files: its
`site` job calls `site.yml`, where only `build` runs, and passes on no
secret, so a pull request from a fork can run it too. `CI result` waits for
it, so a site that does not build, a broken link or a flag irsync does not
have blocks the merge. CI's `changes` job decides which pull requests need
it, from the list `SITE` in
[`code-changed.py`](../../../.github/scripts/code-changed.py); a workflow
test holds that list to the paths above.

The `staging` job runs after it, on a push to `main` only. It downloads the
`site` artifact and deploys it to `irsync-dev`. If a check fails, nothing is
deployed.

The `promote` job runs only when the workflow is started by hand on `main`.
It takes the newest push run on `main` and stops if that run is still going
or failed: it does not fall back to the run before it. It downloads that
run's `site` artifact, refuses it if it holds a version that is not
published (see [Promoting to irsync.org](#promoting-to-irsyncorg)),
deletes its `dev/`, deploys the rest to `irsync-pub` and writes its
`BUILD` to the job summary.

The repository secrets `CLOUDFLARE_API_TOKEN_DEV`, `CLOUDFLARE_API_TOKEN_PUB`
and `CLOUDFLARE_ACCOUNT_ID` hold the credentials; each deploy step sees only
its own Worker's token.

### Promoting to irsync.org

Promote when a release is published, so that irsync.org's books and the
landing page's versions show it, and after a change to the landing page.
Nothing else needs it: the dev book is on dev.irsync.org, which every push
updates.

Look over [dev.irsync.org](https://dev.irsync.org/) first, then start the
`promote` job, either in the browser (Actions, Site, Run workflow) or with:

```sh
gh workflow run site.yml --ref main
```

To follow it, wait a few seconds for the run to appear, then:

```sh
gh run watch $(gh run list --workflow site.yml --event workflow_dispatch \
  --limit 1 --json databaseId --jq '.[0].databaseId')
```

When it has finished, check that irsync.org serves the staging build, still
answers an unknown URL with a 404, and is not marked `noindex`:

```sh
curl https://irsync.org/BUILD                    # the same commit as the next line
curl https://dev.irsync.org/BUILD
curl -sI https://irsync.org/nope | head -1       # HTTP/2 404
curl -sI https://irsync.org/dev/ | head -1       # HTTP/2 404: the dev book is on dev.irsync.org
curl -sI https://irsync.org/ | grep -i x-robots  # prints nothing
```

The last check matters most: a `noindex` on irsync.org would drop the site
from search engines.

**A version that is not published.** Once `release-X.Y` (or `main`,
after a version bump there) holds the next version, and until that release is
published, a new staging build shows a version nobody can install yet, and its
book is read from a branch that may still move. The promote refuses such a build and names the version:

```
versions.py: this build holds 0.1.0-beta.6, which is not published. Publish the release, re-run the staging build, then promote.
```

`sign-release.sh --publish` re-runs the staging build for you. That run
reads every release from its tag. So the usual order is: publish, wait for
the staging run, look at dev.irsync.org, promote.

In that window nothing can be promoted, not even an unrelated fix. The way
out, for a fix that cannot wait or a bump that was abandoned:

```sh
gh workflow run site.yml --ref main -f allow-unpublished=true
```

A build from before `VERSIONS` existed is refused too. Re-run the newest
staging run and promote again.

The job promotes the newest CI build, not whatever dev.irsync.org serves at
that moment. The two differ only if someone deployed staging by hand with
`site/deploy.sh staging` after the last CI build; the `BUILD` comparison
above shows it. Push, or re-run the newest staging run, to bring staging
back to a CI build before promoting.

Artifacts expire after the repository's retention period (90 days by
default). When the newest staging build is older than that, the job fails
with "no staging run on main" or cannot download the build; push,
or re-run the newest staging run, and promote again.

### Rolling back irsync.org

Every deploy is kept as a version of the Worker. To serve an older one again,
open the dashboard, Workers & Pages, `irsync-pub`, Deployments, pick the
version and roll back to it; or, with the `irsync-pub` token or a full-access
login:

```sh
npx wrangler deployments list --name irsync-pub
npx wrangler rollback <version-id> --name irsync-pub
```

A rollback takes effect at once and does not touch staging. The next
promotion replaces it.

### Deploying from a developer machine

For when GitHub Actions is not available. [`deploy.py`](../../../site/deploy.py) runs the same
checks and deploys. It uses `wrangler` through `npx` at the version pinned
at its top, and takes the credentials from `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID`, or from `wrangler login`. A token limited to one
Worker deploys only to that Worker: `staging` needs the `irsync-dev` token
and `promote` the `irsync-pub` one.

```sh
site/deploy.sh staging
site/deploy.sh promote
```

Run `git fetch --tags` first: the page shows the versions your checkout
knows.

`staging` refuses a working tree with uncommitted or untracked changes. It
builds `target/site/`, writes the `HEAD` commit to `target/site/BUILD`,
builds irsync (`cargo build -p irsync`), runs the tool tests and the checker,
and refuses to deploy when either fails. Then it deploys to `irsync-dev` and
copies the build to `target/site-staging/`.

`promote` deploys `target/site-staging/`, less its `dev/`, to `irsync-pub` and prints its
`BUILD`. Like the job, it refuses a build that holds a version which is not
published; `site/deploy.sh promote --allow-unpublished` skips that. It
refuses without a `target/site-staging/BUILD`, and when that
`BUILD` differs from `https://dev.irsync.org/BUILD` or cannot be compared
with it: someone else may have deployed staging since, and promotion ships
only what staging serves. Run the checks under
[Promoting to irsync.org](#promoting-to-irsyncorg) afterwards.

### Checking a new Worker

After the first deploy to each Worker, confirm that an unknown URL gets a
404 status and not the landing page:

```sh
curl -I https://dev.irsync.org/nope
curl -I https://irsync.org/nope
```

The first line of each answer should read `HTTP/2 404`. With
`not_found_handling` set to `404-page` in [`wrangler.jsonc`](../../../site/wrangler.jsonc), Cloudflare
serves `404.html` with that status for any path that is not a file.

## The chat address

Every link to the Discord server goes to `https://irsync.org/chat`, which
[`_redirects`](../../../site/_redirects) sends on to the invite. When the invite is replaced, change it
there and promote the site; links in older books and READMEs then keep
working. Use an invite that never expires. Why it works this way is in
[ADR-0049](../../../docs/adr/ADR-0049-discord-server-and-code-of-conduct.md).

## Indexing

Staging is public but not indexed; production is indexed. Both serve the
same files, so the difference lives in [`_headers`](../../../site/_headers), which Cloudflare
applies per host: responses from `dev.irsync.org` carry
`X-Robots-Tag: noindex`, and responses from `irsync.org` do not.
[`wrangler.jsonc`](../../../site/wrangler.jsonc) turns off the Workers' `workers.dev` hosts and preview
hosts; [`_headers`](../../../site/_headers) marks those `noindex` too, in case one is turned on.
[`test_headers.py`](../../../site/tools/test_headers.py) pins these rules.

Of the five books only `/book/` is indexed. `/stable/`, `/beta/`,
`/alpha/` and `/dev/` carry `X-Robots-Tag: noindex` on every host: each is
a copy of `/book/`, an older channel or unreleased, and must not outrank
it in a search. `/dev/` is on dev.irsync.org only, which is `noindex` as a
whole anyway; so the contributor guide is not in search results.

| Site | Path | Indexed |
| --- | --- | --- |
| irsync.org | `/` (landing page) and the files next to it | yes |
| irsync.org | `/book/` | yes |
| irsync.org | `/stable/`, `/beta/`, `/alpha/` | no |
| irsync.org | `/dev/` | not served (404) |
| dev.irsync.org | everything, `/dev/` included | no |

There is no staging-only `robots.txt`. Promotion uploads staging's files
unchanged, and identical files cannot carry a different `robots.txt` per
host. A `Disallow: /` would not help either: a crawler that may not fetch a
page never sees its `noindex` header, and can still list the URL. The one
[`robots.txt`](../../../site/robots.txt) allows everything.

## The pictures on GitHub

GitHub shows two pictures of irsync: the avatar of the `irsync-dev` org and
the repo's social preview, the card a link to the repo shows when it is
shared. Both are made in the dark theme's colours, from sources in
[`site/github/`](../../../site/github): [`avatar.svg`](../../../site/github/avatar.svg), the mark
of `favicon.svg` on night navy, and
[`social-preview.html`](../../../site/github/social-preview.html), the landing page's header,
headline and lede at 1280×640. Change a source when the mark or those words
change.

GitHub takes only PNG or JPG, so
[`github-images.py`](../../../site/tools/github-images.py) draws the sources with headless
Chrome into `avatar.png` and `social-preview.png` next to them:

```sh
site/tools/github-images.sh
```

Commit the PNGs with their sources. GitHub has no way to upload them from a
script, so upload them by hand: the avatar under the org's Settings,
Profile, and the preview under the repo's Settings, General, Social
preview.

The card's text is not in the picture: GitHub takes it from the repo's
description, the line under About on the repo's page. Keep it the same as
the headline, and change it with the headline:

```sh
gh repo edit irsync-dev/irsync --description 'Resilient file sync over any network'
```

To check that GitHub uses the uploaded preview, ask for it:

```sh
gh api graphql -f query='{repository(owner:"irsync-dev",name:"irsync"){usesCustomOpenGraphImage openGraphImageUrl}}'
```

`usesCustomOpenGraphImage` is `true` once the upload took, and
`openGraphImageUrl` is the picture's address. A new upload gets a new
address. Sites that show link cards keep a copy of the card, so a link that
was shared before a change can show the old one for days.
