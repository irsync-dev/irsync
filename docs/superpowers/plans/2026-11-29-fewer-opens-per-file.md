# Fewer opens per file Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Cut the receiver's directory opens per new file from ~6×(depth+1) to about 2, without following any symlink below the root.

**Architecture:** (A) On Linux, `open_dir_beneath` opens the root, then the rest in one `openat2` with `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS`, falling back for good to today's walk when `openat2` is missing or blocked. (B) `FileWriter` opens its file's parent directory once and does the part file's create, checks and the rename into place there, instead of six walks.

**Tech Stack:** Rust; `nix` 0.32 `fcntl::openat2`, `OpenHow`, `ResolveFlag` (Linux).

**Spec:** `docs/superpowers/specs/2026-11-29-fewer-opens-per-file-design.md` (issue #381)

## Global Constraints

- No symlink below the root is followed and nothing leads outside it, on every path, fast or fallback.
- Refusal messages stay as today: a symlink or non-directory on the way gives "a path component is a symlink or not a directory" (via `refused`); `Cause::NotThere` stays `NotThere` so callers that create missing directories behave the same.
- `openat2` failing with `ENOSYS` or `EPERM` switches the process to the walk for good (one static), logged once at debug.
- Linux only for A; macOS, FreeBSD and Windows keep the walk. B is on every system.
- `Beneath` stays for code that does one thing to a path; the sender is out of scope.
- Every `unsafe` needs `// SAFETY:` (none expected: nix's `openat2` is safe).

## Review Focus

1. **A directory swapped for a symlink during one file's transfer.** Expected (spec, B): the file finishes in the directory opened at the start; nothing is written through the symlink. Pinned in Task 2 (`recv.rs` `a_directory_swapped_for_a_link_gets_no_placed_file` rewritten, see there).
2. **The parent directory is missing when the writer opens** (planner didn't make it, or it was removed). Expected: made with `create_dir_all_beneath` as today, symlinks refused. Pinned in Task 2 (`a_directory_swapped_for_a_link_gets_no_part_file` keeps passing).
3. **A kernel or container without `openat2`.** Expected: same results through the walk. Pinned in Task 1 (every `safe.rs` test runs on both paths).
4. **`--partial-dir` (relative, absolute, or leaving the root) and `--inplace`.** Expected: part and destination parents opened from their own roots; when they're the same directory, opened once. Pinned in Task 2 (existing partial-dir tests in `tests/recv.rs`, `tests/push_options.rs` stay green, plus `walks_once_with_partial_dir`).
5. **Many files open at once** (128 parallel streams, one held directory each). Expected: no descriptor exhaustion; `transient::retry` still waits out `EMFILE`. Pinned in Task 3 (the real push of 63k files on aragorn, `peak fds` in the `-vv` summary under 600).

---

### Task 1: One `openat2` per walk on Linux

**Files:**
- Modify: `crates/irsync/src/platform/unix/mod.rs` (new `Dir::open_beneath`), `crates/irsync/src/fs/safe.rs:99-200` (`open_dir_beneath`, `create_dir_all_beneath`, tests)

**Interfaces:**
- Produces:
  - `impl Dir { #[cfg(target_os = "linux")] pub fn open_beneath(&self, rel: &[u8]) -> Option<io::Result<Dir>> }`: `None` when `openat2` is unavailable (`ENOSYS`/`EPERM`, remembered in a `static AtomicU8`: unknown / yes / no). `ELOOP` and `EXDEV` come back as `ELOOP` (`Cause::LinkRefused`); `ENOENT`, `ENOTDIR` unchanged. Flags: `O_DIRECTORY | O_RDONLY | O_CLOEXEC`, resolve `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS`.
  - `fn open_dir_beneath_with(root: &Path, dir: &RelPath, fast: bool) -> io::Result<Dir>` in `safe.rs`; `open_dir_beneath` calls it with `fast = true`. An empty `dir` returns the root.
  - `create_dir_all_beneath`: first tries the fast open of the whole `dir`; on `NotThere` it runs today's creating walk.
  - Under `cfg(feature = "test-hooks")`: `pub fn walks() -> u64` in `safe.rs`, a counter bumped once per `open_dir_beneath_with` call (fast or not). Task 2 uses it.

- [ ] **Step 1: Write the failing tests** in `safe.rs`'s test module. Every existing walk test (`open_dir_beneath_refuses_symlinked_components`, `open_regular_beneath_follows_no_symlink_on_the_way`, `a_place_beneath_a_root_is_never_reached_through_a_symlink`) runs for `fast` in `[false, true]`. New, on Linux:
  - `fast_open_opens_nested`: `root/a/b/c` opens, and `stat_self` equals `Dir::open_root(root/a/b/c)`'s.
  - `fast_open_refuses_a_symlinked_component`: `root/a` → symlink to a dir outside; `open_dir_beneath_with(root, "a/b", true)` errs with `Cause::LinkRefused`, and its message equals the walk's for the same input.
  - `fast_open_refuses_a_final_symlink`: `root/a/l` → symlink to `root/a`; refused as above.
  - `fast_open_keeps_not_there_and_not_a_directory`: missing → `Cause::NotThere`; a regular file on the way → `Cause::NotADirectory`; same as the walk.
  - `create_dir_all_beneath_fast_then_walk`: an existing `a/b` with a missing `c` gives `a/b/c`; a symlink at `a` still refused.
- [ ] **Step 2:** `cargo test -q -p irsync --all-features --lib fs::safe`. Expected: FAIL (no `open_dir_beneath_with`).
- [ ] **Step 3:** Implement `Dir::open_beneath` and `open_dir_beneath_with` as above; `open_dir_beneath` uses the fast path when `open_beneath` returns `Some`, the walk otherwise. Apply `refused(e, refused_in(dir))` to fast errors exactly as to walk errors.
- [ ] **Step 4:** Same command, then `cargo test -q -p irsync --all-features --test containment --test recv`. Expected: PASS.
- [ ] **Step 5:** Commit: `Open a path below the root in one openat2 on Linux`.

### Task 2: One parent directory per received file

**Files:**
- Modify: `crates/irsync/src/fs/safe.rs` (new `At`), `crates/irsync/src/part_file.rs` (`FileWriter` `:73-76`, `paths()` `:202-239`, `part_exists` `:327`, `open_rw` `:277`, `names_file` `:396`, `still_same_file` `:362`, `open_locked_part` `:414-453`, `Verified::commit` `:1329-1372`), `crates/irsync/tests/recv.rs` (`:1272`, `:1291`), `book/src/explanation/threat-model.md`.
- Test: `crates/irsync/tests/recv.rs`

**Interfaces:**
- Consumes: `open_dir_beneath`, `create_dir_all_beneath`, `walks()` (Task 1).
- Produces: `pub struct At { dir: Arc<Dir>, name: Vec<u8>, shown: PathBuf }` in `safe.rs` (`Clone + Send`) with `lstat(&self) -> io::Result<Stat>`, `open(&self, how: Open) -> io::Result<File>`, `unlink(&self) -> io::Result<()>`, `rename_to(&self, to: &At) -> io::Result<()>`, `path(&self) -> &Path`, and `Beneath::at(&self) -> io::Result<At>` (one walk). `FileWriter` keeps its `Beneath` values (for `make_parent` and messages) and gains `dest_at: At` and `part_at: At`, opened in `open_from`; when part and destination share root and parent (no `--partial-dir`), both use one `Arc<Dir>`. `--inplace` uses `dest_at` for both.

- [ ] **Step 1: Write the failing tests** in `tests/recv.rs` (all `#[cfg(feature = "test-hooks")]`):
  - `a_new_file_walks_once`: receive `a/b/f.bin` (planner made `a/b`) through `open_writer` … `finalize`; `safe::walks()` grows by exactly 1 (it grows by 6 today).
  - `walks_once_with_partial_dir`: the same with a relative `--partial-dir`: grows by 2 (one per root/parent).
  - Rewrite `a_directory_swapped_for_a_link_gets_no_placed_file` (`:1291`) as `a_directory_moved_mid_file_keeps_the_file_in_it`: after `rename(dir → moved)` and a symlink at `dir` pointing outside, `finalize` succeeds, `root/moved/f.bin` holds the data, and the outside directory stays empty. Comment: the held directory is the one reached without a symlink; see the threat model.
  - `a_directory_swapped_for_a_link_gets_no_part_file` (`:1272`) is unchanged and must still pass (its open hits `NotThere` on the removed directory, then `make_parent` refuses the symlink).
- [ ] **Step 2:** `cargo test -q -p irsync --all-features --test recv`. Expected: FAIL (`walks()` grows by 6; the moved-directory test errors).
- [ ] **Step 3:** Implement `At` and `Beneath::at`; open `dest_at`/`part_at` once in `FileWriter::open_from` (on `NotThere`: `make_parent`, then open again); route `part_exists`, `open_rw`, `names_file`, `still_same_file` and the rename in `Verified::commit` through them. `restore_owner_rw` and the `.part`-busy retry use `part_at` too.
- [ ] **Step 4:** `cargo test -q -p irsync --all-features --test recv --test containment --test push_options --test pull_options`, then `cargo test -q --workspace --all-features --no-fail-fast`. Expected: PASS (`touch crates/irsync/build.rs` first if `build_info` fails on a stale commit).
- [ ] **Step 5:** Add to `book/src/explanation/threat-model.md`, where it covers symlinks in the destination, one or two sentences in the book's style: a file's steps after the first use the directory opened for it, so a directory moved away during that one file's transfer can take that file with it; moving it needs write access to both places, and the window is one file's transfer.
- [ ] **Step 6:** Commit: `Open a received file's directory once`.

### Task 3: Measure and check

- [ ] **Step 1:** `tools/ci.sh check` and `tools/ci.sh typecheck`. Expected: both pass.
- [ ] **Step 2:** Build the profiling binary as in #381 (`--target x86_64-unknown-linux-musl --target-dir target/prof`, `CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_DEBUG=line-tables-only RUSTFLAGS=-C force-frame-pointers=yes`), install it on aragorn and gimli, restart aragorn's daemon, empty `~/tmp/zzz` and push `~/tmp/xxx/usr` from gimli with `-vv`, running `timeout -s INT 20 strace -c -f -p <daemon>` 25 s in. Expected: `openat` per `renameat` under 10 (was ~53); record wall time, `waiting peer`, loss and `peak fds` (under 600) against the 3m03s–3m34s, ~1m11s–1m29s and 3.3–3.4% before.
- [ ] **Step 3:** Put the before/after numbers in the PR description and the issue's status block.
