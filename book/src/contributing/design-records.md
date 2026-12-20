# Design records

The book describes irsync as it is. Why it is that way is recorded in
[`docs/adr/`](../../../docs/adr) in the repository, as architecture decision records
(ADRs). An ADR is a document about one decision, or a few that belong
together: the problem, the options that were weighed, what was chosen and
why, and what it costs. Where an ADR and the code disagree, the code is what
shipped.

The ADRs below were written after the fact, from the decision files and
design specifications that the features were built from. Each names its
sources at the top and says where the code has moved on since. They are
numbered in the order the decisions were first made.

| ADR | Decision | Areas |
| --- | --- | --- |
| [ADR-0001](../../../docs/adr/ADR-0001-sessions-that-outlive-connections.md) | Sync through sessions that outlive their connections | `irsync`, `irsync-engine`, `irsync-proto`, `area:foundational`, `area:protocol` |
| [ADR-0002](../../../docs/adr/ADR-0002-peer-identity-and-grants.md) | Identify peers by Ed25519 key and authorize them by grants that name clients | `irsync-engine`, `irsync-daemon`, `irsync-cli`, `area:security`, `area:daemon`, `area:client` |
| [ADR-0003](../../../docs/adr/ADR-0003-zero-config-single-config-file.md) | Work without a config file, and keep all settings in one irsync.toml | `irsync-engine`, `irsync-cli`, `irsync-proto`, `area:client`, `area:daemon` |
| [ADR-0004](../../../docs/adr/ADR-0004-cli-output-and-progress.md) | Keep output like rsync: silent by default, with a live progress block on a terminal | `irsync-cli`, `irsync-tui`, `area:client` |
| [ADR-0005](../../../docs/adr/ADR-0005-session-index-and-gc.md) | Keep session state in one SQLite index per export root, keyed by entry id | `irsync-engine`, `irsync-proto`, `irsync-daemon`, `irsync-client`, `irsync-cli`, `area:protocol`, `area:daemon`, `area:client`, `area:perf` |
| [ADR-0006](../../../docs/adr/ADR-0006-transfer-protocol-and-hello-options.md) | Transfer by content-defined chunks, and carry the client options in the handshake | `irsync-proto`, `irsync-engine`, `area:protocol` |
| [ADR-0007](../../../docs/adr/ADR-0007-metadata-and-special-files.md) | Carry metadata, special files and hard links by rsync's rules | `irsync-engine`, `irsync-platform`, `area:protocol`, `area:platform` |
| [ADR-0008](../../../docs/adr/ADR-0008-deletion-during-transfer.md) | Delete per directory during the transfer, only where the listing is complete | `irsync-engine`, `irsync-cli`, `irsync-proto`, `area:protocol` |
| [ADR-0009](../../../docs/adr/ADR-0009-discovery-relays-and-isolated-networks.md) | Find peers through iroh, keep sync data off public relays, and work with no internet | `irsync-engine`, `irsync-client`, `irsync-daemon`, `area:network` |
| [ADR-0010](../../../docs/adr/ADR-0010-windows-port-and-platform-crate.md) | Port to Windows by having each side state its platform, with system calls behind one platform layer | `irsync-platform`, `irsync-engine`, `irsync`, `area:platform`, `os:windows`, `dependencies` |
| [ADR-0011](../../../docs/adr/ADR-0011-pairing-and-first-use-over-ssh.md) | Use ssh only once, in irsync pair, to install a lasting daemon | `irsync-cli`, `irsync-daemon`, `area:client`, `area:packaging`, `area:site`, `area:book` |
| [ADR-0012](../../../docs/adr/ADR-0012-resume-reconnect-and-watchdogs.md) | Resume from the creating endpoint, bound each outage, and never time out on honest work | `irsync-engine`, `irsync-proto`, `area:protocol`, `area:network` |
| [ADR-0013](../../../docs/adr/ADR-0013-bounded-queues-and-peer-limits.md) | Bound every queue between the peers and fail sessions that break protocol limits | `irsync-engine`, `irsync-proto`, `area:protocol`, `area:security`, `area:perf` |
| [ADR-0014](../../../docs/adr/ADR-0014-receiver-write-containment.md) | Keep every receiver write inside the destination, through directory handles that follow no links | `irsync-engine`, `irsync-platform`, `area:security`, `area:platform`, `area:perf` |
| [ADR-0015](../../../docs/adr/ADR-0015-source-changes-during-sync.md) | Never place a file in a state the source never held | `irsync-engine`, `area:protocol` |
| [ADR-0016](../../../docs/adr/ADR-0016-fileset-manifest-and-verbs.md) | Record a tree in a manifest with init, update, check and list | `fileset`, `area:fileset` |
| [ADR-0017](../../../docs/adr/ADR-0017-fileset-walk-hash-and-stores.md) | Walk in parallel, hash in a bounded pipeline, and store manifests in fjall or redb | `fileset`, `area:fileset`, `area:perf` |
| [ADR-0018](../../../docs/adr/ADR-0018-filegen-seeded-workload-model.md) | Generate reproducible file-system workloads from a seed | `filegen`, `area:fileset`, `area:tests` |
| [ADR-0019](../../../docs/adr/ADR-0019-filegen-config-log-and-resume.md) | Configure filegen in YAML, log in key=value lines, and resume a run into the same history | `filegen`, `area:fileset`, `area:tests` |
| [ADR-0020](../../../docs/adr/ADR-0020-stress-harness.md) | Prove correctness with a loop of filegen, irsync and fileset, judged by manifests | `irsync-stress`, `filegen`, `fileset`, `area:tests` |
| [ADR-0021](../../../docs/adr/ADR-0021-command-grammar-and-operands.md) | Give every command a noun-verb grammar, name the sync, and use one operand syntax | `irsync-cli`, `irsync`, `area:client` |
| [ADR-0022](../../../docs/adr/ADR-0022-daemon-reload-and-no-root.md) | Reload the daemon in place on SIGHUP, and refuse to run it as root | `irsync-daemon`, `area:daemon`, `area:security` |
| [ADR-0023](../../../docs/adr/ADR-0023-telemetry-spans-metrics-sinks.md) | Instrument once with spans and metrics, and send them to three sinks | `irsync-telemetry`, `irsync-telemetry-sinks`, `area:telemetry`, `area:perf` |
| [ADR-0024](../../../docs/adr/ADR-0024-performance-and-durability-defaults.md) | Set transport, concurrency and fsync defaults from measurements | `irsync-engine`, `irsync-cli`, `area:perf`, `area:network` |
| [ADR-0025](../../../docs/adr/ADR-0025-network-fault-testing.md) | Test over a simulated bad network with a seeded fault layer inside iroh | `irsync-netstress`, `irsync-engine`, `area:tests`, `area:network` |
| [ADR-0026](../../../docs/adr/ADR-0026-website-and-book.md) | Publish a landing page and a Diátaxis book that share one set of styles | `area:site`, `area:book`, `type:docs` |
| [ADR-0027](../../../docs/adr/ADR-0027-release-flow-and-branches.md) | Release from a branch per release line, with the tag pushed last | `area:ci`, `area:packaging`, `os:freebsd`, `github_actions` |
| [ADR-0028](../../../docs/adr/ADR-0028-protocol-capture-and-pbwalk.md) | Make the protocol visible: a message trace, capture files, a key log and pbwalk | `pbcap`, `pbwalk`, `irsync-proto`, `irsync-engine`, `area:protocol`, `area:fileset`, `area:telemetry` |
| [ADR-0029](../../../docs/adr/ADR-0029-repository-governance-and-hardening.md) | Guard the repository with rules one maintainer can live with, kept as code | `area:security`, `area:ci`, `github_actions` |
| [ADR-0030](../../../docs/adr/ADR-0030-dependencies-and-pinned-tools.md) | Admit dependencies through cargo-deny, and pin tools and Actions to exact hashes | `dependencies`, `github_actions`, `area:ci`, `area:security` |
| [ADR-0031](../../../docs/adr/ADR-0031-release-gate-and-verifiable-files.md) | Publish through an approved release environment, with files anyone can verify | `area:security`, `area:ci`, `area:packaging` |
| [ADR-0032](../../../docs/adr/ADR-0032-man-pages.md) | Build the man pages from the book and ship them with every install | `irsync-man`, `irsync-cli`, `fileset`, `area:book`, `area:packaging` |
| [ADR-0033](../../../docs/adr/ADR-0033-fuzzing-and-static-analysis.md) | Check the code with fuzzing and layered static analysis, new checks advisory first | `fuzz`, `irsync-proto`, `irsync-engine`, `area:tests`, `area:ci`, `area:security` |
| [ADR-0034](../../../docs/adr/ADR-0034-docs-per-release-channel.md) | Publish the book once per release channel, with a switcher and a source link | `area:site`, `area:book`, `area:ci` |
| [ADR-0035](../../../docs/adr/ADR-0035-cryptography-and-key-exchange.md) | Use aws-lc-rs and ssh-key 0.7, and offer a hybrid post-quantum key exchange first | `irsync-engine`, `irsync-daemon`, `irsync-client`, `irsync-cli`, `irsync-telemetry-sinks`, `area:security`, `area:network`, `area:perf`, `dependencies` |
| [ADR-0036](../../../docs/adr/ADR-0036-test-tools-on-windows-and-cross-platform.md) | Run filegen and fileset on Windows, and check manifests across Unix and Windows | `fileset`, `filegen`, `area:fileset`, `area:platform`, `os:windows` |
| [ADR-0037](../../../docs/adr/ADR-0037-admin-service.md) | Manage a server remotely through an admin service on the same protocol | `irsync-daemon`, `irsync-proto`, `irsync-cli`, `area:daemon`, `area:protocol` |
| [ADR-0038](../../../docs/adr/ADR-0038-one-job-per-crate.md) | Split crates/irsync into crates with one job each | `irsync`, `irsync-engine`, `irsync-client`, `irsync-daemon`, `irsync-cli`, `irsync-tui`, `irsync-multicall`, `irsync-platform`, `irsync-proto`, `irsync-telemetry`, `irsync-telemetry-sinks`, `irsync-glob`, `area:client`, `area:daemon`, `area:protocol`, `rust` |
| [ADR-0039](../../../docs/adr/ADR-0039-issue-labels-and-milestones.md) | Sort issues by labels, milestones and sub-issues, with rules agents apply | `area:ci` |
| [ADR-0040](../../../docs/adr/ADR-0040-version-from-esh-version.md) | Every version text comes from esh-version | `irsync-engine`, `irsync-proto`, `irsync-cli`, `filegen`, `fileset`, `pbwalk`, `irsync-stress`, `irsync-netstress`, `area:client`, `area:protocol`, `area:fileset`, `area:telemetry`, `area:tests` |
| [ADR-0041](../../../docs/adr/ADR-0041-publish-crates-to-crates-io.md) | Publish every crate to crates.io, by hand for now | `irsync-engine`, `irsync-cli`, `area:packaging`, `area:client` |
| [ADR-0043](../../../docs/adr/ADR-0043-target-tiers.md) | Test every target by its tier | `area:ci`, `area:packaging`, `os:freebsd`, `os:macos`, `os:windows` |

