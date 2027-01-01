# Our forks of iroh and noq

irsync uses [iroh](https://github.com/n0-computer/iroh) for its connections
and [noq](https://github.com/n0-computer/noq), the QUIC library under it.
When one of them has a bug that hurts irsync, we fix it in a fork of ours and
use that until a release of theirs has the fix. The forks are
[`irsync-dev/iroh`](https://github.com/irsync-dev/iroh) and
[`irsync-dev/noq-perf`](https://github.com/irsync-dev/noq-perf).

A fork is a debt. Keep it small: only fixes irsync needs, no features and no
clean-up.

## Where we forked off

We always start from a release, never from a commit between two releases. The
branch is named after that release, with `-irsync` at the end, so that it
can't clash with a branch of theirs:

| Fork | Release | Our branch | What we changed |
| --- | --- | --- | --- |
| iroh | `v1.7.0` | `v1.7.0-irsync` | [compare](https://github.com/irsync-dev/iroh/compare/v1.7.0...v1.7.0-irsync) |
| noq | `noq-v1.7.0` | `v1.7.0-irsync` | [compare](https://github.com/irsync-dev/noq-perf/compare/noq-v1.7.0...v1.7.0-irsync) |

- **One commit for each fix,** on top of the release. Its message says what
  went wrong and why the change fixes it. So `git log v1.7.0..v1.7.0-irsync`
  is the list of what we carry.
- **`[patch.crates-io]`** in [`Cargo.toml`](../../../Cargo.toml) and
  [`fuzz/Cargo.toml`](../../../fuzz/Cargo.toml) names an exact commit on that
  branch. A push to the fork changes nothing in irsync until a pull request
  here names the new commit.
- **The branch only grows.** Older releases of irsync are built from its
  commits, so a ruleset refuses to delete it or to force-push to it. It covers
  `v*-irsync`, and `irsync-*`, as these branches used to be named.
  [`github_settings.py`](../../../tools/github_settings.py) holds it.

## Adding a fix

1. In a clone of the fork, start a branch for the one fix from the
   `v*-irsync` branch. Name it after the issue, also with `-irsync` at the
   end, such as `1303-shared-port-irsync`.
2. Write a test that fails without the fix. Then make the fix, in one commit,
   and run the tests of the fork.
3. Push the branch, and open a draft pull request in irsync that names the
   new commit. Link the comparison of the two branches in it: that is where
   the change to iroh or noq gets its review. Don't open a pull request in the
   fork, because iroh's own CI would start there and wait for machines we
   don't have.
4. Before that pull request merges, move the `v*-irsync` branch forward to the
   commit, without a merge commit, so that what was tested is what ships:
   `git push origin 1303-shared-port-irsync:v1.7.0-irsync`. Then delete the
   branch of the fix.

After each change of the commit, run `tools/sync-fuzz-lock.sh`.

## Moving to a new release

Never rebase the old branch. Make a new one from the new release, here from
1.7.0 to 1.8.0:

1. Fetch their tags, and see what we carry:

   ```sh
   git fetch --tags https://github.com/n0-computer/iroh
   git log --reverse --oneline v1.7.0..v1.7.0-irsync
   ```

2. For each fix, look whether the release has it, or fixes the bug another
   way. The test of the fix tells: run it on the plain release.
3. Start the new branch, and copy over the fixes that are still needed, the
   oldest first:

   ```sh
   git switch --create v1.8.0-irsync v1.8.0
   git cherry-pick COMMIT
   ```

4. Run the tests of the fork, on the plain release too. A test that fails on
   both is not ours.
5. Push the branch. In irsync, change the version and the commits in
   `Cargo.toml` and `fuzz/Cargo.toml`, the comments there and the tables on
   this page, and go on as in [Upgrading a dependency by
   hand](../../../AGENTS.md#upgrading-a-dependency-by-hand).

When no fix is left, remove the lines from `[patch.crates-io]` and the fork
from `allow-git` in [`deny.toml`](../../../deny.toml). irsync then takes the
crate from crates.io again.

To see early whether a release will be hard, do steps 1 to 4 with their
`main` in place of a release, and throw the result away.

## Giving a fix back

Every fix should end up in iroh or noq. Both take a pull request only when it
names an issue that their maintainers have marked `ready-for-pr`. So the way
there is:

1. **Prove the fix.** It has a test that fails without it, it has been in a
   release of irsync for a few weeks without trouble, and it applies to their
   `main`.
2. **Report the bug** in their repository, short and in plain words, and offer
   the fix. Follow their [AI
   policy](https://github.com/n0-computer/iroh/blob/main/AI_POLICY.md). Only a
   maintainer of irsync decides that a report goes out.
3. **Wait for `ready-for-pr`.** Then make a branch from their `main` with
   that one fix, and open the pull request.
4. **Drop our copy** when we move to a release that has the fix.

What we carry, and where each fix stands:

| Fix | Reported |
| --- | --- |
| iroh: a busy task drops packets it sends ([#1111](https://github.com/irsync-dev/irsync/issues/1111)) | [iroh#4809](https://github.com/n0-computer/iroh/issues/4809) |
| iroh: sends on a socket whose address is gone ([#1106](https://github.com/irsync-dev/irsync/issues/1106)) | not yet |
| iroh: reads from a socket whose address is gone ([#1303](https://github.com/irsync-dev/irsync/issues/1303)) | not yet |
| iroh: a socket bound to one address has another port than the main one ([#1303](https://github.com/irsync-dev/irsync/issues/1303)) | not yet |
| noq: a path opened later gets too many ACKs ([#1093](https://github.com/irsync-dev/irsync/issues/1093)) | [noq#953](https://github.com/n0-computer/noq/issues/953) |

[#1257](https://github.com/irsync-dev/irsync/issues/1257) tracks the way back
to a plain iroh.
