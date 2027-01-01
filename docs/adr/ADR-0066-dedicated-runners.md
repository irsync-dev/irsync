# ADR-0066: Core maintainers' CI jobs on dedicated runners

- **Status:** Accepted. Since
  [#1139](https://github.com/irsync-dev/irsync/issues/1139) these runners keep
  Rust's folders on their own disks and use no `rust-cache`. Amended by
  [ADR-0069-dedicated-arm64-runners](ADR-0069-dedicated-arm64-runners.md): the
  arm64 Linux, Mac and FreeBSD jobs move to dedicated runners too.
- **Date:** 2026-12-23
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`
- **Issues:** [#1119](https://github.com/irsync-dev/irsync/issues/1119)
- **Pull requests:** none yet
- **Supersedes:** none

## Summary

CI sends the core maintainers' Linux x86_64 and FreeBSD jobs to dedicated
self-hosted runners, and everyone else's jobs to GitHub's runners as
today. The `changes` job decides, once per run, with a rule that is
stricter than the gate on the runners: a job goes to a dedicated runner
only if a core maintainer is behind all of it. Releases stay on GitHub.

## Context

### What the maintainers want

- **Shorter waits for their own pull requests.** CI runs on GitHub's free
  plan: about 20 jobs at once for the whole repository (AGENTS.md), so a
  pull request often waits for runners before its builds start.
- **Nothing changes for anyone else.** Pull requests of contributors, forks
  and Dependabot keep running on GitHub's runners, as today.
- **A way back.** When the dedicated runners are down, one switch sends
  all jobs back to GitHub's runners. It is turned by hand; nothing checks
  the runners automatically.

### The dedicated runners

- 14 runners, registered for this repository only:
  - 6 `large`: Debian 13, 4 cores, 10 GB of memory, 80 GB of disk;
  - 6 `small`: Debian 13, 2 cores, 4 GB of memory, 30 GB of disk;
  - 2 FreeBSD 14 `large`: 4 cores, 8 GB of memory, 80 GB of disk.
- Their labels: `self-hosted`, `zrh`, the system (`debian-13` or
  `freebsd-14`), `amd64` and the size (`large` or `small`). A job
  picks one with `runs-on: [self-hosted, zrh, debian-13, amd64, large]`.
- Each runs one job at a time, as the user `runner`, with `sudo`
  without a password, like GitHub's runners. Unlike GitHub's, they are
  not wiped between jobs: what a job installs stays.
- They have git, curl, Python 3, a C compiler, make, pkg-config,
  shellcheck and rustup (Debian); bash, curl, git, pandoc, Python 3,
  rustup-init and uv (FreeBSD). Node.js runs the JavaScript actions.
  Anything else a job installs itself, as on GitHub's runners.
- **A gate** on each runner checks every job before it starts, from who
  is behind it: who started the run and who restarted it, for a pull
  request also its author and the owner of the repository its branch is
  in. If any of them is not on the gate's allow list, the gate kills the
  job and CI reports it failed. The runners are set up outside this
  repository, together with that list.

### How CI picks its runners today

Every job names a GitHub runner: `ubuntu-latest` or `ubuntu-26.04`,
or the matrix's `runner` (`check`, `release-build`). `check.yml` takes
the runner as an input. Every job of `ci.yml` but `changes` needs
`changes`. `freebsd.yml` builds FreeBSD in a VM on `ubuntu-26.04`,
either by hand or called by `prerelease-extra.yml`, whose tarball is
released.

## Decision

### 1. The rule

A job runs on a dedicated runner only if all of these hold:

- the dedicated runners are on: the repository variable
  `DEDICATED_RUNNERS` is not `off`;
- the run is not a prerelease run (`inputs.plan` is not set), and not a
  call of `freebsd.yml` from `prerelease-extra.yml`;
- the event is `push`, `pull_request` or `workflow_dispatch` (a
  hand-started `freebsd.yml`; `ci.yml` only sees it inside a prerelease
  run, which the line before sends to GitHub);
- `github.actor` and `github.triggering_actor` are core maintainers;
- for a pull request, its author is a core maintainer and its head branch
  is in this repository, not in a fork.

The core maintainers are the logins in the repository variable
`DEDICATED_RUNNER_USERS`, separated by commas or spaces, compared
without regard to case. An empty or missing variable means nobody.

Everything else goes to GitHub's runners, including any event or call
that reaches `changes` and is not listed above. A rule stricter than the gate is
safe: a job that could have run on a dedicated runner only runs slower on
GitHub. A job the gate would refuse must never be sent there.
`DEDICATED_RUNNER_USERS` must therefore name nobody who is not on the
gate's allow list.

### 2. Where it is decided

A new program, `.github/scripts/dedicated-runners.py` with its `.sh` and
`.cmd` wrappers like the other scripts, applies the rule. It reads the
event from `GITHUB_EVENT_PATH` and the rest from the environment, and
prints four lines for `$GITHUB_OUTPUT`:

```
dedicated=true
large=["self-hosted","zrh","debian-13","amd64","large"]
small=["self-hosted","zrh","debian-13","amd64","small"]
freebsd=["self-hosted","zrh","freebsd-14","amd64","large"]
```

`dedicated` is `false` when the rule says GitHub; the labels are always
the same. A moved job takes the labels when `dedicated` is `true`, and
otherwise the GitHub runner it names today, so nothing changes for runs on
GitHub's runners:

```
runs-on: ${{ needs.changes.outputs.dedicated == 'true' && fromJSON(needs.changes.outputs.small) || 'ubuntu-latest' }}
```

The program never fails: on anything it cannot read, it says `false` and
why on stderr.

`changes` runs it as a step of its own and passes its three lines on as
outputs.

### 3. Which jobs move

| Job | Today | Dedicated |
|---|---|---|
| `check` x86_64-unknown-linux-musl (`check.yml`) | ubuntu-26.04 | large |
| `release-build` x86_64-unknown-linux-musl | ubuntu-26.04 | large |
| `fuzz-build` | ubuntu-latest | large |
| `typecheck` | ubuntu-26.04 | large |
| `workflows`, `shellcheck`, `deny`, `deny-license-check`, `web-app` | ubuntu-latest | small |
| `freebsd.yml`, started by hand | ubuntu-26.04 + VM | FreeBSD |

`typecheck` runs clippy for every platform: on a small runner, without a
cache, it took more than 30 minutes, against 5 on GitHub's.

These stay on GitHub's runners:

- `changes` itself, and `CI result`, which must report even when the
  dedicated runners are down;
- `dependency-review`, CodeQL, the book and the site;
- Windows, macOS and every arm64 job: the dedicated runners are x86_64
  Linux and FreeBSD only;
- every release and publish workflow, and `freebsd.yml` when
  `prerelease-extra.yml` calls it: what we ship is built on a fresh
  machine.

A job's name stays as it is, so the required checks don't change. Its
`timeout-minutes` stays too: time waiting in the queue does not count
against it.

A moved job installs what it needs that GitHub's Ubuntu image has and
the runners lack, as its steps already do with `apt-get` and the
install actions. The first runs on the runners show what is missing.

Each runner is a machine of its own that runs one job at a time, so jobs
never share a work folder. `rust-cache` keeps working as today: it
restores from and saves to GitHub's cache, under the same keys.

### 4. FreeBSD

`freebsd.yml` has no `changes` job. A first job of its own, `runners`,
runs the same program from the workflow's own commit (not from the ref it
builds), and passes its answer on to the build job. Two cases take
GitHub's VM whatever the rule says:

- a call from `prerelease-extra.yml`, which builds what is shipped;
- a run with `ref` set: that ref may hold code nobody vetted, even a fork's
  pull request (`refs/pull/N/head`), and the runner's user has `sudo`. To
  build a branch on the dedicated runner, start the run on that branch
  (`gh workflow run freebsd.yml --ref BRANCH`) and leave `ref` empty.

In those two cases `runners` does not run at all. When it runs and fails,
for a hiccup at GitHub or a failed download of uv, the build still runs, in
GitHub's VM: the build job asks only that the book was built
([#1143](https://github.com/irsync-dev/irsync/issues/1143)).

On a dedicated FreeBSD runner the build job does not start a VM. It runs
`.github/scripts/freebsd-vm.sh --here` on the runner itself: the build runs
as the runner's user, `runner`, in the checkout, and nothing runs as root
([#1137](https://github.com/irsync-dev/irsync/issues/1137)). The runner is
not wiped, and the next job's checkout must be able to delete what a run
left behind, also one that died halfway.

One exception since
[#1344](https://github.com/irsync-dev/irsync/issues/1344): the script makes
and removes a FAT32 volume with `sudo`, for the tests of FreeBSD's FAT
driver. It is in the runner's home folder, outside the checkout, and belongs
to `runner`. Each run first removes the one a dead run left behind.

The packages the build needs are installed in advance, where the runners
are set up. The script holds the list, the same one it installs in GitHub's
VM. It first checks that each is there, and stops with the names of those
that are missing. So when irsync moves its Python pin, the FreeBSD runners
need the new `python3XX` package before the next build on them.

The steps before and after (the book, the monitor's summary, the upload)
stay the same; only the build step has two forms, one per runner.

### 5. Checks

- Unit tests for the program in `.github/scripts/tests/`, one per line of
  the rule, and these cases: an outsider's pull request started by a core
  maintainer; a core maintainer's pull request from a fork; a re-run by
  somebody not on the list; the variable empty, missing or with odd
  spacing and case; `DEDICATED_RUNNERS=off`; a prerelease run; an event
  that is not `push`, `pull_request` or `workflow_dispatch`; an
  unreadable event file.
- Every `rust-cache` step sets `prefix-key` to `v0-rust-dedicated` on a
  self-hosted runner and to the default `v0-rust` elsewhere: a Debian
  runner must not restore what an Ubuntu runner built, or the other way
  round, as rust-cache's key names the OS (Linux) but not the system.
  GitHub's runners keep their caches as they are.
- `test_workflow_policy.py`: every job in the table above takes its
  `runs-on` from `changes` (or, in `freebsd.yml`, from its first job);
  no other job does; `changes` and `CI result` stay on GitHub's runners;
  no release or publish workflow names a self-hosted label.
- AGENTS.md: its section on CI's capacity says that core maintainers'
  jobs run on dedicated runners, and how to turn them off.

### 6. Turning it on

The two repository variables are set by a maintainer with admin rights,
before the pull request of this change runs CI:

```
gh variable set DEDICATED_RUNNER_USERS --body "<the core maintainers' logins>"
gh variable set DEDICATED_RUNNERS --body on
```

A pull request runs the workflows of its own branch, so this change's
pull request is the first run on the dedicated runners. Without the
variables everything stays on GitHub's runners.

## Not part of this

- arm64 dedicated runners. They will come later; the rule then gains an
  output.
- Caching beyond what `rust-cache` does today.
- Keeping the list in one place for both the gate and this repository.
  The variable is set by hand, next to the gate's list.

## Considered

- **An expression in each job's `runs-on`**, such as
  `github.actor == '…' && … || 'ubuntu-latest'`. No program, but the
  rule copied into about ten places, without tests, and easy to get wrong
  in one of them.
- **A second CI workflow** for the core maintainers' runs. Each file
  simple, but 900 lines doubled, and `CI result`, a required check, would
  have to come from either file.
- **Matching the gate's rule exactly.** It also allows other events and
  forks of listed users. Being stricter costs a little speed in rare
  cases, and keeps the two rules from having to change together.

## Consequences

- The core maintainers' pull requests use dedicated runners for the Linux
  x86_64 jobs and GitHub's for the rest. The GitHub queue is shorter for
  everyone.
- If the dedicated runners are down, a core maintainer's jobs wait in the
  queue until a runner is back or the job's timeout ends.
  `DEDICATED_RUNNERS=off` sends new runs to GitHub.
- "Re-run failed jobs" does not run `changes` again: the jobs keep where
  it sent them. If someone not on the list re-runs a core maintainer's
  failed jobs, the gate kills them; re-running all jobs decides afresh.
- A job the gate kills fails like any other failed job; `CI result`
  treats it as a failure.
- What a job leaves on a dedicated runner (packages, files outside the
  work folder) is there for the next job. The steps that install what they
  need already work that way on GitHub's runners and still do.
- A core maintainer added to the variable but not yet to the gate gets
  failing jobs until the gate's list follows.

## Left to the builder

- How `check.yml` takes a JSON list for its `runner` input next to the
  plain names the Mac's `macos.yml` passes, for example
  `fromJSON` when the value starts with `[`.
- How `freebsd.yml` tells a call from `prerelease-extra.yml` from a run
  by hand.
- The exact wording in AGENTS.md.
