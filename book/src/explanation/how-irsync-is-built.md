# How irsync is built

AI agents do much of the work on irsync. One person, the maintainer, decides
what gets built and what gets released. This page says how that works, what
we want to improve, and how you can check the result yourself.

## What the agents do

They write code, tests and documentation, one
[issue](https://github.com/irsync-dev/irsync/issues) at a time. The issues are
public, and so are the agents' working rules, in
[`AGENTS.md`](../../../AGENTS.md).

## What the maintainer does

- **Reads the code that matters most.** That is all of the core algorithms and
  everything that affects security.
- **Decides what irsync does, and how.** Larger choices are written down with their
  reasons, as [design records](../contributing/design-records.md).
- **Decides when a release goes out,** and signs each one on their own
  computer, with a key that never goes into GitHub. [Security](security.md#how-releases-are-built)
  says more.

## What every change must pass

Nobody can change `main`, the code releases are made from, directly, the
maintainer included. Every change is a pull request, and it merges only when
the automatic tests pass.

Other tests run longer. They change a folder at random, sync it, also over a
simulated bad network, and check that the copy is exact.
[How we verify irsync's correctness](correctness.md) explains them, and
[Bugs the harness has found](../contributing/stress.md#bugs-the-harness-has-found)
lists what they caught.

## What we're looking to improve

- **More maintainers.** irsync has one today. We want a small group, so that
  the project does not depend on one person.
- **A second pair of eyes on every change.** With more maintainers, a second
  person can review each change before it merges. That is also what the
  [OpenSSF Scorecard](https://scorecard.dev/viewer/?uri=github.com/irsync-dev/irsync),
  which grades a project's security habits, marks irsync down for today.
- **More use on real networks.** Work on irsync began in October 2026, so it
  is still young. Every
  [report](https://github.com/irsync-dev/irsync/issues) of a sync that got
  stuck, or a copy that was not exact, makes it better.

## Check it yourself

You do not have to take any of this on trust. `fileset` checks a copy with code
of its own, not irsync's: [Verify an irsync transfer](../fileset/verify-irsync.md)
shows how. Whatever tool you sync with, keep a second copy of anything you
cannot afford to lose.
