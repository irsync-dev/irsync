# fileset check across Unix and Windows: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `fileset check` (and `list`) accept a manifest made on the other platform and hold the tree to exactly what irsync carries between Unix and Windows.

**Architecture:** A new module `crates/fileset/src/cross.rs` turns a stored entry into what irsync would have made of it on this system. `check` applies it to each stored entry before the unchanged `compare::diff`, leaves never-carried fields out of the selection, and in its second pass reports special files as `NOP` and names this system cannot hold as `DEL`. `update` keeps refusing.

**Tech Stack:** Rust, fileset crate only. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-03-fileset-cross-platform-check-design.md`

## Global Constraints

- fileset imports nothing from irsync and copies no irsync code. irsync's `crates/irsync-engine/src/session/family.rs` (`clamp_to_ntfs`, `relative_on`, `target_in`/`target_out`) is the reference for what the rules say; write them anew on fileset's types.
- Same-platform checks do not change in any way: output, summary line, exit status.
- Platform-specific calls only in `crates/fileset/src/platform/{unix,windows}.rs`.
- Every `unsafe` block has a `// SAFETY:` comment.
- NTFS time range: earliest `(-11_644_473_600, 100)`, latest `(910_692_730_085, 477_580_700)` as `(sec, nsec)`; times are cut (not rounded) to 100 ns.
- New report line: `NOP <escaped path> kind=<kind name>`. Summary on a cross-platform check only: the usual line followed by ` notpossible=N`.

## Review Focus

1. **A Unix manifest with `readme` and `README`, checked on Windows where only one exists:** the other must be `DEL`, not silently passed because NTFS finds it case-insensitively. Test in Task 4.
2. **A case clash on a directory** (`Docs/a` stored, tree has `docs/a`): `Docs` and everything below it are `DEL`. Test in Task 4.
3. **A stored Unix name with `\` or `:`, checked on Windows:** `DEL`, never the current "not a valid name on this platform" error, never a lookup of a different path. Test in Task 3.
4. **A symlink across platforms:** Unix records its size as the target's length, Windows as 0; an exact copy must not show `size`. Test in Task 1 and Task 3.
5. **`--require mode` across platforms** still compares mode (the user asked for it). Test in Task 3.

---

### Task 1: The translation rules (`cross.rs`)

**Files:**
- Create: `crates/fileset/src/cross.rs` (unit tests in the same file)
- Modify: `crates/fileset/src/lib.rs` (add `pub mod cross;`)

**Interfaces:**
- Produces:
  - `pub fn as_on(manifest: Platform, running: Platform, e: &mut Entry)`: no-op when equal. Otherwise:
    - running Windows: `e.mtime` cut to 100 ns and clamped to the NTFS range.
    - symlink with a target: relative as `manifest` reads it (Unix: not starting `/`; Windows: not starting `\`, `/`, or ASCII letter + `:`) → Unix→Windows swaps `/`→`\`, Windows→Unix swaps `\`→`/`. Absolute: unchanged.
    - symlink size: target length when running Unix, 0 when running Windows.
  - `pub const NEVER_CARRIED: [Field; 5] = [Mode, Uid, Gid, Nlink, Xattr];`
  - `pub fn not_possible(running: Platform, kind: Kind) -> bool`: true for `Fifo | Socket | CharDev | BlockDev` when `running == Windows`.

- [ ] **Step 1: Write the failing tests** in `cross.rs`:
  - `same_platform_changes_nothing`: an entry with nsec 123_456_789, target `a/b`, size 3 is unchanged for (Unix,Unix) and (Windows,Windows).
  - `to_windows_cuts_time`: nsec 123_456_789 → 123_456_700; `(-20_000_000_000, 5)` → `(-11_644_473_600, 100)`.
  - `to_unix_keeps_time`: (Windows→Unix) nsec 123_456_700 stays.
  - `relative_targets_swap`: Unix→Windows `../a/b` → `..\a\b`; Windows→Unix `..\a\b` → `../a/b`.
  - `absolute_targets_stay`: Unix→Windows `/etc/x` stays; Windows→Unix `C:\x`, `\\srv\s`, `/x` stay.
  - `symlink_size_follows_this_system`: Unix→Windows size 4 → 0; Windows→Unix target `a\bc` size 0 → 4.
  - `special_files_not_possible_on_windows_only`: `not_possible(Windows, Fifo)` true, `(Windows, File)` false, `(Unix, Fifo)` false.
- [ ] **Step 2: Run** `cargo test -q -p fileset --lib cross`. Expected: fails to compile (module missing).
- [ ] **Step 3: Implement** the three items above.
- [ ] **Step 4: Run** `cargo test -q -p fileset --lib cross`. Expected: all pass.
- [ ] **Step 5: Commit** `Add fileset's rules for a manifest from the other platform`.

