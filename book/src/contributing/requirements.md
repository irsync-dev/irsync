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
  `tools/ci.sh check` for your own, `tools/ci.sh typecheck` for the others.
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

Before you push, run the same checks as CI:

```sh
tools/ci.sh check       # formatting, clippy and every test
tools/ci.sh typecheck   # after a change to Rust code: clippy for every platform
```

A change to Markdown alone, `book/` or `site/` needs no tests, except for the
book chapters the man pages are built from (see [Testing](testing.md)).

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
