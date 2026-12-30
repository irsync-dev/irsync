# fileset

`fileset` records the state of a directory tree in a manifest stored at the
root of that tree, and later verifies the tree against it: run `init` once,
run `check` months later, and learn whether any file was lost, any byte
flipped or any metadata drifted. It also validates irsync independently: what it
records and checks shares no code with irsync (only the wildcard matcher of
`fileset list`, `irsync-glob`, and the man page code, `irsync-man`, are shared). Even its code for Windows names, WTF-8, is its own: a shared file of
test cases, `testdata/wtf8.txt` (irsync keeps the same file), holds it and irsync's to the same format. Run `init` on the client's tree, let
irsync carry the tree and its manifest to the daemon, and run `check` there. Install it with
`cargo install fileset@0.1.0-beta.12` (Cargo does not pick a beta on its
own, so name the version). Commands,
options, output and exit codes are in the
[fileset reference](https://irsync.org/book/fileset/reference). For what
it is for, verifying copies made by any tool and finding bitrot, see the
[introduction](https://irsync.org/book/fileset/introduction).
