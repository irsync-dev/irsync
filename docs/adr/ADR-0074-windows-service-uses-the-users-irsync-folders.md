# ADR-0074: The Windows service uses the user's own irsync folders

- **Status:** Accepted
- **Date:** 2026-12-30
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-cli`, `irsync-platform`, `area:daemon`, `area:security`,
  `os:windows`
- **Issues:** [#791](https://github.com/irsync-dev/irsync/issues/791)
- **Pull requests:** [#1337](https://github.com/irsync-dev/irsync/pull/1337)
- **Supersedes:** in [ADR-0071](ADR-0071-windows-daemon-as-a-service.md),
  the part of decision 3 that puts the virtual account's config, keys and
  state in `%ProgramData%\irsync\USER`

## Summary

The daemon's Windows service, run by its virtual account
`NT SERVICE\irsync-USER`, reads and writes the same irsync folders as the
user who set it up: the config folder `%APPDATA%\irsync` and the state
folder `%LOCALAPPDATA%\irsync`. `irsync setup` gives the virtual account
access to those two folders. There is one config, as on every other system.

## Context

ADR-0071 gave the virtual account a config, keys and state of their own, in
`%ProgramData%\irsync\USER`, so that the service would need nothing from
the user's profile. When we started to build it, that turned out to split
irsync in two:

- On Windows, as elsewhere, the client and the daemon share one
  `irsync.toml`. Every command reads it: `irsync export add`,
  `irsync grant add`, `irsync config`, `irsync show`, `irsync remote`.
- With a second config under `%ProgramData%`, each of those would have to
  learn which of the two files it is meant to change, and `irsync show`
  which daemon lock to read. ADR-0071 did not say how.
- The daemon's key, made by `irsync setup` in the config folder, would have
  to be copied, and the copies kept apart from then on.

Windows lets an account that has been granted a folder open it by its full
path, even inside another user's profile: every account may pass through
folders it cannot list. And files irsync writes take the access of their
folder (`crates/irsync-platform/src/windows/private.rs`), so a grant on the
folder covers the files written there later, the config rewritten in place
included.

The client's own key is not in either folder: it is in
`%USERPROFILE%\.irsync` (`--identity`).

## Options considered

### Option 1: Grant the virtual account the user's irsync folders (chosen)

- **Good:** one config, as everywhere else; every command works as it does
  today; `irsync show` sees the daemon's lock; no key to copy.
- **Bad:** the service can read and write the user's irsync config and
  state, not only its own.

### Option 2: A config of its own in `%ProgramData%` (ADR-0071)

- **Good:** the service needs nothing from the profile.
- **Bad:** two configs, and every command must choose one; the daemon key
  copied and kept apart.

### Option 3: The user's whole profile

- **Bad:** far more than the daemon needs, the client's key included.

## Decision

We will grant the virtual account `NT SERVICE\irsync-USER` full access to
`%APPDATA%\irsync` and `%LOCALAPPDATA%\irsync`, inherited by what is in
them, when `irsync setup` installs the service, and take those grants away
when it removes it. The service runs `irsync.exe service-daemon` with the
full path of that config, as the Unix services do. The daemon's log,
`daemon.log`, is in the state folder.

The rest of ADR-0071 stands: the program in `%ProgramFiles%\irsync`, a
grant per export folder, an admin to install, the firewall rule per
service, `--service-account=user` as the choice.

## Consequences

- One config and one daemon key on Windows, as on Unix.
- The service, and so a flaw in the daemon, can change the user's irsync
  config. It can on Unix too, where the daemon runs as the user.
- A user who moves their irsync folders, or a roaming profile that is not
  there at boot, leaves the service without its config; the daemon then
  fails to start, and `irsync show` and the System event log say so.
- An upgrade or a second `irsync setup` checks the grants again and adds
  what is missing.

## Impact

- **Users:** none beyond ADR-0071: no second config to know about.
- **Stored state:** none moves; nothing in `%ProgramData%\irsync` but the
  program.
- **Security:** the virtual account gets the user's two irsync folders, and
  not the client's key in `%USERPROFILE%\.irsync`.
- **Platforms:** Windows only.

## References

- [ADR-0071](ADR-0071-windows-daemon-as-a-service.md): the service.
- [#791](https://github.com/irsync-dev/irsync/issues/791).
