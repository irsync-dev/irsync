# Contributing to irsync

Thanks for helping. The full guide is in the book, under
[Contributing](https://dev.irsync.org/dev/contributing/setup). This page is
the short version.

Everyone who takes part follows the [code of conduct](CODE_OF_CONDUCT.md), on
GitHub and in the chat. Questions and ideas are welcome there:
[Chat on Discord](https://irsync.org/chat).

## Report a bug

Open an issue at
[github.com/irsync-dev/irsync/issues](https://github.com/irsync-dev/irsync/issues).
Say which irsync version (`irsync --version`) and which OS each end runs, give
the command, and paste what it printed. A run with `-v` helps.

For a security problem, email security@irsync.org instead of opening an
issue; see [SECURITY.md](SECURITY.md).

## Set up a checkout

```sh
git clone https://github.com/irsync-dev/irsync
cd irsync
cargo build --workspace
git config core.hooksPath .githooks   # checks formatting on push, the text man pages on commit
```

Some tests compare irsync with rsync and need GNU rsync 3.1 or newer on your
`PATH`. On macOS, install it with `brew install rsync`. See
[Requirements](https://dev.irsync.org/dev/contributing/setup#requirements).

## Before you open a pull request

A pull request follows the project's coding style, comes with tests (a bug
fix with one that fails without it), and for a significant change, an
architecture decision record. The details are in
[What a contribution needs](https://dev.irsync.org/dev/contributing/requirements).

Run the quick check:

```sh
tools/ci.sh quick
```

It checks formatting, runs clippy and runs the tests closest to your change.
It needs cargo-nextest, which `tools/dev-setup.sh` installs. CI runs every
test on your pull request. To run the same yourself, which takes many
minutes, use `tools/ci.sh check`. While you work on a change, this runs every
test but five slow ones:

```sh
cargo test -q --workspace --all-features --no-fail-fast
```

More on the tests, the stress tools and the design records is in
[Testing](https://dev.irsync.org/dev/contributing/testing) and the other
Contributing pages of the book.

## License

By contributing, you agree that your work is licensed under the
[MIT License](LICENSE), like the rest of irsync.
