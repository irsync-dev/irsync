# From an edit to main

This page follows a change from the moment you save a file to the moment
it is on `main` and on the staging site. It names every check that runs
on the way, where it is defined, what it runs, and how long it takes. Read
it to understand why a push or a pull request takes as long as it does,
and where to start when you want it to take less.

The checks themselves live in one place, [`tools/ci.py`](../../../tools/ci.py)
(run as `tools/ci.sh`). The GitHub workflows only install tools and call it,
so what runs on your machine and what runs on GitHub is the same code. The
setup of a checkout is in [Set up a development checkout](setup.md), and
the kinds of test in [Testing](testing.md).

The times on this page were measured on GitHub's runners on 2026-12-10, on
the pull request that added diagrams to this book and the push of its merge
to `main`. They move by a few minutes from run to run, and they grow with
the code. Treat them as proportions, not promises.

## The big picture

A change passes three stages. Each later stage is slower than the one
before, and runs on more kinds of machine.

```d2
grid-columns: 1
grid-gap: 70

machine: "1. On your machine: seconds to minutes, as often as you like" {
  grid-rows: 1
  grid-gap: 40
  test: "edit, then\ncargo test"
  commit: "git commit\n(pre-commit hook)" {shape: hexagon}
  quick: "tools/ci.sh quick"
  push: "git push\n(pre-push hook)" {shape: hexagon}
  test -> commit -> quick -> push
}

pr: "2. The pull request: ~20 min per push" {
  grid-rows: 1
  grid-gap: 40
  open: "gh pr create"
  ci: "CI workflow\n~20 min"
  result: "CI result\n(required)" {class: aqua-soft}
  merge: "merge" {shape: circle}
  site: "Site check\n~3 min\n(a CI job)"
  open -> ci -> result -> merge
  open -> site -> result
}

main: "3. On main: after the merge, gates nothing" {
  grid-rows: 1
  grid-gap: 40
  ci2: "CI again, ~20 min,\nor ~2 min when the PR\nrun tested the same tree"
  site: "Site workflow\n~3 min"
  dev: "dev.irsync.org" {shape: cloud}
  other: "CodeQL, Scorecard,\nRelease tooling"
  site -> dev
}

machine.push -> pr.open
pr.merge -> main.ci2
```

| Stage | What gates it | Typical time |
| --- | --- | --- |
| Your machine | Two git hooks, and what you choose to run | seconds (hooks), about half a minute (`tools/ci.sh quick`), many minutes (`tools/ci.sh check`) |
| Pull request | `CI result`, the one required check | ~20 min, set by the slowest job (Windows or macOS) |
| `main` | Nothing blocks; failures show on the commit | ~20 min for CI, ~3 min for the site |

Two rules shape all of it. First, only `CI result` is required to merge.
Every other workflow reports, but cannot stop a merge (`CI result` looks
up how the macOS one ended). Second, nothing
on `main` is gated after the merge: if the push to `main` fails, the
commit is already there, and the next pull request has to fix it.

## 1. On your machine

```d2
direction: down

edit: "Edit code"
everyday: "cargo test -q --workspace\n--all-features --no-fail-fast\n(skips 5 slow netstress tests)"
commit: "git commit"
precommit: "pre-commit hook\n(.githooks/pre-commit)" {shape: hexagon}
quick: "tools/ci.sh quick\n(clippy and the closest tests)"
risky: "Risky change?" {shape: diamond}
check: "tools/ci.sh check, typecheck\n(what CI runs, many minutes)" {style.stroke-dash: 3}
others: "tools/ci.sh JOB\n(deny, workflows, ...)\nwhen you touched them" {style.stroke-dash: 3}
push: "git push"
prepush: "pre-push hook\n(.githooks/pre-push)" {shape: hexagon}
pr: "gh pr create"

edit -> everyday: "while you work"
everyday -> edit: "fix"
everyday -> commit
commit -> precommit: "always runs"
precommit -> quick
quick -> risky
risky -> check: "yes"
risky -> others: "no"
check -> others
others -> push
push -> prepush: "always runs"
prepush -> pr
```