### Task 2: Let check and list accept the other platform; update keeps refusing

**Files:**
- Modify: `crates/fileset/src/engine/mod.rs:122-132` and its test at `:164`
- Modify: `crates/fileset/src/engine/list.rs:37`, `update.rs:115`, `check.rs:41`

**Interfaces:**
- Produces: `pub fn updatable_here(manifest: Platform, running: Platform) -> anyhow::Result<()>` (replaces `usable_here`), error text: `this manifest was made on {manifest}, and this is {running}; update needs a manifest made on this system`.
- `check` keeps `let manifest_platform = store.meta()?.platform;` for Task 3.

- [ ] **Step 1: Tests:** rename the unit test to `updatable_here_allows_the_same_family_only` with the new text. In `crates/fileset/tests/engine.rs` add `list_reads_a_manifest_of_the_other_platform`: init a tree, flip the meta platform (open the store read-write, `set_meta` with the other `Platform`), `list` succeeds and prints the entries; and `update_refuses_a_manifest_of_the_other_platform` asserting the new message.
- [ ] **Step 2: Run** `cargo test -q -p fileset`. Expected: the new tests fail.
- [ ] **Step 3: Implement:** remove the call from `list` and `check`; `update` calls `updatable_here`.
- [ ] **Step 4: Run** `cargo test -q -p fileset`. Expected: pass.
- [ ] **Step 5: Commit** `Let fileset check and list read a manifest of the other platform`.

### Task 3: check across platforms

**Files:**
- Modify: `crates/fileset/src/engine/check.rs`
- Modify: `crates/fileset/src/report.rs` (`line_nop`, `CheckSummary`)
- Test: new `crates/fileset/tests/cross_platform.rs`

**Interfaces:**
- Consumes: `cross::as_on`, `cross::NEVER_CARRIED`, `cross::not_possible` (Task 1).
- Produces: `pub fn line_nop(path: &[u8], kind: Kind) -> String`; `CheckSummary { .., not_possible: Option<u64> }` (`None` on a same-platform check; `Some(n)` prints ` notpossible=n` after `warnings=`).

Behaviour when `manifest_platform != Platform::CURRENT`:
- The selection is `Selection::new(tier, ignore ∪ NEVER_CARRIED, require)`; `--require` wins.
- In the sink, `diff` gets a clone of `stored` passed through `as_on`.
- Second pass, in this order for a stored path the walk did not see:
  1. `rel_to_path` fails → `DEL` (same-platform keeps the error), and the path's prefix goes into the `replaced`-style set so its children are `DEL` too.
  2. `lstat` NotFound and `not_possible(CURRENT, stored.kind)` → `NOP`, counted in `not_possible`, not a difference.
  3. Otherwise as today.

