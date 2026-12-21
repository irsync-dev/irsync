# ADR-0061: Stack pull requests on a quick local check

- **Status:** Accepted
- **Date:** 2026-12-20
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:tests`
- **Issues:** [#988](https://github.com/irsync-dev/irsync/issues/988); earlier work in [#492](https://github.com/irsync-dev/irsync/issues/492)
- **Pull requests:** [#995](https://github.com/irsync-dev/irsync/pull/995) (step 1), [#997](https://github.com/irsync-dev/irsync/pull/997) (step 2), [#1005](https://github.com/irsync-dev/irsync/pull/1005) (step 3)
- **Supersedes:** none. ADR-0043 (which target is tested when) stays as it is.

## Summary

CI takes about 38 minutes per pull request, and much of the work is a chain
of changes that build on each other. Today each link waits for the one
before it. From now on:

1. `tools/ci.sh quick` checks a change on the developer's Mac, with a goal
   of 30 seconds.
2. The next change starts at once, on a branch on top of the previous one.
3. Every pull request still runs the full CI, and merges itself when
   `CI result` is green.

Nobody waits for the full run unless it fails. `main` is as protected as
before.

## Context

### What the maintainer wants

CI speed is the biggest limit on the development of irsync. The goal is an
average wait of 30 seconds. Parent issues often have many child issues,
each building on the one before it, so a wait between two children is paid
again and again: five children in a row cost over three hours of CI.

"Wait" here means the time until work on the next change can start. It does
not mean the time until a change is on `main`.

### CI today

Measured on 2026-12-19 and 20:

- The last 49 pull request runs that were not cancelled took 38 minutes at
  the median, with the time spent waiting for a runner.
- In run 50611612011, `tools/ci.sh check` took:

| Step | Linux x86_64 | macOS | Windows arm64 | Windows x86_64 |
| --- | --- | --- | --- | --- |
| `tools/tests` | 1.1 min | 1.4 min | not run | not run |
| `.github/scripts/tests` | not run | 3.1 min | 7.0 min | 6.2 min |
| Clippy, all features | 0.7 min | 0.6 min | 3.8 min | 4.9 min |
| Netstress fault binaries | 0.5 min | not run | 3.0 min | 4.4 min |
| Building the tests | 5.0 min | 3.0 min | 6.5 min | 9.1 min |
| Running the tests | 9.3 min | 9.2 min | 7.4 min | 8.6 min |
| **The whole step** | **19.9 min** | **17.9 min** | **29.5 min** | **34.9 min** |

  The columns leave out small steps, so they do not add up to the total.
- Of the last eight failed pull request runs, three failed only on macOS or
  Windows ([#948](https://github.com/irsync-dev/irsync/pull/948), [#901](https://github.com/irsync-dev/irsync/pull/901), [#976](https://github.com/irsync-dev/irsync/pull/976)), and each had a failure that came
  from its own change. So those systems must keep blocking the merge.

### The Mac today

Measured on an M4 Max with 16 cores, while other sessions were building:

- A change to `irsync-cli` took 5.7 minutes for clippy, the build and every
  affected test.
- Clippy over the whole workspace took 5 to 12 seconds.
- Clippy and the changed crate's unit tests, built with the flags of the
  whole workspace, took 17 to 36 seconds for `irsync-daemon`, `irsync-cli`
  and `irsync-platform`, and 76 seconds for `irsync-engine`. An earlier
  run for `irsync-engine`, with the machine less busy, took 20 seconds.
- `cargo nextest run -p CRATE` switches the features of the dependencies and
  builds them again. With `--workspace --all-features` and a filter, the
  build for `irsync-cli` took 9 seconds instead of 31.
- Two end-to-end files, `resume` and `cli`, took another 18 to 89 seconds.
- The first build in a new worktree took about 4 minutes. With a copy of
  another worktree's build folder (`cp -c`, no extra space on APFS) it took
  about 2: one to copy 17 GB of files, one to build the workspace's own
  crates again.
- macOS scans each new program with XProtect the first time it runs. The
  153 MB debug `irsync` took 1 to 17 seconds, and eight copies at once
  seemed to be scanned one after another. A hard link to a scanned file is
  not scanned again. `onboard_e2e` and `ssh_client`, which copy `irsync`,
  took 64% of all test time in a full run. Measured again for step 4: the
  copies scanned there are the ones irsync's own install over ssh writes
  into each test's server home, which is what those tests check, and the
  one copy in `onboard_e2e` that a link could replace runs only on Linux.

## Goals

- Work on the next change of a stack starts 30 seconds after the last one is
  ready. This is an average over ordinary changes, in a worktree that is
  already built, on a Mac that is not overloaded. A new worktree's first
  build is not counted.
- A chain of changes lands without anyone watching it, also with the Mac
  asleep.
- A pull request merges only after the full CI passed on it, on every Tier 1
  target, as today. As today, that run may be against a slightly older
  `main`. ADR-0029 turned down the rule that a branch must be up to date,
  and a merge queue would add a full run to every merge.
- The full run gets shorter: the Windows jobs' check step takes at most 25
  minutes.

## Not goals

- A full CI run in 30 seconds. Setting up a GitHub runner takes over a
  minute, and one test alone takes 103 seconds.
- Paid runners, or the maintainer's Mac as a GitHub runner. The repository is
  public, and a pull request could then run code on that Mac.
- Fewer tests in CI, or a lower tier for any target.

**What would make this a failure:** a `main` that breaks more often, a
`quick` that people skip because it is slow, or a stack that needs more
care than the wait it saves.

## Decision

### 1. `tools/ci.sh quick`

A new job in `tools/ci.py`. It runs only when named, on every system, and
CI does not run it. It runs:

1. `cargo fmt --all --check`.
2. Clippy as `check` runs it first: the whole workspace, all targets, all
   features. This also proves that every crate using the changed one still
   compiles. It runs beside the tests, in a build folder of its own
   (`target/quick-clippy`, 1.7 GB), because cargo locks the folder it uses.
3. The unit tests of each crate the change touches, without ten that take
   over 4 seconds each (the nextest profile `quick-units`).
4. The integration test files the change touches.

Rules:

- **What changed** is the diff from the merge base with `--base REF` to the
  working tree, uncommitted and new files included. `REF` is `origin/main`
  unless given. In a stack it is the branch below, so a change is not
  charged for the ones under it.
- A change to `Cargo.toml`, `Cargo.lock` or the toolchain runs the unit
  tests of every crate. A change with no Rust in it runs only step 1.
- A change to the shared test helpers (`tests/common`) is compiled by
  clippy, and runs no tests by itself.
- The tests are built with `--workspace --all-features`, always, so the
  build folder is not rebuilt for another set of features.
- **Slow test files are left to CI**, even when the change touches them:
  `onboard_e2e`, `ssh_client`, `ssh_release`, `show_debug_e2e`,
  `backpressure` and `blocking_pool`. The list is a nextest profile,
  `quick`, in `.config/nextest.toml`.
- **The integration tests get 30 seconds.** What has not finished by then is
  stopped and counted as left to CI, not as failed. So one slow file cannot
  hold up the work.
- It ends with the time it took and one line naming what it left to CI. It
  never says only "passed".

`quick` replaces the rule in `AGENTS.md` to run `tools/ci.sh check` and
`typecheck` before every push. Both stay for when a change is risky, or to
look into a failure in CI. `typecheck` is still worth a run by hand after a
change to `irsync-platform`.

### 2. Stacks, with every pull request against `main`

A change that builds on one not yet on `main` starts from that branch. Its
pull request still has `main` as its base. Its description says
`Stacked on #N`.