Only the two hexagons are enforced, and only once you have turned the
hooks on (`git config core.hooksPath .githooks`, once per clone). The rest
is a convention that `AGENTS.md` and [Before pushing](setup.md#before-pushing)
ask for: `tools/ci.sh quick` before you push, then go on with the next
change while CI runs the rest.

### The everyday run

```sh
cargo test -q --workspace --all-features --no-fail-fast
```

This is plain `cargo test`, not nextest. It builds and runs every test of
the workspace except the five netstress tests marked `#[ignore]`, which
take minutes and build the fault binaries into `target/netsim/debug` the
first time. It is the fastest full answer to "did I break anything".
When one test is all you need, name it:
`cargo test -p irsync --test resume`.

### The pre-commit hook

[`.githooks/pre-commit`](../../../.githooks/pre-commit) guards one thing:
the Windows text man pages checked in under `crates/irsync-man/pages`,
which are built from book chapters and must match them.

```d2
direction: down

start: "git commit"
staged: "Does the commit stage a file under\nbook/src/reference/, book/src/fileset/reference.md,\npackaging/man/, tools/build-man.* or\ncrates/irsync-man/pages/ ?" {shape: diamond}
pass: "commit goes ahead\n(instant)" {class: aqua-soft}
copy: "copy the staged files\n(git checkout-index) to a temp dir"
build: "tools/build-man.sh --format text\n--platform windows --check"
r: "result" {shape: diamond}
ok: "commit goes ahead" {class: aqua-soft}
stale: "refused: a page is out of date\n→ rebuild, git add, commit again" {class: danger-soft}
pandoc: "refused: wrong pandoc\n→ tools/dev-setup.sh" {class: danger-soft}

start -> staged
staged -> pass: "no (most commits)"
staged -> copy: "yes"
copy -> build -> r
r -> ok: "0"
r -> stale: "1"
r -> pandoc: "3"
```

It checks what is staged, not your working tree, so a fix you have not
staged does not count. The comparison needs the exact pandoc named in
`crates/irsync-man/pages/pandoc-version`, because another version wraps
lines differently. `git commit --no-verify` skips the hook, but CI checks
the same thing (in `tools/tests`), so that only moves the failure.

### The pre-push hook

[`.githooks/pre-push`](../../../.githooks/pre-push) refuses a push whose
commits are not `rustfmt`-clean.

```d2
shape: sequence_diagram

git: "git push"
hook: "pre-push hook"
wt: "temp worktree\n(per pushed ref)"
fmt: "cargo fmt"

git -> hook: "one line per ref:\nlocal sha, remote ref"
hook -> hook: "skip deletes (all-zero sha)"
hook -> wt: "git worktree add --detach SHA"
hook -> fmt: "cargo fmt --all -- --check (in the worktree)"
fmt -> hook: "diff, or clean"
hook -> wt: "remove"
hook -> git: "exit 0: push goes on\nexit 1: names the files, push stops"
```

It checks each pushed commit in a throwaway worktree, so what counts is
what the remote will receive: a formatting fix you have not committed does
not excuse the commit, and uncommitted mess does not block the push. It
only checks formatting, which takes a second or two. Everything else is up
to you, or to CI.

### How `tools/ci.sh` works

`tools/ci.sh` is a four-line stand-in that starts
[`tools/ci.py`](../../../tools/ci.py) under uv. The program does three
things in order.

```d2
direction: down

args: "tools/ci.sh [JOB...]"
named: "jobs named?" {shape: diamond}
given: "those jobs"
all: "every job in ALL_JOBS\nthat this system runs"
needs: "needs_JOB() for each job:\nis every tool there?\n(cargo-nextest, pandoc, actionlint, ...)"
missing: "stops before any job,\nnaming every missing tool" {class: danger-soft}
jobs: "job_JOB() for each job, in order;\nthe first failure stops the run"
passed: "ci.sh: passed: ..." {class: aqua-soft}

args -> named
named -> given: "yes"
named -> all: "no"
given -> needs
all -> needs
needs -> missing: "one missing"
needs -> jobs: "all there"
jobs -> passed
```

Checking for tools first means a missing `mandoc` fails in a second, not
ten minutes into a run. With no job named, which jobs run depends on the
system:

| System | Jobs in a bare `tools/ci.sh` |
| --- | --- |
| Linux | `workflows`, `shell-scripts`, `deny`, `deny-license-check`, `check`, `fuzz-build`, `release-build` |
| macOS | `workflows`, `shell-scripts`, `deny`, `deny-license-check`, `check` |
| FreeBSD | the macOS list, then `freebsd-build` |
| Windows (Git Bash) | `check` |

`quick`, `fuzz`, `miri`, `typecheck`, `web-app` and `freebsd-cross` run only when named. Every job is one
function, `job_NAME`, in `tools/ci.py`; the rest of this section goes
through them.

### `tools/ci.sh quick`

What a change needs before you go on with the next one (#988). CI does not
run it. It takes every file that differs from where the branch left
`origin/main`, or the branch given with `--base`, also files that are not
committed, and runs:

1. `cargo fmt --all --check`.
2. Clippy, as `check` does. This also compiles every crate that uses the
   changed one, and every test. It runs beside the next steps, and its
   output comes at the end.
3. The unit tests of each crate with a changed file, without the few that
   take over 4 seconds. After a change to a `Cargo.toml` or `Cargo.lock`,
   those of every crate.
4. The integration test files that changed. They get 30 seconds. What is not
   done by then is stopped and left to CI, not counted as failed. The
   slowest files never run here.

The `quick` and `quick-units` profiles in
[`.config/nextest.toml`](../../../.config/nextest.toml) hold the limit and
the lists of what is too slow.

A change with no Rust in it runs only the first step. The last line says how
long it took and what it left to CI.

The tests are always built for the whole workspace with all features, and
then filtered. With `cargo test -p CRATE`, the dependencies get other
features, and cargo builds them again. Clippy has a build folder of its own,
`target/quick-clippy` (1.7 GB), because cargo lets only one command at a time
use a folder.

### `tools/ci.sh check`

This is the full regression, and the same job runs on every CI runner. It
runs its steps one after another and stops at the first failure.

```d2
grid-columns: 1
grid-gap: 24

fmt: "1. Formatting and lock files (seconds)" {
  grid-rows: 1
  grid-gap: 16
  a: "cargo fmt --all --check"
  b: "rustfmt --check\nfuzz/fuzz_targets/*.rs" {style.stroke-dash: 3}
  c: "sync-fuzz-lock.sh --check\n(fuzz/Cargo.lock\nfollows Cargo.lock)" {style.stroke-dash: 3}
}
py: "2. The Python tests" {
  grid-rows: 1
  a: "python3 tools/run-unittests.py -s tools/tests\n(dev-setup, man pages, uv programs;\none worker per core)" {style.stroke-dash: 3}
}
lint: "3. Lint" {
  grid-rows: 1
  grid-gap: 16
  a: "cargo clippy --workspace\n--all-targets --all-features\n-- -D warnings" {style.stroke-dash: 3}
  b: "the same with\n--no-default-features\n(no OpenTelemetry)" {style.stroke-dash: 3}
}
test: "4. Test (more than half the time)" {
  grid-rows: 1
  grid-gap: 16
  a: "cargo nextest run --workspace\n--all-features --profile ci\n--run-ignored all" {class: danger-soft; style.stroke-width: 3}
  b: "cargo test --workspace\n--all-features --doc\n(nextest skips doc tests)"
}
ship: "5. What users see" {
  grid-rows: 1
  grid-gap: 16
  a: "site/tools/check.py on\nthe irsync the tests built:\nevery flag the book\nshows exists" {style.stroke-dash: 3}
  b: "cargo package --workspace:\neach crate builds from\nits packed files" {style.stroke-dash: 3}
}
win: "6. Windows only" {
  grid-rows: 1
  grid-gap: 16
  a: "smoke run: filegen → fileset\n→ irsync daemon → irsync\npull → fileset check;\nfilegen changes, pull again" {style.stroke-dash: 3}
  b: "every .cmd stand-in\nruns with --help" {style.stroke-dash: 3}
}
```

The dashed steps do not run everywhere:

| Step | Linux | macOS | Windows |
| --- | --- | --- | --- |
| fuzz target formatting | yes | yes | no |
| `tools/tests` | your machine yes, on GitHub the x86_64 job only | yes | no |
| fuzz lock check | yes | yes | your machine yes, GitHub's no |
| `.github/scripts/tests` | no: the `workflows` job | yes; on GitHub only when the change touches `.github/`, `tools/` or `packaging/` | your machine yes, GitHub's no: the `windows-scripts` job |
| clippy, all features | your machine yes, GitHub's no: the `typecheck` job | your Mac yes, GitHub's no: the `typecheck` job | your machine yes, GitHub's no: the `typecheck` job |
| clippy without default features | yes | yes | no |
| build `irsync` and check the book's flags | yes | yes | no |
| `cargo package` | your machine yes, on GitHub the x86_64 job only | your Mac yes, GitHub's no | no |
| smoke run and `.cmd` stand-ins | no | no | yes |

On GitHub's macOS runners nextest uses the `ci-macos` profile, which
leaves out the `backpressure`, `blocking_pool` and netstress end-to-end
tests: Linux runs them, and they test code that is the same on every
system. On GitHub's Windows runners the `ci-windows` profile leaves out
the `backpressure` and `blocking_pool` tests for the same reason, but
runs the netstress end-to-end tests.

#### Where its time goes

The time of each step inside `tools/ci.sh check` on the four pull request
runners, from the run's log. Cargo had restored a warm build cache, so the
clippy runs only built the workspace's own crates. This was before #988, which
took clippy out of the Windows runs.

| Step | ubuntu | macOS | windows x86_64 | windows arm64 |
| --- | ---: | ---: | ---: | ---: |
| `cargo fmt`, fuzz `rustfmt` | 1 s | 3 s | 5 s | 3 s |
| `sync-fuzz-lock --check` | 2 s | 7 s | 46 s | 26 s |
| `tools/tests` (Python) | 33 s | 89 s | — | — |
| clippy, all features | 18 s | 44 s | 55 s | 31 s |
| clippy, no default features | 10 s | 20 s | — | — |
| nextest: build the tests | 80 s | 178 s | 293 s | 157 s |
| nextest: run the tests | 284 s | 485 s | 543 s | 338 s |
| doc tests | 2 s | 7 s | 12 s | 5 s |
| build `irsync`, check flags | 32 s | 68 s | — | — |
| `cargo package` | 89 s | — | — | — |
| smoke run | — | — | ~100 s | ~60 s |
| **whole step** | **9.3 min** | **15.1 min** | **17.9 min** | **10.9 min** |

The test run is more than half of every column. nextest runs each test in
a process of its own and runs them side by side, so the run's length is
set by the number of cores and the few slowest tests. The slowest tests in
that run:

| Runner | Slowest tests (seconds) |
| --- | --- |
| ubuntu | `onboard_e2e::hand_added_host_listing_gets_the_id_hint` 50, two `backpressure` tests 42 and 40, `netstress::e2e` blackout push 29 |
| macOS | `onboard_e2e::hand_added_host_listing_gets_the_id_hint` 46, `posix_extras::sparse_file_stays_sparse` 37, two `resume` tests 33 and 32 |
| windows x86_64 | `fileset::engine::deep_tree_does_not_overflow_the_stack` 115, `blocking_pool` 86, two `backpressure` planner tests 77 and 76 |
| windows arm64 | two `backpressure` planner tests 70 and 67, `blocking_pool` 40, `deep_tree_does_not_overflow_the_stack` 38 |

The `ci` profile in [`.config/nextest.toml`](../../../.config/nextest.toml)
runs every test even after one fails, prints a failure's output at once and
again at the end, and kills a test after five minutes, naming it, instead
of letting a hang run into GitHub's six-hour limit.

### `tools/ci.sh typecheck`

The other platforms, checked from your machine. It runs clippy, with
warnings as errors, for every platform in
[`tools/typecheck-targets`](../../../tools/typecheck-targets): Linux musl,
macOS, FreeBSD and Windows, each on x86_64 and arm64.

```d2
direction: down

list: "tools/typecheck-targets\none per line: TARGET [crates to leave out]"
tt: "for each line:\ntools/typecheck-target.sh TARGET\n--workspace --all-targets --all-features"
stubs: "tools/typecheck-stubs:\nstand-in cc and ar\nthat write empty files"
clippy: "cargo clippy --target TARGET -- -D warnings\ninto target/typecheck"
out: "typecheck failed for: ...\n(every platform runs, even after a failure)"

list -> tt
tt -> stubs: "CC, AR for TARGET"
tt -> clippy
stubs -> clippy: "C build scripts finish\nwithout a cross compiler"
clippy -> out
```

irsync has dependencies with C code, whose build scripts need a C compiler
for the target. A check never links, so empty object files are enough, and
the stand-in compiler makes them. What it finds: code that does not
compile or lint on another system, usually a `#[cfg]` that one platform
misses. What it cannot do: run anything. CI still runs the tests there.
It takes a few minutes, and the results go to `target/typecheck`, so the
empty objects never mix with a real build.

At the end it checks the workspace once more for x86_64 Linux musl, without
the tests (no `--all-targets`). Cargo turns on, for every crate, the
features any crate in the same build asks for, and the tests ask for more
than the programs do. So a feature that forgot to ask for something it needs
can compile with the tests and fail without them, as `test-hooks` of
`irsync-engine` once did. This run finds that. It does not build each crate
by itself, so a feature that leans on another crate's normal dependencies
still goes unnoticed.

CI runs this job on every pull request that changes code, next to the
`check` jobs on real machines. Run it yourself to know before you push.

### The other jobs

```d2
direction: right

deny: "deny" {
  a: "cargo deny check\n(deny.toml)"
  b: "advisories, bans,\nlicenses, sources\nfor the platforms\nirsync is built for"
  a -> b
}
lic: "deny-license-check" {
  a: "cargo deny check licenses\n(deny-license-check.toml)"
  b: "licenses of every\ncrate in Cargo.lock,\nany platform"
  a -> b
}
wf: "workflows" {
  a: ".github/scripts/tests\n(workflow rules, supply\nchain policy)"
  b: "actionlint"
  c: "zizmor --offline\n(security findings)"
  a -> b -> c
}
sh: "shell-scripts" {
  a: "git ls-files: *.sh and\nfiles with a sh shebang"
  b: "shellcheck"
  a -> b
}
fb: "fuzz-build (Linux)" {
  a: "cargo metadata --locked\n(fuzz/Cargo.lock fresh?)"
  b: "cargo fuzz build\n(pinned nightly)"
  c: "each target on its\nseeds, -runs=0"
  a -> b -> c
}
```

| Job | What it catches | Runs on a PR |
| --- | --- | --- |
| `deny` | a vulnerable, yanked or unmaintained crate; a banned license or source; a stale exception in `deny.toml` | when code changed |
| `deny-license-check` | a crate for any platform with a license we do not take | when code changed, as a step of `deny`; failure shows as a warning, does not block |
| `workflows` | a workflow that breaks our rules (pins, permissions, supply chain), actionlint and zizmor findings | always |
| `script-tests` | the tests of `workflows` alone, for Windows | when the change touches `.github/`, `tools/` or `packaging/`, as `windows-scripts` |
| `shell-scripts` | shellcheck findings in any shell script | always, as a step of `workflows` |
| `fuzz-build` | a fuzz target that no longer compiles, or a fixed crash that is back | when code changed |
| `web-app` | a web admin panel in `crates/irsync-web/app` that is not what `web/` builds to; lint, test and dependency findings in `web/` | when code changed |
| `release-build` | a broken release build or archive | when a pull request touches what it is made from; on `main`, after every push with code |
| `fuzz` | new crashes, from a longer run (`FUZZ_SECONDS`) | no: nightly |
| `miri` | undefined behaviour in the code Miri can run (`MIRI_PACKAGES`) | no: nightly |
| `freebsd-build` | a broken FreeBSD tarball | no: by hand, `freebsd.yml` |
| `freebsd-cross` | an arm64 FreeBSD tarball that does not build or link | no: by hand, `prerelease-extra.yml` |

### `tools/ci.sh release-build`

The release build, so a broken one shows up on a pull request and not on
release day. On Linux:

```d2
direction: down

yml: ".github/scripts/release-yml.sh check\n(release.yml is what dist generates)"
dist: "dist build --artifacts=local\n--target=ARCH-unknown-linux-musl\n(runs packaging/dist/build.sh)"
look: "the tarball holds irsync, fileset,\n3 man pages, 3 HTML pages"
lint: "mandoc -T lint and groff -ww\non each man page"
smoke: "the smoke run, with the tarball's\nirsync and fileset (filegen:\na debug build)"
old: "the smoke run again, with strace\nrefusing getrandom, as on\nLinux before 3.17"
inst: "build our installer; dist's global build\nmust produce the same file"
run: "run the installer into a temp HOME\nfrom target/distrib"
ver: "the installed irsync reports\nthe version in dist.toml;\nman -w finds each page"

yml -> dist -> look -> lint -> smoke -> old -> inst -> run -> ver
```

The smoke run is the one `check` ends with on Windows, run here with the
release's own programs: the tests run a debug build, so this is the one
place the optimised `irsync` and `fileset` copy files ([#711](https://github.com/irsync-dev/irsync/issues/711)).

The second smoke run is for old kernels, such as the 3.10 of Synology's
DSM 6. They have no `getrandom` system call, so irsync must read random
numbers from `/dev/urandom`. aws-lc, the crypto library, can do that only
when it was compiled with the kernel's headers, which `build.py` gives it
([#1420](https://github.com/irsync-dev/irsync/issues/1420)).

On Windows it builds the zip instead, checks that it holds both programs
and the HTML pages and no man pages, runs the smoke run with the zip's
programs, installs it with our PowerShell
installer under a registry key of its own, and runs that installer's tests.

## 2. The pull request

Opening a pull request, or pushing to its branch, starts these workflows:

```d2
direction: down

event: "pull_request event\n(open, push, reopen,\nready, back to draft)"

ci: "CI (ci.yml)\nalways" {style.stroke-width: 3}
mac: "macOS (macos.yml)\nwhen CI builds"
codeql: "CodeQL (codeql.yml)\nunless only Markdown,\nbook/ or site/ changed"
tooling: "Release tooling\nonly for packaging/,\nrelease workflows,\n.github/scripts/, ..."
site: "Site (site.yml)\ncalled by CI's site job,\nbuild job only, for\nbook/, site/, crates/,\ntools/, docs/, ..."

result: "CI result" {class: aqua-soft; style.stroke-width: 3}
rules: "main ruleset: a pull request, CI result passed,\nno force push, no deletion of main"
merge: "merge" {shape: circle}

event -> ci
event -> mac
event -> codeql
event -> tooling
ci -> site
site -> result
ci -> result -> rules -> merge
mac -> result: "CI result looks\nup how it ended"
codeql -> merge: "reports only" {style.stroke-dash: 3}
tooling -> merge: "reports only" {style.stroke-dash: 3}
```

A new push to the same pull request cancels the CI, macOS and CodeQL runs of
the push before it, the site check with CI. That frees their runners, the macOS ones
especially.

A draft pull request runs no CI. Its run skips the `changes` job, and
with it every other job, and `CI result` fails with a line that says so.
It fails rather than passes because a passing run counts as tested: a
later push that adds only docs would skip its builds on the strength of
it (see below). Marking the draft ready starts the real run, and
turning a pull request back to draft cancels the run it has. CodeQL and
Release tooling skip a draft the same way, though their runs pass: neither
is a required check. The
project's free GitHub plan runs about 20 jobs at once, about one pull
request's builds, so agents open pull requests as drafts and let only a
few run CI at a time (`AGENTS.md`, "Drafts wait their turn").

The site check is the `build` job of
[`site.yml`](../../../.github/workflows/site.yml), which CI's `site` job
calls: the site tool tests, `site/build.sh` and `site/tools/check.py`, the
same as on `main` but without the deploy. `CI result` waits for it, so a
failure blocks the merge. It runs when the change touches what the site is
built from (`site=true` from the `changes` job). It matters most for a pull request that changes only
the book or the site, which skips CI's builds: a broken link or a flag
irsync does not have shows here, before the merge.

### The CI workflow, job by job

[`ci.yml`](../../../.github/workflows/ci.yml) runs the jobs of
`tools/ci.sh` side by side, each on a fresh runner, and adds what only
GitHub can do: the Windows and arm64 machines and the dependency review.
The Mac has a workflow of its own,
[`macos.yml`](../../../.github/workflows/macos.yml) (see below).

```d2
direction: down

changes: "changes (< 1 min)\nADR numbers check,\ncode-changed.sh (PR) or\nalready-tested.sh (push),\nrelease notes check"
gate: "code=true?" {shape: diamond}
sitegate: "site=true?" {shape: diamond}
site: "site\nsite.yml's build job\n3-4 min"

builds: "Only when code changed" {
  grid-columns: 3
  grid-gap: 16
  lmx: "check\nx86_64 linux musl\nubuntu-26.04"
  lma: "check\naarch64 linux musl\nubuntu-26.04-arm"
  tc: "typecheck\nevery target, every tier\nubuntu-26.04"
  deny: "deny\n+ license check\n(never blocks a PR)\n< 1 min"
  wx: "windows\nx86_64 msvc\nwindows-2025\n13-20 min" {class: warn-soft}
  wa: "windows\naarch64 msvc\nwindows-11-arm\n13-20 min"
  l1: "release build\nx86_64 linux musl\n3-5 min"
  l2: "release build\naarch64 linux musl\n2-3 min"
  fuzz: "fuzz-build\n2-7 min"
  web: "web-app\nubuntu-latest"
  w1: "release build\nx86_64 windows\n4-6 min"
  w2: "release build\naarch64 windows\n11-12 min"
  ws: "windows-scripts\n.github/scripts/tests\nwindows-2025"
}

always: "Always" {
  grid-rows: 1
  grid-gap: 16
  workflows: "workflows\n+ shellcheck\n1-2 min"
  depreview: "dependency-review\n< 1 min"
}

mac: "macos.yml: check\naarch64 apple darwin\nmacos-26\n15-21 min" {class: warn-soft}
result: "CI result\nci-result.sh: every job\nsucceeded or was skipped,\nand the Mac did not fail" {class: aqua-soft; style.stroke-width: 3}

changes -> gate
changes -> always
gate -> builds: "yes"
gate -> result: "no: skipped\ncounts as passed" {style.stroke-dash: 3}
builds -> result
always -> result
mac -> result: "waits for it"
changes -> sitegate
sitegate -> site: "yes"
sitegate -> result: "no: skipped" {style.stroke-dash: 3}
site -> result
```

A pull request tests the Tier 1 targets
([ADR-0043](../../../docs/adr/ADR-0043-target-tiers.md)): each `check` job
runs [`check.yml`](../../../.github/workflows/check.yml) for one target, and
`windows` the two Windows ones. The `typecheck` job compiles every target
of every tier. Tier 2 is tested in the prerelease runs instead, and Tier 3
only built there; the
setup page lists the targets of each tier
([Continuous integration](setup.md#continuous-integration)).

GitHub is short of arm64 Macs. When it finds none for a job, it cancels the
job after about 15 minutes and marks the whole run as failed. So the
`aarch64-apple-darwin` target runs in `macos.yml`, which starts together with
`ci.yml` and decides in the same way whether the builds are needed. At its
end, `CI result` finds the macOS run for the same commit
([`ci-result.sh`](../../../.github/scripts/ci-result.py)):

- The Mac's job passed: so does `CI result`.
- It started and then failed, was cancelled or timed out: `CI result` fails.
- It is still running, or may still start: `CI result` waits, up to 30
  minutes for the start.
- It never started: `CI result` passes, with a warning that says macOS was
  not tested. The macOS run itself is red; that alone needs no action.

After a failure on the Mac that has nothing to do with the change, run the
failed job of the macOS run again, and then `CI result`. A pull request
merged without its Mac job does not count as tested, so the push to `main`
runs every build again. A prerelease run has the Mac among its own jobs and
always needs it, because a release is made from it: run its failed jobs
again until GitHub has one free.

The `changes` job comes first, and every other job of `ci.yml` waits for it.
Its first step checks the ADR numbers
([Architecture decision records](design-records.md#architecture-decision-records)).
When one is wrong, or an ADR is still a draft, the run fails there and none
of the other jobs start.

The job then decides whether the builds run. It runs
[`code-changed.sh`](../../../.github/scripts/code-changed.py) on the pull
request's diff:

```d2
direction: down

diff: "git diff --name-only BASE...HEAD"
known: "BASE known and\nthe diff worked?" {shape: diamond}
each: "for each changed file"
man: "a man page source?\n(the reference chapters named\nin build-man, packaging/man/*)" {shape: diamond}
docs: "*.md, book/*, site/* or\nNEXT-ADR-NUM?" {shape: diamond}
yes: "code=true\nrun the builds" {class: warn-soft}
no: "code=false\nskip the builds" {class: aqua-soft}

diff -> known
known -> yes: "no: when in doubt, test"
known -> each: "yes"
each -> man
man -> yes: "yes"
man -> docs: "no"
docs -> yes: "no: any one such\nfile is enough"
docs -> no: "every file is"
```

A docs-only pull request still gets a green `CI result`: the skipped
builds count as passed. The same job also prints `site=true` when the
change touches what the site is built from (`book/`, `site/`, `crates/`,
`tools/`, `docs/` and a few files), and the `site` job runs only then.

The release build runs on a pull request only when `code-changed.sh` also
prints `release=true` (#1019): the change touches code and something the
release build is made from or checks (its `RELEASE` list): `packaging/`,
`dist-workspace.toml`, any `Cargo.toml` or `Cargo.lock`, the toolchain,
the man page sources, `tools/ci.py` and the workflows it runs in. Other
code changes skip it, and the `book` job, which builds the book for it
alone. After a push to `main`, `already-tested.sh` asks for it whenever
the push changes code, even when it skips the other builds, so a change
that breaks only the release build shows up there at the latest. Over the
six weeks before the change, the release build had failed alone on a pull
request only for download hiccups, never for the code.

A new push to a pull request that changes code is also judged on what
the push adds (#330). A version bump's pull request changes code, and its
release notes are often fixed after the first run. When the push only
adds commits on top of the head before it, those commits change no code
by the rules above, and a CI run of this pull request passed on that head,
`code-changed.sh` prints `code=false` and the builds are skipped. A
rebase or force-push, a merge of `main` that brings code, or a head
whose run failed or was cancelled runs everything. A release is made only
from a prerelease run, which runs every build, so nothing is released
untested.

Every job installs exactly pinned tools, each download checked against its
SHA-256 (see [Supply chain security](supply-chain.md)). The Rust caches
(Swatinem/rust-cache) are saved only by runs on `main`: a pull request
restores `main`'s cache but never saves its own, because those would push
`main`'s out of the repository's 10 GB.

A core maintainer's runs use dedicated runners of our own (ADR-0066,
ADR-0069-dedicated-arm64-runners and
ADR-0078-dedicated-arm64-windows-runners) for the x86_64 and arm64 Linux
jobs, the arm64 Windows tests, the short checks, the Mac and `freebsd.yml`
started by hand, which there builds arm64 FreeBSD natively too; x86_64
Windows, the arm64 Windows release build, the prerelease runs and the
releases stay on GitHub's. Our Mac's label is `macosx-26`, not `macos-26`,
which is GitHub's own Mac.

The dedicated runners do not use GitHub's cache. They keep their
disks from job to job, so each keeps the toolchains and one build folder per
job and target in `~/.cache/irsync-ci` (on Windows in `D:\irsync-ci`, on the
drive of the builds), and Cargo's downloads in `~/.cargo`.
`.github/scripts/kept-rust.sh` moves the build folder into place
before the build and back out at the end. It deletes a build folder that is
older than 30 days or takes more than 30 % of the disk, other jobs' folders
when the disk fills up, and the toolchains after a week. The first job on each runner builds from scratch, and
so does the job after one that died. If a build folder is ever broken,
delete that folder on that runner.

### What a `check` job spends its time on

A `check` or `windows` job is mostly `tools/ci.sh check`; what comes before
it is setup.

| Step | ubuntu | macOS | windows x86_64 | windows arm64 |
| --- | ---: | ---: | ---: | ---: |
| set up, checkout, Rust, nextest, uv | 15 s | 25 s | 40 s | 35 s |
| restore the Rust cache | 57 s | 24 s | 62 s | 110 s |
| rsync, pandoc, mandoc | 9 s | 32 s | — | — |
| `tools/ci.sh check` | 9.3 min | 15.1 min | 17.9 min | 10.9 min |

### What a job uses of its machine

Every job that runs `tools/ci.sh` records its memory, CPU, disk and network
use, once a second. The peaks are on the run's page, one table per job
under a heading that names the job and its runner, and
the files are in the run's `ci-monitor-...` artifacts for 30 days. On Linux
the table also lists each disk freeze: 5 seconds or more in which programs
were stuck waiting for the disk more than 90% of the time while the CPU was
under 15% busy, with its start and end in UTC and the step that was running.
A test with a time limit that failed in those seconds most likely failed
because of the freeze. On every system a second table lists each stall: a time
when the whole machine barely ran, seen by the monitor's own samples coming
late. It lists stalls that lost 5 seconds or more, and leaves out the disk
freezes. A stall can make a test with a time limit fail too:

```sh
gh run download RUN_ID --pattern 'ci-monitor-*' --dir measurements
```

| File | What is in it |
| --- | --- |
| `system.csv` | the whole machine, every second: CPU by core and kind, memory, swap, disk space and traffic, network and, on Linux, the time programs were stuck waiting for the CPU, memory or the disk |
| `processes.csv` | every second, the five busiest processes by CPU, by memory and by disk traffic; for `rustc` also the crate |
| `steps.csv` | each command `tools/ci.py` ran: its time, how it ended, CPU time, its largest process and more, as the system counted them |
| `crates.csv`, `tests.csv` | build time per crate and time per test |
| `sizes.csv` | the build folder, the cargo cache and the finished programs |
| `summary.json` | what the table on the run's page tells, as numbers for a program to read: peaks, averages and totals, the drives, the disk freezes and stalls, and the sizes |
| `machine.json` | processor, cores, memory and runner image; on GitHub also the run, its attempt and the runner's name, which together tell which job it was |

`time` in the first two and `start` and `end` in `steps.csv` and
`summary.json` are seconds since 1970, so the files fit together. Some things to know when you read them:

- A peak shorter than a second can fall between two samples. The largest
  process in `steps.csv` has no such gap, but it is one process, not the sum
  of those that ran side by side. On Windows `max_group_bytes` is that sum.
- Disk traffic per process is there on Linux and Windows only.
- Process names are recorded, command lines are not: they could hold a
  secret, and anyone can download the files.
- It is off on `release-*` and `candidate-*` branches, so that nothing we do
  not need runs beside a build we ship.

[`tools/ci-monitor.py`](../../../tools/ci-monitor.py) takes the samples and
[`tools/ci_usage.py`](../../../tools/ci_usage.py) counts the commands. When
either fails, the job goes on without it. To measure a run on your own
machine, whose other programs then count too:

```sh
IRSYNC_CI_MONITOR=1 tools/ci.sh check     # into target/ci-monitor
```

### The critical path

All jobs start together, so the pull request waits for the slowest. In
the five pull request runs before this page, the slowest job was always
`windows-latest` or `macos-latest`, at 19 to 21 minutes. The five longest
jobs of the run of #591, each split into what it spent its time on:

```d2
grid-columns: 1
grid-gap: 12

key: "Minutes; a bar's length is its time" {
  grid-rows: 1
  grid-gap: 6
  a: "setup and cache"
  b: "lint, formatting, Python"
  c: "build the tests" {class: warn-soft}
  d: "run the tests" {class: danger-soft}
  e: "the rest"
}
wx: "windows-latest: 19.4 min" {
  grid-rows: 1
  grid-gap: 0
  a: "1.7" {width: 61}
  b: "1.8" {width: 65}
  c: "4.9" {width: 176; class: warn-soft}
  d: "9.1" {width: 328; class: danger-soft}
  e: "1.9" {width: 68}
}
mac: "macos-latest: 16.5 min" {
  grid-rows: 1
  grid-gap: 0
  a: "1.4" {width: 50}
  b: "2.7" {width: 97}
  c: "3.0" {width: 108; class: warn-soft}
  d: "8.1" {width: 292; class: danger-soft}
  e: "1.3" {width: 47}
}
wa: "windows-11-arm: 12.8 min" {
  grid-rows: 1
  grid-gap: 0
  a: "2.4" {width: 86}
  b: "1.0" {width: 36}
  c: "2.6" {width: 94; class: warn-soft}
  d: "5.7" {width: 205; class: danger-soft}
  e: "1.1" {width: 40}
}
rel: "release build aarch64 windows: 11.4 min" {
  grid-rows: 1
  grid-gap: 0
  a: "0.8" {width: 29}
  e: "10.6: dist build, x86_64 dist emulated" {width: 382}
}
u: "ubuntu-latest: 10.7 min" {
  grid-rows: 1
  grid-gap: 0
  a: "1.4" {width: 50}
  b: "1.1" {width: 40}
  c: "1.3" {width: 47; class: warn-soft}
  d: "4.8" {width: 173; class: danger-soft}
  e: "2.1" {width: 76}
}
```

### Merging

The `main` ruleset asks for three things: a pull request (with no
approving review required), a passing `CI result`, and no force push or
deletion of `main`. It does not require the branch to be up to date with
`main`, so a pull request can merge while `main` has moved on since its CI
ran. A pull request's CI tests its branch merged into `main` as it was
when the run started.

All three merge methods are allowed; this repository uses merge commits
(`gh pr merge N --merge --delete-branch`). If CI fails on a branch that is
behind `main`, check whether `main` already has the fix before you fix it
on the branch (see `AGENTS.md`).

With `gh pr merge N --auto --merge`, GitHub merges the pull request by itself
once `CI result` is green. Before turning that on, check that the newest
finished CI run of `main` is green. Leave it off when someone still wants to
read the change.

### Stacks

A stack is a chain of pull requests where each one builds on the one before.
You do not have to wait for CI between them
([ADR-0061](../../../docs/adr/ADR-0061-fast-ci.md)):

```sh
git switch -c second first               # start on top of the first branch
tools/ci.sh quick --base first           # checks only what the second one changes
git push -u origin second
gh pr create --base main                 # main, not the branch below
```

- **Every pull request in a stack has `main` as its base.** `CI result` is
  required only there. A pull request into another branch could merge with no
  check at all.
- **Its page shows the changes below it too**, until those are on `main`. So
  the description says `Stacked on #N` and links to the change alone:
  `https://github.com/irsync-dev/irsync/compare/first...second`.
- **They can land in any order.** The CI run of an upper one tests everything
  below it as well. If it merges first, it brings the lower ones with it.
- **So a hold covers everything above it.** To keep one back, leave
  auto-merge off on that one and on every one above it.

When a lower one needs a fix, commit it there and carry it up:

```sh
gh pr merge 102 --disable-auto           # every pull request above, first
git switch first                         # commit the fix here
git switch second
git merge first                          # then third, and so on
git push origin first second
```

Then turn auto-merge on again, from the bottom up. Do not rebase or squash a
branch of a stack: that makes new commits, and the branches above then
conflict. A draft design record stops CI for every pull request above it too,
so give it its number as soon as the design is accepted.

## 3. On main

The merge is a push to `main`, and that starts its own set of workflows:

```d2
direction: down

push: "push to main (the merge commit)"

ci: "CI\nthe whole workflow again,\n~20 min, unless a pull\nrequest run tested the\nsame tree; saves the\nRust caches" {style.stroke-width: 3}
site: "Site (site.yml)\nbook/, site/, crates/,\ntools/, docs/, ..."
codeql: "CodeQL\n8-10 min"
score: "Scorecard\n< 1 min"
tooling: "Release tooling\npackaging/, release\nworkflows, ..."

build: "build job, 2-6 min" {
  grid-rows: 1
  grid-gap: 16
  t: "1. site tool tests"
  b: "2. site/build.sh:\n4 books + the site's pages"
  c: "3. site/tools/check.py"
}
staging: "staging job\nwrangler deploy\nto irsync-dev"
dev: "dev.irsync.org" {shape: cloud}
promote: "promote job\n(by hand: workflow_dispatch)\ntakes the newest green\nstaging build"
pub: "irsync.org" {shape: cloud}

push -> ci
push -> site
push -> codeql
push -> score
push -> tooling
site -> build
build -> staging
staging -> dev
dev -> promote {style.stroke-dash: 3}
promote -> pub
```

Two things on this push are new compared with the pull request:

- **CI runs again, unless it would repeat a test.** The paths filter
  skips it for a push that only touches Markdown, `book/` or `site/`.
  A pull request run tests the branch merged into `main` as `main` was
  when the run started. If `main` has not moved by the merge, the merge
  commit holds exactly the files that run tested: the same tree, in git's
  words. A pull request run that built and passed records its tree, as an
  artifact named `ci-passed-TREE`. On the push, the `changes` job runs
  [`already-tested.sh`](../../../.github/scripts/already-tested.py), which
  skips the builds when such an artifact comes from a passing run of this
  pull request, and the push changes nothing the Rust caches' keys are made
  of (`Cargo.lock`, a `Cargo.toml`, the toolchain, `.cargo/`, the
  workflows). A pull request whose last push only added docs skipped its
  builds then, and recorded no tree. For it, `already-tested.sh` looks for
  an earlier run of the pull request that built and passed. It rebuilds the
  files that run tested, and skips the builds when everything that differs
  from them is docs, on the branch and on `main` alike (#656), as long as
  the pull request is merged with a merge commit: a squash or rebase merge
  makes new commits, which hold none of the run's. Then only the checks of
  the workflows and the shell scripts run, and the run takes about 2
  minutes. Otherwise every job runs on the
  merge commit, the first time this exact combination of code is
  tested, and this run saves the Rust caches the next pull requests start
  from. That is how #401 and #378 were caught: each passed alone, and
  together they broke two Windows tests (#406 fixed them).
- **The site is deployed.** The `build` job of
  [`site.yml`](../../../.github/workflows/site.yml) runs the site tool
  tests, builds the landing page and the books for every channel
  (`site/build.sh`) and checks the result (links, fonts, the flags the
  pages show), as on the pull request. Then the `staging` job deploys it
  to dev.irsync.org. Together they take 2 to 6 minutes. irsync.org only
  changes when someone runs the `promote` job by hand, which takes the
  newest green staging build. [This website](website.md) has the details.

When merges come fast, the CI run in progress on `main` finishes, and only the
newest push waits behind it. GitHub shows the pushes in between as cancelled;
the newest run tests them too.

A failure here does not undo the merge. It shows as a red mark on the
commit in GitHub, and the fix is a new pull request.

### On a schedule

Some checks are too slow for every change, or look for news from outside
rather than at the change:

```d2
grid-columns: 2
grid-gap: 16

daily: "Every day" {
  grid-columns: 1
  grid-gap: 12
  fuzz: "Nightly, 02:43 UTC: fuzz\neach target 600 s; corpus kept\nin the cache; failing inputs uploaded"
  miri: "Nightly, 02:43 UTC: miri\nthe MIRI_PACKAGES tests under Miri"
  adv: "Advisories, 05:17 UTC\ncargo deny check advisories:\nnew advisories against crates\nwe already use, on main and\neach active release-X.Y"
  pre: "Candidate, 02:43 UTC\na release candidate from main:\nTier 1 and 2, and every release\nfile, with the next version;\nthen a trial of the packages"
}
weekly: "Every Monday" {
  grid-columns: 1
  grid-gap: 12
  codeql: "CodeQL, 03:27 UTC\nthe whole code, also\nwhen nothing changed"
  score: "Scorecard, 04:41 UTC\nOpenSSF supply chain score"
}
```

### Releases

A release is made from a prerelease run.
[`prerelease.yml`](../../../.github/workflows/prerelease.yml) calls the same
`ci.yml` as a pull request, which then tests Tier 2 too, and where
the license check of the `deny` job then blocks, and builds every release file without
publishing anything, nightly for a
[release candidate](releasing.md#release-candidates) made from `main`, or by hand
on any branch. The release gate, started by hand on a `release-X.Y`
branch, builds and tests nothing: it makes the draft release from the files
of a green prerelease run of the branch's tip.
See [Releasing](releasing.md).

## Where to start optimizing

Facts from the measurements above, each a place where time goes:

- **The wait for a pull request is the slowest runner, not the sum.**
  `windows-latest` and `macos-latest` set it, at 19 to 21 minutes. Making
  Linux faster does not shorten the wait.
- **The test run is more than half of each `check`.** On Windows x86_64,
  four tests take 76 to 115 seconds each:
  `deep_tree_does_not_overflow_the_stack`, `blocking_pool` and the two
  `backpressure` planner tests. macOS already left the slow
  `backpressure`, `blocking_pool` and netstress tests to Linux
  (`ci-macos`); since #598 Windows leaves `backpressure` and
  `blocking_pool` to Linux too (`ci-windows`), and
  `deep_tree_does_not_overflow_the_stack` builds its tree without naming
  a deep path, which took most of its time there.
- **Building the tests is the next largest step:** 80 s on Linux, 5 min on
  Windows x86_64, with a warm cache.
- **`cargo build -p irsync` after the tests was not free.** It took 32 s
  on Linux and 68 s on macOS. Building one package picks features for
  that package alone, not for the whole workspace as the tests did, so
  cargo compiled dependencies again; even `cargo build --workspace`
  compiles 71 crates, as it leaves out what the tests' own dependencies
  turn on. Since #599 the check runs the `irsync` the tests built (cargo
  builds a package's programs for its integration tests), and the Windows
  smoke run does the same for `filegen`, `fileset` and `irsync` instead of
  `cargo run -p`.
- **On Windows, cargo's first network call took 26 to 70 s**, against
  0.1 s on Linux. The Rust cache deletes the crates.io index's
  `config.json` before it saves, and keeps only the workspace's crates, so
  the first cargo command fetched that file, and `sync-fuzz-lock --check`
  the crates only the fuzz targets use (`arbitrary`, `libfuzzer-sys`).
  Since #600 the Windows job puts `config.json` back after the cache
  restores, and leaves the fuzz lock check to Linux, so cargo there needs
  no network.
- **On Windows, cargo's first command unpacked every crate again**: 40 to
  90 s for the 33,000 files of `~/.cargo/registry/src`, which the Rust
  cache deleted before it saved. Unpacking the same files with the cache
  takes 11 to 13 s. Since #610 the Windows job's cache keeps them
  (`cache-all-crates`), and clippy starts compiling within 2 s.
- **The `aarch64-pc-windows-msvc` release build took 26 to 34 minutes**,
  against 3 to 15 for the others. Its build took 3 of them. The installer's
  own tests took the rest: each of their 60 or so starts of Windows
  PowerShell 5.1 took about 22 s on `windows-11-arm` while Defender
  scanned it. Since #988 the job first asks Defender to stop real-time
  scanning, and those tests take 2 to 4 minutes. Tamper Protection on that
  runner keeps the scanning on, yet the starts take under a second after
  the request: measured, not explained.
- **Every code change ran CI twice**: on the pull request and again on
  `main` after the merge, about 90 runner-minutes each time (88 and 92
  for #591). In 43 of 80 merges, `main` had not moved since the pull
  request's run, so the second run repeated it exactly; since #601 such a
  run skips its builds. A merge queue would not save runner time: it
  tests every merge once more before it lands, and each merge would wait
  a run of about 20 minutes. Of 200 runs on `main`, 41 failed, and only
  one of those failures (#401 with #378) was code that passed alone and
  broke together; the rest were flaky tests, runners that never came,
  a full Windows disk and new advisories.
- **Locally, `tools/ci.sh check` runs every step one after another**, and
  `typecheck` is a separate run on top. CI runs the jobs side by side on
  different machines.
