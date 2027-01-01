# Summary

[Introduction](introduction.md)

# Tutorial

- [Your first sync](tutorial/first-sync.md)

# How-to guides

- [Troubleshoot a first sync](how-to/troubleshooting.md)
- [Send a shoot home from the road](how-to/send-a-shoot-home.md)
- [Run the daemon](how-to/run-the-daemon.md)
- [Run the daemon in a container](how-to/run-in-a-container.md)
- [Run the daemon on TrueNAS](how-to/run-on-truenas.md)
- [Run the daemon on a Synology NAS](how-to/run-on-synology.md)
- [Pair with a server over ssh](how-to/pair.md)
- [Pair a new device with a code](how-to/pair-with-a-code.md)
- [Change exports and settings](how-to/change-exports.md)
- [Manage a server from your client](how-to/remote-admin.md)
- [Manage a server with the web admin panel](how-to/web-admin-panel.md)
- [Connect directly or through a relay](how-to/direct-and-relay.md)
- [Run your own relay](how-to/run-your-own-relay.md)
- [Seed the index](how-to/seed-the-index.md)
- [Clean up state](how-to/clean-up.md)
- [Watch a transfer with telemetry](how-to/telemetry.md)
- [Verify a download](how-to/verify-a-download.md)

# Reference

- [Command line](reference/command-line.md)
- [Management commands](reference/management.md)
- [Remote addresses](reference/remote-addresses.md)
- [Configuration](reference/configuration.md)
- [Files and state](reference/files-and-state.md)
- [Metrics](reference/metrics.md)
- [Protocol](reference/protocol.md)
- [Known limitations](reference/limitations.md)

# Explanation

- [irsync or rsync?](explanation/irsync-or-rsync.md)
- [How we verify irsync's correctness](explanation/correctness.md)
- [How irsync is built](explanation/how-irsync-is-built.md)
- [Sessions and resume](explanation/sessions-and-resume.md)
- [Security](explanation/security.md)
- [Identity and trust](explanation/identity-and-trust.md)
- [Threat model](explanation/threat-model.md)
- [Connections](explanation/connections.md)
- [Which outside servers irsync contacts](explanation/outside-servers.md)
- [Networking](explanation/networking.md)
- [How a transfer moves through its states](explanation/state-machines.md)
- [The transfer algorithm](explanation/transfer-algorithm.md)
- [Receiving a changed file](explanation/receiving-a-changed-file.md)

# fileset

- [Introduction to fileset](fileset/introduction.md)
- [Tutorial: check a copy made with rsync](fileset/tutorial.md)
- [Verify an rsync or rclone transfer](fileset/verify-other-tools.md)
- [Verify an irsync transfer](fileset/verify-irsync.md)
- [Check data for bitrot](fileset/bitrot.md)
- [Keep a manifest current](fileset/keep-current.md)
- [fileset reference](fileset/reference.md)
- [How fileset works](fileset/how-it-works.md)

# Contributing

- [Set up a development checkout](contributing/setup.md)
- [What a contribution needs](contributing/requirements.md)
- [From an edit to main](contributing/build-pipeline.md)
- [Testing](contributing/testing.md)
  - [Generating test trees with filegen](contributing/filegen.md)
  - [How filegen works](contributing/filegen-internals.md)
  - [Stress testing](contributing/stress.md)
  - [Hunting bugs](contributing/bug-hunting.md)
  - [Network stress with netstress](contributing/netstress.md)
  - [How netstress works](contributing/netstress-internals.md)
- [Trace and capture the protocol](contributing/protocol-debugging.md)
- [Performance](contributing/performance.md)
- [How the code is built](contributing/architecture.md)
  - [Inside the engine](contributing/engine.md)
  - [How the state machines are built](contributing/state-machines.md)
  - [The platform crate](contributing/platform.md)
  - [Rules across the code](contributing/code-rules.md)
- [Design records](contributing/design-records.md)
- [Releasing](contributing/releasing.md)
  - [Testing a release](contributing/release-testing.md)
  - [Supply chain security](contributing/supply-chain.md)
  - [Our forks of iroh and noq](contributing/forks.md)
  - [The release signing key](contributing/release-signing-key.md)
- [This website](contributing/website.md)
