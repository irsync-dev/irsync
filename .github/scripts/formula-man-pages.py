#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Adds five lines to the Homebrew formula that dist builds, so brew puts the
man pages where `man` looks, and the offline book, with the man pages as
HTML inside it, in share/doc/irsync/book, where `irsync man --html` looks.
dist's `install` moves the binaries out, then puts every leftover file in
pkgshare, where neither looks. The last two lines have brew run
`irsync completions bash` (zsh, fish) and the same for fileset, and put
the tab completion scripts where each shell looks (ADR-0054). These lines
go just before that step, after the binaries are in place, with the same
indentation:

    man1.install Dir["man/man1/*.1"]
    man5.install Dir["man/man5/*.5"]
    doc.install "doc/book"
    generate_completions_from_executable(bin/"irsync", "completions")
    generate_completions_from_executable(bin/"fileset", "completions")

The file is edited in place. Running it again changes nothing. It fails
(exit 1, file untouched) if only some of the lines are there, or if the
line it anchors on is missing or appears more than once: dist changed its
template, so look at the formula.
"""
import re

import releaselib as rl

ANCHOR = 'leftover_contents = Dir["*"] - doc_files'
MAN1 = 'man1.install Dir["man/man1/*.1"]'
MAN5 = 'man5.install Dir["man/man5/*.5"]'
DOC = 'doc.install "doc/book"'
IRSYNC = 'generate_completions_from_executable(bin/"irsync", "completions")'
FILESET = 'generate_completions_from_executable(bin/"fileset", "completions")'
LINES = (MAN1, MAN5, DOC, IRSYNC, FILESET)


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    f = argv[0]
    with open(f, encoding="utf-8", newline="") as fh:
        text = fh.read()
    lines = text.split("\n")
    has = sum(any(re.fullmatch(rf"[ \t]*{re.escape(m)}[ \t]*", l) for l in lines)
              for m in LINES)
    if has == len(LINES):
        print(f"{f} already installs the man pages and the completions.")
        return
    if has:
        rl.fail(f"{f} has only some of the {len(LINES)} lines. Fix it by hand.")
    n = sum(ANCHOR in l for l in lines)
    if n != 1:
        rl.fail(f"{f} has {n} lines with '{ANCHOR}', expected 1. "
                "Did dist change its formula template?")
    out = []
    for l in lines:
        if ANCHOR in l:
            indent = re.match(r"[ \t]*", l).group(0)
            out += [indent + m for m in LINES]
        out.append(l)
    with open(f, "w", encoding="utf-8", newline="") as fh:
        fh.write("\n".join(out))
    print(f"Added the man page and completion lines to {f}.")


if __name__ == "__main__":
    rl.main(run, "formula-man-pages.sh FORMULA.rb", __doc__)