- **GitHub's rules cover all of them.** `CI result` is required only for
  `main`. A pull request into another branch could merge with no check.
- **No tool has to run.** Nothing has to be pointed at `main` later, so a
  stack lands with the Mac asleep.
- **Any order is safe.** The run of a pull request tests everything below it
  too. If an upper one is green first and merges, it brings the lower ones
  with it, tested together.

**A stack lives in one worktree**, with a branch for each pull request. Its
changes are not independent, and the build stays warm from one to the next.
The worktree is named after the first issue, or after the parent issue when
the stack covers its children. Independent changes keep a worktree each.

The price: until the lower one lands, the upper one's page on GitHub shows
the changes of both. A link to the comparison with the branch below goes in
the description.

Stacks merge with a merge commit, never squash or rebase, which would make
new commits and cause conflicts in every branch above.

When a lower change needs a fix, commit it there and merge that branch into
each one above, in order. Do not rebase. Each push starts a new run and
cancels the old one. Turn auto-merge off on the branches above first, so
none of them lands without the fix.

### 3. Auto-merge

When a session is done with a pull request, it turns on auto-merge
(`gh pr merge --auto --merge`) and goes on. A pull request the maintainer
wants to read first stays without it; the maintainer says so, or the session
asks when it is unsure. One with a draft ADR gets its number before
auto-merge is turned on.

**A hold covers everything above it.** An upper pull request brings the lower
ones with it, so auto-merge goes on from the bottom up, and only when it is
on for every pull request below. A hold that comes later turns it off above
too. Work on the upper ones can go on meanwhile. This is a rule for sessions;
nothing in CI enforces it.

**When `main` is red**, no session turns on auto-merge until it knows why.
The session that notices it first files the issue, or fixes it when its own
change is the cause. Each session looks at the newest finished run of `main`
before it turns on auto-merge.

