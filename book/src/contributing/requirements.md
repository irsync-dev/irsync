# What a contribution needs

Every change to irsync goes through a pull request against `main`, and CI
must pass before it is merged. This page lists what a pull request needs
beyond that: code in the project's style, tests, and for a large change, a
design record. The [setup page](setup.md) gets a checkout ready.

## Coding style

The tools hold most of the style, so you rarely have to think about it:

- **Formatting:** `cargo fmt`, with rustfmt's defaults. CI refuses code it
  would change, and the pre-push hook catches it before that (see
  [The hooks](setup.md#the-hooks)).
- **Lints:** clippy with warnings as errors, on every platform:
  `tools/ci.sh quick` for your own, `tools/ci.sh typecheck` for the others.
  The workspace's own lints are in the root `Cargo.toml`.
- **Unsafe code:** every `unsafe` block has a `// SAFETY:` comment that says
  why the call is sound. Clippy refuses one without.
- **Platform code:** every call that differs by operating system goes in
  `crates/irsync-platform/src/`, behind `Dir` and the crate's other
  functions. A test fails when another crate names `libc`, `nix`,
  `std::os::unix` or the like. See [The platform module](testing.md#the-platform-module).
- **Modules:** a module `foo` lives in `foo.rs`, next to the `foo/` folder
  for its children. No new `mod.rs`: clippy and a test refuse it.
- **Scripts:** new scripts are Python, run by uv, with the stand-ins
  `foo.sh` and `foo.cmd` beside them. See [The scripts](setup.md#the-scripts).
- **Words:** the book, error messages and comments use short sentences and
  plain words, for someone who has not read the code. A comment says why,
  not what.

## Tests

A change comes with the tests that show it works:

- **A new feature or option** gets tests of what it does, including what it
  refuses.
- **A bug fix** gets a test that fails before the fix and passes after it.
  A bug that a stress or netstress run found ends as such a test too, so it
  cannot come back.
- **Pick the layer** from [Which test for which change](testing.md#which-test-for-which-change):
  most changes need an engine test in `crates/irsync/tests/`, and some a
  stress or netstress run on top.
- **Don't weaken a test** to get CI green. A flaky test gets an issue of
  its own.

Before you push, run the quick check. CI runs everything on the pull
request:

```sh
tools/ci.sh quick       # formatting, clippy and the tests closest to the change
```

When a change is risky, you can run what CI runs before you push (see
[Before pushing](setup.md#before-pushing)).

A change to Markdown alone, `book/` or `site/` needs no tests, except for the
book chapters the man pages are built from (see [Testing](testing.md)).

## Unix and Windows in the book

irsync runs on Unix (Linux, macOS, FreeBSD) and on Windows, and the book
is for readers on both. Write for Unix first, as most pages do, and show
what differs on Windows in one of three ways:

- **A short fact:** one sentence that starts "On Windows", in the
  paragraph or table cell it belongs to.
- **Anything longer:** a section of its own, headed "On Windows" (or
  "Between Unix and Windows" for what happens when one side is each).
- **In a chapter the man pages are built from** (the ones named in
  [`build-man.py`](../../../tools/build-man.py)): a passage that holds on
  one platform only goes in a block of its own, so that each platform's man
  page leaves out the other's. The book shows both blocks, each under its
  name. Put each line on its own, with blank lines around:

  ```markdown
  <div class="unix">

  On Linux, macOS and FreeBSD it runs `man`.

  </div>

  <div class="windows">

  Windows has no `man`. There it opens the HTML copy.

  </div>
  ```

  A short fact inside a paragraph stays a sentence; it then shows in both
  pages.

Show a command for both platforms as a `sh` block, then a `powershell`
block. Give Windows paths in Windows form (`%APPDATA%\irsync`,
`C:\Users\…`), and say plainly when something does not run on Windows
yet, with a link to [Known limitations](../reference/limitations.md#windows).

## Design records for significant changes

A change that shapes irsync for a long time, and that had real
alternatives, needs an architecture decision record (ADR): a short document
in `docs/adr/` with the problem, the options, what was chosen and what it
costs. That is a change that:

- changes the wire protocol or stored state in a way that is hard to undo;
- adds a dependency that the design then rests on;
- changes what irsync promises its users;
- picks one of several reasonable approaches, and the next person would
  otherwise ask why.

Open the ADR's pull request first, at status Proposed, and build the change
once it is accepted. A bug fix, a new flag that follows an existing pattern,
or a choice that is cheap to reverse needs none. How to write one is in
[Architecture decision records](design-records.md#architecture-decision-records).

## The pull request

- **One change per pull request.** If it is for an issue, say
  `Closes #N` in the description.
- **Commit messages:** a short summary line, a blank line, then why the
  change was made, when that is not obvious.
- **New behaviour is documented** in the book, in the same pull request.
- **By contributing**, you agree that your work is licensed under the
  [MIT License](../../../LICENSE), like the rest of irsync.
