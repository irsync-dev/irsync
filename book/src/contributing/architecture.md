# How the code is built

This part of the book is for people who change irsync's code. It says which
crate does what, how the crates depend on each other, and which rules hold
across all of them. The chapters under Explanation say how irsync behaves
while it runs; the [design records](design-records.md) say why it was built
that way. This part is the map between them.

- [Inside the engine](engine.md) goes through `irsync-engine`, where most of
  the work happens, module by module.
- [The platform crate](platform.md) covers `irsync-platform`, the one place
  that calls the operating system.
- [Rules across the code](code-rules.md) lists the rules every crate
  follows, and the tests that hold it to them.

## The crates

The repository is one Cargo workspace. Every folder in
[`crates/`](../../../crates) is a crate. Most of them make up the
`irsync` program. The others are tools that test it or look inside it.

The program is split into crates with one job each
([ADR-0038](../../../docs/adr/ADR-0038-one-job-per-crate.md)). Each crate
uses only crates further down. The figure leaves out the shortcuts: a crate
near the top may also use one far below it directly, such as `irsync-cli`
calling `irsync-platform`.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: down
irsync: "irsync\n(the binary)"
cli: irsync-cli
web: irsync-web
client: irsync-client
daemon: irsync-daemon
sinks: irsync-telemetry-sinks
engine: irsync-engine
proto: irsync-proto
glob: irsync-glob
telemetry: irsync-telemetry
platform: irsync-platform
irsync -> cli
cli -> web
cli -> client
cli -> daemon
cli -> sinks
web -> client
web -> daemon
client -> engine
daemon -> engine
sinks -> engine
engine -> proto
engine -> glob
engine -> telemetry
engine -> platform
telemetry -> platform
```

From the top down:

| Crate | Its job |
| --- | --- |
| [`irsync`](../../../crates/irsync) | The binary. Its `main.rs` calls `irsync_cli::main()` and nothing else. The package also holds the integration tests, in `tests/`. |
| [`irsync-cli`](../../../crates/irsync-cli) | The command line: parsing the arguments, the output and `-P` progress, the exit codes, `irsync pair` and `irsync setup` over ssh, the user service that keeps the daemon running, and `irsync remote`. |
| [`irsync-web`](../../../crates/irsync-web) | The web admin panel server, `irsync web-admin` ([ADR-0059](../../../docs/adr/ADR-0059-web-admin-with-dioxus.md)). It reaches the daemon over the admin service, as `irsync remote` does. |
| [`irsync-client`](../../../crates/irsync-client) | Starts the engine as a client: reaches a server, runs a sync of one or more sources, lists exports, and sends admin requests. |
| [`irsync-daemon`](../../../crates/irsync-daemon) | Starts the engine as a server: accepts connections, checks the peer's key and grants, resolves the export a path names, and answers admin requests and invites. |
| [`irsync-telemetry-sinks`](../../../crates/irsync-telemetry-sinks) | Where logs, metrics and traces go: the logging setup, Prometheus, OpenTelemetry and flame graphs. |
| [`irsync-engine`](../../../crates/irsync-engine) | The sync itself: sessions, the network, walking and planning, chunking and hashing, writing files, the index, and the config file. See [Inside the engine](engine.md). |
| [`irsync-proto`](../../../crates/irsync-proto) | Every message the two ends send each other, the index records and the config file's message, generated from the `.proto` files in `proto/`; and the content-defined chunking both sides must agree on. |
| [`irsync-glob`](../../../crates/irsync-glob) | The wildcard matcher behind `--exclude` and `--include`, which `fileset list` uses too. |
| [`irsync-telemetry`](../../../crates/irsync-telemetry) | Records where the time and bytes go: per-session meters, span timings and process usage. |
| [`irsync-platform`](../../../crates/irsync-platform) | Every call into the operating system. See [The platform crate](platform.md). |
| [`irsync-man`](../../../crates/irsync-man) | The man pages that `irsync man` and `fileset man` show, built from the book ([ADR-0032](../../../docs/adr/ADR-0032-man-pages.md)). |
| [`irsync-tui`](../../../crates/irsync-tui) | The full-screen terminal interface. Empty until [#365](https://github.com/irsync-dev/irsync/issues/365) fills it. |

The tools beside the program:

| Crate | Its job |
| --- | --- |
| [`fileset`](../../../crates/fileset) | Records a tree in a manifest and checks a copy against it. Released with irsync; see [fileset](../fileset/introduction.md). |
| [`filegen`](../../../crates/filegen) | Makes test trees from a seed and changes them over time. See [Generating test trees with filegen](filegen.md). |
| [`irsync-stress`](../../../crates/irsync-stress) | Runs filegen, irsync and fileset in a loop. See [Stress testing](stress.md). |
| [`irsync-netstress`](../../../crates/irsync-netstress) | The same over a network that drops, delays and cuts. See [Network stress with netstress](netstress.md). |
| [`pbcap`](../../../crates/pbcap), [`pbwalk`](../../../crates/pbwalk) | The protocol capture file, and a tool that shows where its bytes go. See [Trace and capture the protocol](protocol-debugging.md). |
| [`irsync-multicall`](../../../crates/irsync-multicall) | irsync, fileset, pbwalk and filegen in one binary, picked by the name it runs under. Built to measure the saving ([#361](https://github.com/irsync-dev/irsync/issues/361)); not released. |

`fileset`, `filegen` and the two stress harnesses stand apart from irsync's
crates on purpose. They make their own system calls, so the platform rule
leaves them out.

The fuzz targets are in [`fuzz/`](../../../fuzz), a workspace of its own
with its own `Cargo.lock`; see "Fuzzing" in [Testing](testing.md#fuzzing).

## Where new code goes

A file goes to the lowest crate that has everything it needs. Code that
only a server runs goes to `irsync-daemon`, even when it could sit lower.
Code that reads the command line, prints for a person or picks an exit code
stays in `irsync-cli`: the client and daemon crates return what happened,
and the command line says it.

Two more rules decide many cases:

- **A call into the operating system** goes in `irsync-platform`, even a
  small one. See [The platform crate](platform.md).
- **Something that crosses the wire or lands on disk as a message** is
  defined in `irsync-proto`. See
  [Rules across the code](code-rules.md#the-protocol-crate).

## Features

Three Cargo features cut across the crates. Each lives in the engine, or
in the sinks crate, and the crates above it pass it on.

| Feature | What it adds |
| --- | --- |
| `otel` | OpenTelemetry export, and the trace context in the hello. On by default in `irsync-cli` and `irsync`, off in the library crates. |
| `netsim` | The fault-injecting network the netsim tests run on. Tests only. |
| `test-hooks` | Hooks the tests use to steer a session from inside. Tests only. |

[Cargo features](testing.md#cargo-features) says which tests need which.

## Where each part is explained

Start here, then follow the links. The chapters say how a part behaves;
the ADRs say why it was built that way.

| Part | Code | Explained in | Decided in |
| --- | --- | --- | --- |
| Sessions and resume | `irsync-engine`: `session/` | [Sessions and resume](../explanation/sessions-and-resume.md), [Protocol: States](../reference/protocol.md#states) | [ADR-0001](../../../docs/adr/ADR-0001-sessions-that-outlive-connections.md), [ADR-0012](../../../docs/adr/ADR-0012-resume-reconnect-and-watchdogs.md), [ADR-0062](../../../docs/adr/ADR-0062-state-machines-as-step-functions.md) |
| The transfer | `irsync-engine`: `scan`, `plan`, `delta`, `data_stream`, `part_file`, `tree_hash` | [The transfer algorithm](../explanation/transfer-algorithm.md), [Receiving a changed file](../explanation/receiving-a-changed-file.md) | [ADR-0006](../../../docs/adr/ADR-0006-transfer-protocol-and-hello-options.md), [ADR-0015](../../../docs/adr/ADR-0015-source-changes-during-sync.md), [ADR-0024](../../../docs/adr/ADR-0024-performance-and-durability-defaults.md) |
| Queues and limits | `irsync-engine`: `session/limits`, `session/listing_stream` | [Protocol](../reference/protocol.md) | [ADR-0013](../../../docs/adr/ADR-0013-bounded-queues-and-peer-limits.md) |
| Metadata, links and deletion | `irsync-engine`: `fs/`, `delete`, `session/family` | [Command line](../reference/command-line.md) | [ADR-0007](../../../docs/adr/ADR-0007-metadata-and-special-files.md), [ADR-0008](../../../docs/adr/ADR-0008-deletion-during-transfer.md) |
| The index and state on disk | `irsync-engine`: `index`, `gc`, `warm` | [Files and state](../reference/files-and-state.md) | [ADR-0005](../../../docs/adr/ADR-0005-session-index-and-gc.md) |
| The network | `irsync-engine`: `net/` | [Connections](../explanation/connections.md), [Networking](../explanation/networking.md) | [ADR-0009](../../../docs/adr/ADR-0009-discovery-relays-and-isolated-networks.md), [ADR-0035](../../../docs/adr/ADR-0035-cryptography-and-key-exchange.md) |
| Keys, grants and pairing | `irsync-engine`: `identity`; `irsync-daemon`: `authz`, `invites`; `irsync-cli`: `ssh/` | [Identity and trust](../explanation/identity-and-trust.md), [Threat model](../explanation/threat-model.md) | [ADR-0002](../../../docs/adr/ADR-0002-peer-identity-and-grants.md), [ADR-0011](../../../docs/adr/ADR-0011-pairing-and-first-use-over-ssh.md) |
| Config and management | `irsync-engine`: `config/`, `manage/`; `irsync-daemon`: `manage/` | [Configuration](../reference/configuration.md), [Management commands](../reference/management.md) | [ADR-0003](../../../docs/adr/ADR-0003-zero-config-single-config-file.md), [ADR-0037](../../../docs/adr/ADR-0037-admin-service.md) |
| The daemon | `irsync-daemon` | [Run the daemon](../how-to/run-the-daemon.md) | [ADR-0022](../../../docs/adr/ADR-0022-daemon-reload-and-no-root.md) |
| The command line | `irsync-cli` | [Command line](../reference/command-line.md) | [ADR-0004](../../../docs/adr/ADR-0004-cli-output-and-progress.md), [ADR-0021](../../../docs/adr/ADR-0021-command-grammar-and-operands.md) |
| Telemetry | `irsync-telemetry`, `irsync-telemetry-sinks` | [Watch a transfer with telemetry](../how-to/telemetry.md), [Metrics](../reference/metrics.md) | [ADR-0023](../../../docs/adr/ADR-0023-telemetry-spans-metrics-sinks.md) |
| Other systems | `irsync-platform` | [The platform crate](platform.md) | [ADR-0010](../../../docs/adr/ADR-0010-windows-port-and-platform-crate.md), [ADR-0014](../../../docs/adr/ADR-0014-receiver-write-containment.md) |

[Design records](design-records.md) lists every ADR with the crates it
touches.
