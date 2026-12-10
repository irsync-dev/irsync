# ADR-0039: Sort issues by labels, milestones and sub-issues, with rules agents apply

- **Status:** Accepted
- **Date:** 2026-12-08
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`
- **Issues:** [#24](https://github.com/irsync-dev/irsync/issues/24), [#174](https://github.com/irsync-dev/irsync/issues/174), [#300](https://github.com/irsync-dev/irsync/issues/300), [#362](https://github.com/irsync-dev/irsync/issues/362), [#377](https://github.com/irsync-dev/irsync/issues/377), [#391](https://github.com/irsync-dev/irsync/issues/391), [#417](https://github.com/irsync-dev/irsync/issues/417), [#418](https://github.com/irsync-dev/irsync/issues/418), [#422](https://github.com/irsync-dev/irsync/issues/422), [#467](https://github.com/irsync-dev/irsync/issues/467), [#472](https://github.com/irsync-dev/irsync/issues/472), [#479](https://github.com/irsync-dev/irsync/issues/479), [#493](https://github.com/irsync-dev/irsync/issues/493), [#494](https://github.com/irsync-dev/irsync/issues/494), [#496](https://github.com/irsync-dev/irsync/issues/496), [#529](https://github.com/irsync-dev/irsync/issues/529), [#535](https://github.com/irsync-dev/irsync/issues/535), [#537](https://github.com/irsync-dev/irsync/issues/537), [#538](https://github.com/irsync-dev/irsync/issues/538), [#539](https://github.com/irsync-dev/irsync/issues/539), [#540](https://github.com/irsync-dev/irsync/issues/540), [#541](https://github.com/irsync-dev/irsync/issues/541), [#542](https://github.com/irsync-dev/irsync/issues/542)
- **Pull requests:** [#532](https://github.com/irsync-dev/irsync/pull/532), [#534](https://github.com/irsync-dev/irsync/pull/534)
- **Supersedes:** none

This ADR is written after the fact. Its source is one design
specification of 2026-12-07
(`docs/superpowers/specs/2026-12-07-issue-labels-design.md`, which no
longer exists), checked against the two pull requests that built it, the
issues that tracked it and the files in the repository today. It covers
how irsync's issues are sorted: the label dimensions, the milestones, the
sub-issues and projects, the file that defines the labels, the tool that
checks them, and the rules agents follow.

## Summary

Every issue carries exactly one `type:` label and at least one `area:`
label, plus `os:`, `blocked:upstream`, `needs:hardware` and `size:`
where they fit. The release an issue belongs to is a milestone, and a
feature is a parent issue with sub-issues; neither is a label. The labels
and their rules live in `.github/labels.toml`, `tools/labels.py` checks
and applies them, and a short section in `AGENTS.md` tells agents to
label every issue they create or change, because agents write almost all
of them.

## Context

The maintainer wants to find work by area: "the Windows issues", "the
flaky tests", "what I can do without a NAS". On 2026-12-07 none of the 82
open issues had a label, so each of those questions took a search through
titles and text ([#529](https://github.com/irsync-dev/irsync/issues/529)).

Almost every issue is written by an agent, through `/maw:capture`. So
the labels only stay right if agents set them as they write or change an
issue, and they can only do that from written rules.

GitHub's default labels were still in place (`bug`, `enhancement`,
`documentation`, `duplicate`, `invalid`, `wontfix`, `question`,
`good first issue`, `help wanted`), along with `accessibility`, a
label `later`, and the three Dependabot puts on its pull requests
(`dependencies`, `github_actions`, `rust`). There were two
milestones: "irsync-0.1.0 stable" and "Post 1.0 Ideas".

### Requirements

The design's goals:

- Must: every open issue can be found by system, kind of work and part of
  irsync, with a GitHub search such as
  `is:open label:os:windows label:type:flaky`.
- Must: agents apply the rules without being asked, when they create an
  issue and when they change one.
- Must: the labels and their rules live in one file in the repository,
  reviewed in pull requests like code.
- Must: the 82 open issues get labelled once, [#24](https://github.com/irsync-dev/irsync/issues/24) included.

Its anti-goals, which any answer must avoid:

- So many labels that an agent guesses.
- Labels that repeat what a milestone or a sub-issue already says. A
  project does not count here: its issues keep their `os:` and `area:`
  labels, so searches keep working.

### Out of scope

The design's non-goals:

- Labelling pull requests. Dependabot's labels stay as they are; how
  Dependabot is set up is in
  [ADR-0030](ADR-0030-dependencies-and-pinned-tools.md).
- A GitHub workflow that labels issues by itself (option C below). The
  design said "maybe later".
- Priorities. There is no priority label.

Left to other ADRs:

- Why [#24](https://github.com/irsync-dev/irsync/issues/24) is the foundational issue, and what it asks for:
  [ADR-0001](ADR-0001-sessions-that-outlive-connections.md).
- The repository's other settings kept as code, and
  `tools/github_settings.py`, whose verbs `tools/labels.py` copies:
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md).
- The Windows port itself, whose issues the first project holds:
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

## Options considered

The design weighed three ways to get agents to apply the rules. It
recorded no cost to build or to reverse for any of them. It named no
advantage for options B and C either; their "Good" lines below are read
from what it said against them.

### Option A: Rules in a file, a script, and a short section in `AGENTS.md`

The labels and their rules in one file, a script that checks and applies
them, and about ten lines in `AGENTS.md`.

- **Good:** every agent reads `AGENTS.md`, and `/maw:capture` follows
  it.
- **Bad:** not recorded at the time.

### Option B: A skill in the repository

A skill under `.claude/skills/label-issues/`.

- **Good:** room for more steps than `AGENTS.md` should carry.
- **Bad:** only Claude reads it, and only when called. It needs an
  exception in `.gitignore`.

### Option C: A workflow that runs an agent on every new issue

- **Good:** labels issues that people file, with no agent in the loop.
- **Bad:** needs an API key as a secret, costs money per issue, and adds a
  workflow to review. Few issues come from people today, so it adds
  little.

No other alternatives were recorded for the single decisions below (the
set of dimensions, the label names, milestones over labels), except where
a subsection says so.

## Decision

We will sort issues along fixed dimensions, define the labels in one file
with their rules, and have agents apply those rules from `AGENTS.md`:
option A. Option B is kept in reserve, for the day the rules grow more
steps than `AGENTS.md` should carry. Option C is a non-goal for now.

The parts follow in the order of the design. [#532](https://github.com/irsync-dev/irsync/pull/532) built them and was
merged on 2026-12-08; it closed [#529](https://github.com/irsync-dev/irsync/issues/529).

### The dimensions

| Dimension | Where | Rule |
| --- | --- | --- |
| Kind of work | label `type:` | exactly one |
| Part of irsync | label `area:` | one or more |
| System | label `os:` | only when specific to that system |
| Waiting on others | label `blocked:upstream` | when it waits on another project's release or fix |
| Needs a machine | label `needs:hardware` | when it needs hardware beyond a Linux box |
| Size | label `size:small`, `size:large` | optional |
| Release | milestone | see "Milestones" |
| Feature | sub-issues of a parent issue; a project when too large | see "Features" |

### The labels

`type:`, exactly one per issue:

- `type:bug`: irsync does something wrong.
- `type:flaky`: a test that sometimes fails. Not `type:bug` as well.
- `type:feature`: something new for people who run irsync.
- `type:docs`: the book, the README, the site's text.
- `type:chore`: tooling, CI, refactoring, dependencies.
- `type:research`: find out, measure or decide; no code promised.

`area:`, one or more per issue:

- `area:protocol`: the wire protocol, sessions and resume
  (`irsync-proto`, `irsync-engine`).
- `area:daemon`: the server side and its admin service.
- `area:client`: the command line, its output and the TUI.
- `area:fileset`: `fileset`, `filegen` and `pbwalk`.
- `area:book`: the book.
- `area:site`: the website and the landing page.
- `area:ci`: CI, the release workflows and the dev tools.
- `area:packaging`: installers, Homebrew, apt, dnf, winget, containers.
- `area:perf`: speed, CPU, memory, network tuning.
- `area:tests`: test harnesses (stress, netstress, netsim) and test
  code.
- `area:network`: iroh, QUIC, the relay, UDP buffers, noq.
- `area:security`: the handshake and key exchange, keys, `SECURITY.md`.
- `area:platform`: `irsync-platform`, the calls that differ by system.
- `area:telemetry`: logs, traces and metrics.
- `area:foundational`: the project's foundational issue, [#24](https://github.com/irsync-dev/irsync/issues/24), and
  nothing else.

`os:`, only when the problem or the work is specific to that system:
`os:linux`, `os:macos`, `os:windows`, `os:freebsd`.

The others: `blocked:upstream`, `needs:hardware` (the file names "a
real Mac, a NAS, Windows on arm64" as examples), `size:small` ("an
afternoon or less") and `size:large` ("several days or more, or several
pull requests").

Each label's description on GitHub is its rule, word for word from the
file. Each dimension has one colour, so a glance at the label list shows
the dimension. The exact colours were left to the builder; the file has
`d73a4a` for `type:`, `1d76db` for `area:`, `5319e7` for `os:`,
`fbca04` for `blocked:upstream` and `needs:hardware`, and `c5def5`
for `size:`.

### The foundational issue is exempt from `type:`

`area:foundational` stays the only label on [#24](https://github.com/irsync-dev/irsync/issues/24), and `check` does
not ask that issue for a `type:`. The design marked the exemption as its
writer's own call, not a ruling of the maintainer. The code goes one step
further than the design's text: `tools/labels.py` also reports any other
issue that carries `area:foundational`, and reports [#24](https://github.com/irsync-dev/irsync/issues/24) if it has a
second label beside it.

### GitHub's default labels

- `bug`, `enhancement`, `documentation`: replaced by `type:`, and
  deleted after the open issues were labelled.
- `duplicate`, `invalid`, `wontfix`, `question`: deleted. GitHub's
  close reasons ("not planned", "duplicate of") say the same.
- `good first issue`, `help wanted`: kept. GitHub shows them to
  newcomers.
- `accessibility`: kept.
- `dependencies`, `github_actions`, `rust`: kept. Dependabot puts
  them on its pull requests.
- `later`: deleted. The milestone "Post 1.0 Ideas" says the same. All
  three issues that had carried it were already closed.

That leaves 35 labels: 29 of ours and the six kept ones.

### Milestones

The release an issue belongs to is a milestone, not a label. An issue sits
in at most one milestone, and GitHub shows each milestone's progress.

Which release an issue belongs to is the maintainer's call. An agent
leaves the milestone empty unless the maintainer has named one. An empty
milestone means "not planned for a release yet".

### Features: sub-issues, then a project

A feature with several parts is a parent issue with its parts as
sub-issues (GitHub's own parent and child issues). An agent adds a new
issue as a sub-issue when it is part of a feature that already has a
parent.

When a feature grows too large for one parent issue (many parts, parts
with parts of their own, or work that wants columns such as "in review"),
an agent suggests a GitHub project for it, and the maintainer decides.

The Windows port is the first project. The design listed twelve issues
for it, those then mainly about Windows: [#174](https://github.com/irsync-dev/irsync/issues/174),
[#377](https://github.com/irsync-dev/irsync/issues/377),
[#391](https://github.com/irsync-dev/irsync/issues/391),
[#417](https://github.com/irsync-dev/irsync/issues/417),
[#418](https://github.com/irsync-dev/irsync/issues/418),
[#422](https://github.com/irsync-dev/irsync/issues/422),
[#467](https://github.com/irsync-dev/irsync/issues/467),
[#472](https://github.com/irsync-dev/irsync/issues/472),
[#479](https://github.com/irsync-dev/irsync/issues/479),
[#493](https://github.com/irsync-dev/irsync/issues/493),
[#494](https://github.com/irsync-dev/irsync/issues/494),
[#496](https://github.com/irsync-dev/irsync/issues/496).

The project belongs to the irsync-dev organisation, so it is public like
the repository. The design marked that, too, as its writer's own call.
Projects need a `gh` login with the `project` scope
(`gh auth refresh -s project`), which the maintainer runs once.

### One file and one tool

`.github/labels.toml` is the only place labels are defined: name,
colour and description for each. [#529](https://github.com/irsync-dev/irsync/issues/529) first named the file
`.github/labels.yml`. It was built as TOML, which Python reads without
extra packages, like the project's other tools.

`tools/labels.py` (with the stand-ins `tools/labels.sh` and
`tools/labels.cmd`, run by uv) has two verbs, in the style of
`tools/github_settings.py`:

- `check` prints each difference between the file and GitHub's labels,
  and each open issue that breaks the rules: no `type:` label, more than
  one, no `area:` label, or a label the file does not have. It exits 1
  if it finds any difference or broken rule, and 0 with the line "All
  labels and issues match." otherwise. It only reads.
- `apply` creates and updates GitHub's labels to match the file. With
  `--prune` it also deletes the labels the file does not have. It never
  touches an issue.

A change to a label goes through the file, in a pull request; once it is
merged, `tools/labels.sh apply` puts it on GitHub.

Whether `check` should run in `tools/ci.sh` was left to the builder,
with the note that it needs the network and a logged-in `gh`, "so
probably not". It is not wired in: `tools/ci.py` does not run it.
Agents run it by hand after labelling.

### Rules for agents in `AGENTS.md`

The "Labels" section of `AGENTS.md` says: give every issue you create or
change exactly one `type:` and at least one `area:`, and add the other
labels where they fit; leave the milestone to the maintainer; make the
parts of a feature sub-issues; suggest a project when a feature grows too
large; run `tools/labels.sh check` afterwards. When an agent shows an
issue draft before filing it, as `/maw:capture` does, the draft names
its labels.

### The one-off labelling

An agent proposed labels for all open issues as a table, the maintainer
corrected it, and the agent applied it with `gh issue edit`. The pass
set labels only. Grouping the existing issues under parent issues was
split off as a follow-up, [#535](https://github.com/irsync-dev/irsync/issues/535); the design marked that split as its
writer's own call.

### Amendment, 2026-12-08: how to label a flaky test

[#534](https://github.com/irsync-dev/irsync/pull/534), merged the same day, added two rules, as part of [#529](https://github.com/irsync-dev/irsync/issues/529):

- Once a flaky test turns out to catch a real bug in irsync, its issue
  switches from `type:flaky` to `type:bug`. So `label:type:flaky`
  lists only the tests we cannot trust yet. The label's description in
  `.github/labels.toml` now says so.
- A flaky test gets the `area:` of the code it tests, not `area:tests`
  (which is for the test harnesses), and an `os:` label only when it
  fails on one system alone. This rule is in `AGENTS.md`.

## Consequences

### What gets better

- Work can be found by a search on labels instead of by reading titles.
- The rules are in the repository and change through review, like code.
- A label's description on GitHub is its rule, so a person picking a
  label in the web interface sees the same text an agent reads.
- `check` finds an issue that breaks the rules, whoever filed it.

### What gets worse, or harder

- Every new or changed issue needs labels, and a `check` run.
- A new label takes a pull request and then `tools/labels.sh apply`.
- An issue filed by a person arrives without labels, until someone or
  some agent labels it. Nothing does that automatically (option C).
- `check` needs the network and a logged-in `gh`, so CI does not run
  it. A broken rule shows only when someone runs it.

### Risks

- `apply --prune` deletes labels. A file that read as empty, for example
  through a misspelt table name, would have wiped every label on GitHub.
  `load` in `tools/labels.py` therefore refuses a file with no labels,
  with an unknown top-level key or with an unknown field, and anything
  GitHub would refuse: a colour that is not six lower-case hex digits, a
  description over 100 characters (GitHub's limit), or two names that
  differ only in case.
- Agents may guess between two `area:` labels that overlap. The design
  did not name this risk. Its anti-goal is a label set so large that an
  agent guesses, and an issue may carry more than one `area:`, so an
  agent in doubt can set both.

### Open points

- Option B, the skill, stays in reserve.
- Option C, a workflow that labels new issues, was put off with "maybe
  later". No issue tracks it.
- Priorities are not modelled at all.

## Impact

- **Users:** None. This is about the project's issue tracker.
- **Wire protocol:** None.
- **Stored state:** None.
- **Security:** None for irsync. `check` and `apply` use the caller's
  `gh` login; `apply` needs the right to change labels, and a project
  needs the `project` scope.
- **Platforms:** None. `tools/labels.py` runs on every platform through
  `tools/labels.sh` or `tools/labels.cmd`.
- **Dependencies:** None. The script uses only Python's standard library
  (`tomllib`) and `gh`.
- **Performance:** None.
- **Documentation:** `AGENTS.md`, section "Labels". The book has no page
  on labels.

## Implementation

- [#532](https://github.com/irsync-dev/irsync/pull/532) (merged 2026-12-08, closes [#529](https://github.com/irsync-dev/irsync/issues/529)): `.github/labels.toml`
  with the 35 labels, `tools/labels.py` with its stand-ins and tests,
  and the "Labels" section of `AGENTS.md`. Before the labels were
  applied, `tools/labels.sh check` reported 29 missing labels, 8 extra
  ones and every open issue, as expected.
- After the merge, in this order: `tools/labels.sh apply`; the open
  issues labelled from the reviewed table; `tools/labels.sh apply
  --prune`; the "Windows port" project created.
- [#534](https://github.com/irsync-dev/irsync/pull/534) (merged 2026-12-08): the flaky-test rules.
- [#529](https://github.com/irsync-dev/irsync/issues/529) closed on 2026-12-08 with the labels live, every open issue
  labelled and `tools/labels.sh check` exiting 0. Its closing note says
  the "Windows port" project holds the 11 `os:windows` issues; the design
  had listed twelve issues. The twelfth is [#391](https://github.com/irsync-dev/irsync/issues/391): it got `area:perf` and
  `needs:hardware` but no `os:windows`, and it is not in the project.
- [#535](https://github.com/irsync-dev/irsync/issues/535) (closed 2026-12-08) grouped the older issues. Six new parent
  issues hold their sub-issues: [#537](https://github.com/irsync-dev/irsync/issues/537) (fileset sealing), [#538](https://github.com/irsync-dev/irsync/issues/538)
  (a large push as fast as rsync), [#539](https://github.com/irsync-dev/irsync/issues/539) (the hybrid key exchange
  measurements), [#540](https://github.com/irsync-dev/irsync/issues/540) (what the mobile apps need), [#541](https://github.com/irsync-dev/irsync/issues/541) (the
  book's review follow-ups) and [#542](https://github.com/irsync-dev/irsync/issues/542) (testing a release before it is
  public). [#362](https://github.com/irsync-dev/irsync/issues/362) became a sub-issue of [#300](https://github.com/irsync-dev/irsync/issues/300), the admin service's
  later work.

What is true today, checked on 2026-12-10: GitHub has exactly the 35
labels of the file. Both milestones still exist and hold no open issue.
The organisation has one project, "Windows port". It now holds 63 issues
and pull requests, the older Windows work included; most are closed.

### How we know it works

- `tools/tests/test_labels.py` tests the script without the network:
  that the file loads and has every dimension and the kept labels; what
  `load` refuses; which changes `apply` makes, with and without
  `--prune`; that `apply` never edits an issue; each rule for issues,
  the two for [#24](https://github.com/irsync-dev/irsync/issues/24) included; and the exit codes. Run it with
  `python3 -m unittest discover -s tools/tests`.
- `tools/labels.sh check` against GitHub prints "All labels and issues
  match." and exits 0 when the labels and every open issue follow the
  rules. A failure is one line per missing, differing or extra label, and
  one line per broken rule, as `#N title: problem`.

### When to revisit

- The rules grow more steps than `AGENTS.md` should carry: move them to
  a skill (option B).
- People, not agents, start to file a real share of the issues: weigh the
  labelling workflow again (option C).
- Agents start to guess between labels, or a label repeats what a
  milestone or a sub-issue says: cut the set down.
- A second feature outgrows its parent issue: it gets a project, as the
  Windows port has.

## References

- [#529](https://github.com/irsync-dev/irsync/issues/529): the issue that asked for the labels, with the closing state.
- [#532](https://github.com/irsync-dev/irsync/pull/532): the file, the tool, its tests and the rules for agents.
- [#534](https://github.com/irsync-dev/irsync/pull/534): the rules for flaky tests.
- [#535](https://github.com/irsync-dev/irsync/issues/535): grouping the older issues under parent issues.
- [#24](https://github.com/irsync-dev/irsync/issues/24): the foundational issue, the one exempt from `type:`.
- `.github/labels.toml`: every label and its rule.
- `tools/labels.py`: `check` and `apply`.
- `AGENTS.md`, "Labels": what agents do.
- [ADR-0029](ADR-0029-repository-governance-and-hardening.md): the
  repository's other settings kept as code.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): the Windows
  port that the first project tracks.
