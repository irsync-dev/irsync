#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Adds two lines to the Homebrew formula that dist builds, so brew puts the
man pages where `man` looks. dist's `install` moves the binaries out, then
puts every leftover file in pkgshare, where `man` doesn't look. These lines
go just before that step, with the same indentation:

    man1.install Dir["man/man1/*.1"]
    man5.install Dir["man/man5/*.5"]

The file is edited in place. Running it again changes nothing. It fails
(exit 1, file untouched) if only one of the two lines is there, or if the
line it anchors on is missing or appears more than once: dist changed its
template, so look at the formula.
"""
import re

import releaselib as rl

ANCHOR = 'leftover_contents = Dir["*"] - doc_files'
MAN1 = 'man1.install Dir["man/man1/*.1"]'
MAN5 = 'man5.install Dir["man/man5/*.5"]'


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    f = argv[0]
    with open(f, encoding="utf-8", newline="") as fh:
        text = fh.read()
    lines = text.split("\n")
    has = sum(any(re.fullmatch(rf"[ \t]*{re.escape(m)}[ \t]*", l) for l in lines)
              for m in (MAN1, MAN5))
    if has == 2:
        print(f"{f} already installs the man pages.")
        return
    if has == 1:
        rl.fail(f"{f} has only one of the two man page lines. Fix it by hand.")
    n = sum(ANCHOR in l for l in lines)
    if n != 1:
        rl.fail(f"{f} has {n} lines with '{ANCHOR}', expected 1. "
                "Did dist change its formula template?")
    out = []
    for l in lines:
        if ANCHOR in l:
            indent = re.match(r"[ \t]*", l).group(0)
            out += [indent + MAN1, indent + MAN5]
        out.append(l)
    with open(f, "w", encoding="utf-8", newline="") as fh:
        fh.write("\n".join(out))
    print(f"Added the man page lines to {f}.")


if __name__ == "__main__":
    rl.main(run, "formula-man-pages.sh FORMULA.rb", __doc__)