The areas are the crates and the issue labels (see
[`labels.toml`](../../../.github/labels.toml)) that a decision touches.

## Architecture decision records

A decision that shapes irsync for a long time, and that had real
alternatives, gets an ADR of its own in
[`docs/adr/`](../../../docs/adr).

[ADR-0001](../../../docs/adr/ADR-0001-sessions-that-outlive-connections.md)
is the first: why a sync in irsync is a session that outlives its
connections, carried over iroh. It answers
[#24](https://github.com/irsync-dev/irsync/issues/24), the problem the
project exists to fix.

Write an ADR when a change:

- adds or changes the wire protocol or stored state in a way that is hard
  to undo;
- adds a dependency that the design then rests on, as iroh is;
- changes what irsync promises its users, such as the correctness claim or
  how it connects;
- picks one of several reasonable approaches, and the next person would
  otherwise ask why.

A bug fix, a new flag that follows an existing pattern, or a choice that is
cheap to reverse does not need one.

To write one:

1. Copy [`ADR-0000-template.md`](../../../docs/adr/ADR-0000-template.md) to
   `docs/adr/DRAFT-N-short-title.md`, where `N` is the number of its issue
   (leave `N-` out when there is none). It gets its ADR number only right
   before it is merged, so that two branches do not take the same one.
   Until then, refer to it by its full name, `DRAFT-N-short-title`.
2. Write the title as the decision itself ("Resume sessions from the
   receiver's index"), not the topic ("Resuming").
3. Fill in the header:
   - **Status:** Proposed, Accepted, Rejected, Deprecated, or Superseded by
     a later ADR.
   - **Date:** the date of the last change of status.
   - **Author:** your name and GitHub login.
   - **Areas:** the crates and the issue labels the decision touches.
   - **Issues:** every issue the decision belongs to, or "none".
   - **Pull requests:** every pull request that carried it out, added as
     they are opened.
   - **Supersedes:** the older ADR this one replaces, or "none".
4. Fill in every section, following the hints in the template, then delete
   the hints. A section that does not apply says "None" and why.
5. Open a pull request with the ADR at status Proposed, and link the issue
   it belongs to. The discussion happens in the review. When it is merged,
   its status is Accepted, or Rejected if it was turned down; a rejected
   ADR is kept, so nobody proposes the same thing without knowing.
6. Right before the merge, give it its number. Until you do, CI fails at
   once and runs no builds or tests.
   - Bring the branch up to date with `main`.
   - Take the four-digit number in
     [`NEXT-ADR-NUM`](../../../docs/adr/NEXT-ADR-NUM). A number is never
     reused, not even that of a rejected ADR.
   - Rename the file to `ADR-XXXX-short-title.md`, start its title with
     `# ADR-XXXX: `, and replace the draft's name everywhere it is used.
   - Write the next number and the name of your ADR into `NEXT-ADR-NUM`,
     such as `0043 after ADR-0042-show-debug-report`.

   If `NEXT-ADR-NUM` then has a merge conflict, another branch took the
   number first. Keep the line from `main` and number your ADR again.

An accepted ADR is not rewritten. To change course, write a new ADR that
names the old one under Supersedes, and change only the old one's status
line, to "Superseded by" with a link to the new one.

Open ideas, in no particular order, are in
[TODO.md](../../../TODO.md).