The session that opened a pull request keeps watching its run. When a run
fails, that comes before new work on the stack. A flaky test gets its issue,
as now, and the job is run again.

The repository setting that deletes a branch after its merge stays off: it
would cover every pull request in the repository. The session that cleans up
after a merge deletes the branch, also when GitHub did the merge.

### 4. A shorter full run

- **Windows runs the tests of `.github/scripts/tests` in a job of their
  own**, on x86_64 only, next to the others. This takes 6 to 7 minutes off
  both Windows jobs. These are Python scripts, and the processor makes no
  difference to them.
- **The Windows jobs leave out clippy.** `typecheck` runs the same clippy for
  both Windows targets on every pull request. This takes 4 to 5 minutes
  off. It is left out only on GitHub; a Windows machine of one's own still
  runs it.

That brings the longest job from about 35 to about 24 minutes. The new job
is one more that `CI result` waits for.

**A CI run on `main` finishes** (added with step 3). Every push to `main` used
to cancel the run before it ([#927](https://github.com/irsync-dev/irsync/issues/927)), so `main` went hours without a finished
run when merges came fast, and auto-merge makes them come faster. The rule
about a red `main` needs a recent result. So the running one finishes, and
only the newest push waits behind it. That is still one run at a time.

### 5. Tests that suit the scanner

- ~~Where a test puts a copy of `irsync` somewhere and does not change it, it
  makes a hard link, and copies only when linking fails.~~ Dropped: measured
  on a Mac on 2026-12-21, it would save almost nothing (see Context).
- The integration tests of `crates/irsync` are about 100 programs. Merging
  them into a few means less to link and less to scan, in CI too. This is
  the largest piece, so it comes last, and only if `quick` or the full run
  still misses its goal.

## Order of work

Each step is a pull request of its own, and useful without the next:

1. `quick`, with the new rules in `AGENTS.md` and the book.
2. Stacks and auto-merge: the rules in `AGENTS.md` and the book. Try them on
   one real chain of child issues.
3. The shorter Windows jobs.
4. ~~Hard links in the tests.~~ Dropped after measuring.
5. If still needed: fewer test programs.

## How we know it works

- `quick` is timed on the changes of the last 20 merged pull requests with
  Rust in them, in a warm worktree with no other build running: 30 seconds or
  less on average. If it misses that, the time left for integration tests
  shrinks first, then the slowest unit tests join the list left to CI, then
  step 5 moves up.

  Timed on 2026-12-20 on an M4 Max, while other sessions were building. The
  first version took 40 seconds on average. Leaving out the slowest unit tests
  and running clippy beside the tests brought that to 27 (median 26, at
  most 47; 13 of 20 took 30 or less). Two of the 20 were timed a second time,
  because the tests of `tools/` ran beside them. With the first times of
  those two the average is 31, and one of them failed: three tests of
  `irsync-stress` start a script they have just written, and waited more
  than 15 seconds for macOS to scan it. On a very busy Mac that can happen
  again.
- The first real stack of three or more lands by itself. It also has to show
  that GitHub marks a lower pull request as merged, and closes its issue,
  when an upper one brings it in.
- Two weeks later: the median time of a full run, and how often a run on
  `main` failed, against the numbers above.

## Approaches

| Approach | For | Against |
| --- | --- | --- |
| **Stacks, quick check on the Mac** (chosen by the maintainer) | Costs nothing; the Mac is fast and already has the build | Sessions share 16 cores |
| Stacks, quick check on a rented Linux machine | The Mac stays free; steady times | Costs money and upkeep |
| No stacks, full CI on paid machines | Simplest to work with | Every child still waits minutes for the one before |
| Merge after a quick check, full run afterwards | No wait at all | Three of the last eight failures would have broken `main` |

Within the chosen one, the other way to stack is to give each pull request
the branch below as its base. GitHub then shows only its own changes, but
someone has to point it at `main` at the right moment, and until then
nothing stops it from merging unchecked.

## Left to the builder

- How `quick` maps files to crates and test files, and its exact output.
- Whether a script makes a new worktree with a copy of an existing build
  folder, which halves the first build.
- The name and the details of the new Windows job. The tests in
  `.github/scripts/tests/test_workflow_policy.py` must follow it.

## Consequences

- A failure on Windows or macOS shows up when work has already moved on. The
  fix then has to go up the stack, and CI runs again for each branch above.
- More full runs at the same time, so more waiting for runners. If that eats
  the gain, the upper branches of a stack can wait for the lower ones.
- The macOS scan can be turned off for programs started from a terminal
  (Developer Tools, in System Settings). It may make `quick` faster, but
  was not tested, and nothing here depends on it.