- [ ] **Step 1: Write the failing tests** in `tests/cross_platform.rs`. Build the manifest with `init` on a tree, then rewrite it as the other platform would have recorded it (`put_batch` the edited entries, `set_meta` the other platform). Tests:
  - `a_copy_from_the_other_platform_is_clean`: entries rewritten as the other side records them (mode 0 and uid/gid 0 for a Windows manifest; for a Unix manifest checked on Windows, nsec with digits below 100 ns and mode 0640); outcome Clean, summary ends ` notpossible=0`.
  - `a_changed_file_is_still_found`: one file's content differs → `CHG f blake3=…`, outcome Differences.
  - `a_relative_symlink_target_is_compared_as_irsync_writes_it` (where symlinks are available): stored target in the other side's separators passes; a genuinely different target fails.
  - `require_mode_still_compares_mode`: `--require mode` gives a `mode=` line.
  - `#[cfg(windows)] a_fifo_from_unix_is_not_possible_here`: stored `p` with `Kind::Fifo`, Unix manifest → output `NOP p kind=fifo`, Clean, ` notpossible=1`.
  - `#[cfg(windows)] a_name_windows_cannot_hold_is_deleted`: stored `a:b`, `a\\b` and `d:x/f` → `DEL` lines for all three, Differences, no error.
  - `same_platform_summary_is_unchanged`: an ordinary check's summary has no `notpossible`.
- [ ] **Step 2: Run** `cargo test -q -p fileset --test cross_platform`. Expected: fail.
- [ ] **Step 3: Implement** as described above.
- [ ] **Step 4: Run** `cargo test -q -p fileset`. Expected: pass, old tests untouched.
- [ ] **Step 5: Commit** `Check a tree against a manifest of the other platform`.

### Task 4: Case-only clashes on Windows

**Files:**
- Modify: `crates/fileset/src/platform/windows.rs`, `unix.rs` (and `mod.rs` if it re-exports)
- Modify: `crates/fileset/src/engine/check.rs` (second pass)
- Test: `crates/fileset/src/platform/windows.rs` tests, `crates/fileset/tests/cross_platform.rs`

**Interfaces:**
- Produces: `pub fn name_matches_on_disk(abs: &Path) -> io::Result<bool>`: Windows asks `FindFirstFileW` for `abs` and compares its `cFileName` with the last component exactly; Unix returns `Ok(true)`.
- In `check`, cross-platform only, after a successful `lstat`: `Ok(false)` → `DEL` and the prefix into the `replaced`-style set.

- [ ] **Step 1: Tests:** `#[cfg(windows)] name_matches_on_disk_sees_case` (file `Readme`: `Readme` true, `README` false). In `cross_platform.rs`, `#[cfg(windows)] a_case_only_clash_is_deleted` (stored `readme` and `README`, disk `readme` → `DEL README` only) and `#[cfg(windows)] a_directory_case_clash_takes_its_contents` (stored `Docs`, `Docs/a`, disk `docs/a` → `DEL Docs`, `DEL Docs/a`).
- [ ] **Step 2: Run** on Windows (`cargo test -q -p fileset`), or check with `tools/typecheck-target.sh x86_64-pc-windows-msvc` here. Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: pass. Linux run unchanged.
- [ ] **Step 5: Commit** `Count a case-only clash as missing in a check from Unix`.

### Task 5: Docs

**Files:**
- Modify: `book/src/fileset/reference.md` (output lines: `NOP`; summary `notpossible=`; the `## Windows` section and the error list near line 431)
- Modify: `book/src/fileset/how-it-works.md:60-63` ("A manifest belongs to one family")
- Modify: `book/src/fileset/verify-irsync.md` (checking a copy between Unix and Windows)
- Modify: `book/src/reference/limitations.md` (if it says fileset cannot check across)

- [ ] **Step 1:** Write the changes in the book's style: what `check` compares across, what it leaves out (mode, owner, link count, xattrs), times in 100 ns steps, targets as irsync writes them, `NOP` for special files, `DEL` for names Windows cannot hold and case clashes, `update` still refuses.
- [ ] **Step 2: Run** `python3 -m unittest discover -s tools/tests` (only if a man-page chapter changed; see `tools/build-man.py`).
- [ ] **Step 3: Commit** `Book: fileset check across Unix and Windows`.

### Task 6: Full verification

- [ ] `cargo test -q --workspace --all-features --no-fail-fast`: all pass.
- [ ] `tools/ci.sh check`: passes.
- [ ] `tools/ci.sh typecheck`: passes (Windows code in Task 4).
- [ ] Windows tests run in CI on the PR.
