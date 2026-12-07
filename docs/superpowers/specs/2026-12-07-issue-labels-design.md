# Labels, milestones and sub-issues for irsync's issues

Issue: #529. Date: 2026-12-07.

## Why

The maintainer wants to find work by area: "the Windows issues", "the
flaky tests", "what I can do without a NAS". Today none of the 82 open
issues has a label, so that takes a search through titles and text. Almost
every issue is written by an agent (`/maw:capture`), so agents should set
the labels as they write or change an issue, by written rules.

## Goals

- Every open issue can be found by system, kind of work and part of irsync,
  with a GitHub search such as `is:open label:os:windows label:type:flaky`.
- Agents apply the rules without being asked: when they create an issue,
  and when they change one.
- The labels and their rules live in one file in the repo, reviewed in pull
  requests like code.
- The 82 open issues get labelled once, #24 included.

Non-goals: labelling pull requests (Dependabot's labels stay as they are);
a GitHub workflow that labels issues by itself (approach C below; maybe
later); priorities.

Anti-goals: so many labels that an agent guesses; labels that repeat what a
milestone or a sub-issue already says. A project doesn't count here: its
issues keep their `os:` and `area:` labels, so searches keep working.

## Approaches

- **A. Rules in a file, a script, and a short section in `AGENTS.md`**
  (chosen). Every agent reads `AGENTS.md`, and `/maw:capture` follows it.
- **B. A skill in the repo** (`.claude/skills/label-issues/`). Only Claude
  reads it, only when called; it needs a `.gitignore` exception. Kept in
  reserve if the rules grow more steps than `AGENTS.md` should carry.
- **C. A workflow that runs an agent on every new issue.** Needs an API key
  as a secret, costs per issue, adds a workflow to review. Few issues come
  from people today, so it adds little.

## The dimensions

| Dimension | Where | Rule |
|---|---|---|
| Kind of work | label `type:` | exactly one |
| Part of irsync | label `area:` | one or more |
| System | label `os:` | only when specific to that system |
| Waiting on others | label `blocked:upstream` | when it waits on another project's release or fix |
| Needs a machine | label `needs:hardware` | when it needs hardware beyond a Linux box |
| Size | label `size:small`, `size:large` | optional |
| Release | milestone | see "Milestones" |
| Feature | sub-issues of a parent issue; a project when too large | see "Features" |

### Labels

`type:` (exactly one)
- `type:bug`: irsync does something wrong.
- `type:flaky`: a test that sometimes fails. Not `type:bug` as well.
- `type:feature`: something new for people who run irsync.
- `type:docs`: the book, the README, the site's text.
- `type:chore`: tooling, CI, refactoring, dependencies.
- `type:research`: find out, measure or decide; no code promised.

`area:` (one or more)
- `area:protocol`: the wire protocol, sessions, resume (irsync-proto, engine).
- `area:daemon`: the server side and its admin service.
- `area:client`: the command line, its output and the TUI.
- `area:fileset`: fileset (and filegen, pbwalk).
- `area:book`: the book.
- `area:site`: the website and landing page.
- `area:ci`: CI, the release workflows and the dev tools.
- `area:packaging`: installers, Homebrew, apt, dnf, winget, containers.
- `area:perf`: speed, CPU, memory, network tuning.
- `area:tests`: test harnesses (stress, netstress, netsim) and test code.
- `area:network`: iroh, QUIC, the relay, UDP buffers, noq.
- `area:security`: the handshake and key exchange, keys, SECURITY.md.
- `area:platform`: irsync-platform, the calls that differ by system.
- `area:telemetry`: logs, traces and metrics.
- `area:foundational`: the project's foundational issue, #24, and nothing
  else. It stays the only label on #24: `check` doesn't ask it for a
  `type:`. (Exempting it from `type:` is my call.)

`os:` (only when specific): `os:linux`, `os:macos`, `os:windows`,
`os:freebsd`.

Others: `blocked:upstream`, `needs:hardware`, `size:small`,
`size:large`.

Each label's description on GitHub is its rule, word for word from the file.
Colours: one colour per dimension, so a glance at the list shows the
dimension.

### GitHub's default labels

- `bug`, `enhancement`, `documentation`: replaced by `type:`; deleted
  after the backfill.
- `duplicate`, `invalid`, `wontfix`, `question`: deleted; GitHub's
  close reasons ("not planned", "duplicate of") say the same.
- `good first issue`, `help wanted`: kept; GitHub shows them to newcomers.
- `accessibility`: kept.
- `dependencies`, `github_actions`, `rust`: kept; Dependabot puts them
  on its pull requests.
- `later`: deleted; the milestone "Post 1.0 Ideas" says the same. Its one
  open use is already gone (all three issues are closed).

### Milestones

The release train is a milestone, not a label: an issue sits in at most
one, and GitHub shows each milestone's progress. Today there are two,
"irsync-0.1.0 stable" and "Post 1.0 Ideas".

Which release an issue belongs to is the maintainer's call. An agent leaves
the milestone empty unless the maintainer has named one; an empty milestone
means "not planned for a release yet".

### Features

A feature with several parts is a parent issue with its parts as
sub-issues (GitHub's own parent and child issues). Agents add a new issue
as a sub-issue when it is part of a feature that already has a parent.

When a feature grows too large for one parent issue (many parts, parts with
parts of their own, or work that wants columns such as "in review"), an
agent suggests a GitHub project for it, and the maintainer decides. The
Windows port is the first: a project "Windows port" with the issues now
mainly about Windows (#174, #377, #391, #417, #418, #422, #467, #472, #479,
#493, #494, #496).

The project belongs to the irsync-dev organisation, so it is public like
the repo. (My call.) Projects need a `gh` login with the `project` scope
(`gh auth refresh -s project`); the maintainer runs that once.

## The parts

1. **`.github/labels.yml`**: every label: name, colour, description (the
   rule). The only place labels are defined.
2. **`tools/labels.py`** (with `labels.sh` and `labels.cmd`, run by uv
   like the other tools; tested in `tools/tests/test_labels.py` without the
   network):
   - `check`: prints each difference between the file and GitHub's labels,
     and each open issue that breaks the rules: no `type:`, two `type:`,
     no `area:`, a label the file doesn't have. Exit 1 if any. Only reads.
   - `apply`: creates and updates GitHub's labels to match the file. With
     `--prune`, deletes labels the file doesn't have. Never touches issues.
   Same verbs and style as `tools/github_settings.py`.
3. **`AGENTS.md`**: a section "Labels" (about ten lines): give every issue
   you create or change one `type:`, at least one `area:`, and the other
   labels where they fit, from `.github/labels.yml`; leave the milestone to
   the maintainer; add parts of a feature as sub-issues; suggest a project
   when a feature grows too large; run `tools/labels.sh check` after
   labelling. When an agent shows an issue draft before filing it (as
   `/maw:capture` does), the draft names its labels.
4. **The one-off labelling**: an agent proposes labels for all open issues
   as a table, the maintainer corrects it, the agent applies it with
   `gh issue edit`, then `tools/labels.sh check` passes. Labels only:
   grouping existing issues under parent issues (fileset sealing, the admin
   service) is a follow-up issue, not part of this pass. (My call.)
5. **The Windows project**: created after the `project` scope is granted.

## Left to the builder

- Exact colours.
- The file's format details, as long as it stays one plain YAML list. (The
  tool runs under uv, so it may depend on a YAML library.)
- The wording of the `AGENTS.md` section, in the file's style.
- Whether `check` is wired into `tools/ci.sh`: it needs the network and a
  logged-in `gh`, so probably not.
