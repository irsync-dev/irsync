# ADR-0049: Run a small Discord server, with one code of conduct for chat and GitHub

- **Status:** Accepted
- **Date:** 2026-12-17
- **Author:** Michael Wildpaner @lambdanature (drafted with Claude)
- **Areas:** `area:site`, `area:book`
- **Issues:** [#357](https://github.com/irsync-dev/irsync/issues/357)
- **Pull requests:** [#833](https://github.com/irsync-dev/irsync/pull/833)
- **Supersedes:** none

## Summary

irsync gets a Discord server with four channels, set up so that a quiet day
still leaves something worth reading. The Contributor Covenant becomes the
code of conduct for the server and for GitHub. Every link goes through
`irsync.org/chat`, so a replaced invite is fixed in one place.

## Context

People should be able to see a community forming around irsync. A chat shows
that better than an issue list, but nobody stays in a server that looks
empty, and at first only a few people will be there.

- Questions and bugs both go to GitHub Issues today (README, and "Get help"
  in `book/src/introduction.md`).
- The repository has no code of conduct.
- A Discord invite can stop working, or have to be replaced after abuse. The
  site holds a copy of the book per release channel
  ([ADR-0034](ADR-0034-docs-per-release-channel.md)), so an invite written
  into the book lives on in the older copies.
- The usual Discord badge shows how many people are online, not how many
  have joined.

### Requirements

- Must: a first visitor finds something to read and one easy thing to do,
  even when nobody is online.
- Must: bugs stay in GitHub Issues, and security problems stay private.
- Must: replacing the invite does not break links already published.
- Must: the code of conduct names a private address for reports.
- Should: the server takes little work to look after.

### Out of scope

- Voice channels, a channel per operating system, moderation bots.
- A feed of merged pull requests.
- A badge with a live number. It can come once the number helps.

## Options considered

These are the ways for the links to reach the server. The issue already
weighed Discord against GitHub Discussions, Matrix and Zulip.

### Option 1: A short address of our own, irsync.org/chat

A line in a new `site/_redirects` file sends `/chat` to the Discord invite.

- **Good:** one line to change when the invite changes. Old books and READMEs
  keep working. It could point to another chat later.
- **Bad:** one more file to build and test. It works only once the site is
  deployed to production.
- **Cost to build:** small; `site/` only.
- **Cost to reverse:** the address has to stay, since published copies use it.

### Option 2: The Discord invite everywhere

- **Good:** nothing to build, and the target is plain to see.
- **Bad:** a replaced invite means editing every place, and published copies
  stay broken.
- **Cost to build:** none beyond the links.
- **Cost to reverse:** published copies cannot be changed.

### Option 3: Link only to the book's "Get help" section

- **Good:** one place to maintain, and it sorts bugs from questions first.
- **Bad:** an extra click, and the community stays hidden.
- **Cost to build:** smallest.
- **Cost to reverse:** none.

## Decision

We will run a Discord server with the layout below, adopt the Contributor
Covenant 3.0, and link the server through `irsync.org/chat` (option 1).
Option 2 fails when an invite is replaced. Option 3 hides what the server is
meant to show.

### Channels

| Channel | What it is for |
| ------- | -------------- |
| `#welcome` | The welcome text and the rules. Read only. |
| `#announcements` | Releases, with a line or two on what matters. Read only. |
| `#help` | A forum channel: each question is a thread of its own. |
| `#general` | Everything else: what people sync, ideas, work on irsync. |

The text in `#welcome`:

```text
Welcome to **irsync** — rsync-style syncs that survive bad networks.

* **Stuck?** Post in `#help` and include what you ran and what it printed.
* **Just arrived?** Say hi in `#general` and tell us what you sync and between what.
* **Found a bug?** Open a [GitHub Issue](<https://github.com/irsync-dev/irsync/issues>) so it doesn't get lost here.
* **Want to contribute?** Check the [contribution guide](<https://dev.irsync.org/dev/contributing/setup>) and visit the [development hub](<https://hub.irsync.org/>).
* **Security hole?** Not here — email `security@irsync.org`.

irsync is in beta, and this is a small server. We try to read everything and usually reply within a few days.
```

Before the link is public, the maintainer pins a post about their own setup
in `#general`, posts two or three real questions with answers in `#help`,
and announces the latest release. No made-up users.

### Code of conduct

`CODE_OF_CONDUCT.md` holds the Contributor Covenant 3.0 and says that it
covers the GitHub repository and the Discord server. Reports go to
`conduct@irsync.org` and stay private. The usual steps are the Covenant's: a
private warning, a cooldown period, a temporary suspension, then a permanent
ban. A serious case skips steps.

Discord's rules screen shows a short version:

```text
1. Be kind. Assume the other person means well.
2. No harassment, insults or slurs, in public or in DMs.
3. Criticise the code, not the person. "RTFM" is not an answer.
4. No spam or advertising.
5. Never post secret keys. Check your logs before you paste them.

Problem with someone? Write to conduct@irsync.org.
Reports stay private.
```

## Consequences

### What gets better

- Newcomers have a place to talk, and can see others who use irsync.
- Contributors and chat members know what is expected of them.

### What gets worse, or harder

- Someone has to answer and moderate, at first the maintainer.
- Answers in Discord cannot be found with a web search.

### Risks

- **The server stays quiet.** The posts made up front and the short channel
  list soften this, and Issues still take questions from people without
  Discord.
- **Bug reports end up in chat.** The welcome text and every link say where
  bugs go. The maintainer asks for an issue when one turns up.
- **Spam.** Members accept the rules before they can post. If the invite is
  abused, it is replaced and `/chat` is updated.

## Impact

- **Users:** a new place to ask questions. No change to the programs.
- **Wire protocol:** None.
- **Stored state:** None.
- **Security:** None in the programs. Security reports keep their own
  address.
- **Platforms:** None.
- **Dependencies:** no crates. The project now relies on Discord for chat.
- **Performance:** None.
- **Documentation:** README, `CONTRIBUTING.md`, the book's introduction,
  troubleshooting and website pages, and the landing page.

## Implementation

By hand, by the maintainer:

1. Create the server with the channels, texts and rules above, and a
   permanent invite.
2. Set up `conduct@irsync.org` and check that mail arrives.
3. Add a webhook that posts GitHub releases into `#announcements`.
4. Write the first posts.

In one pull request, merged only after steps 1 and 2:

1. Add `CODE_OF_CONDUCT.md`, and link it from `CONTRIBUTING.md`.
2. Add `site/_redirects` with a temporary (302) redirect from `/chat` to the
   invite, so browsers do not remember an old one. The site build copies it,
   and the link check accepts `irsync.org/chat`.
3. Link "Chat on Discord" from the README ("Getting help" and a plain badge
   without a number), the book's "Get help" and troubleshooting page, and the
   landing page's footer. Each says that bugs go to GitHub Issues where there
   is room for it.

The README shows the link as soon as the pull request is merged, so the site
is promoted to production right after.

### How we will know it works

- A site test checks that `_redirects` is in the build and that `/chat` points
  to a Discord invite.
- After the promote, `https://irsync.org/chat` opens the invite.

### When to revisit

- A topic crowds out the others in `#general`: give it a channel.
- The server has enough people that a number on the badge helps.

## References

- [#357](https://github.com/irsync-dev/irsync/issues/357): the issue, with the
  choice of Discord.
- [Contributor Covenant](https://www.contributor-covenant.org/): the text of
  the code of conduct.
- [ADR-0034](ADR-0034-docs-per-release-channel.md): why the site holds
  several copies of the book.
