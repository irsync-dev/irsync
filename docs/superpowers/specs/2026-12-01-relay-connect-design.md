# Keep sync data off n0's relays unless asked

Issue: #433. Status: approved 2026-12-01.

## Why

n0's public relays are a shared, free service. irsync moves a lot of data,
and those bytes should not go through n0's servers. Today a sync runs over
the relay whenever it has no direct path, and it starts on the relay even
when a direct path exists (#385). n0 already rate-limits us there (#385,
#416).

The relay does two jobs. It helps the two sides find each other and punch
a direct path: that traffic is small, and it is what the relay is for. And
it carries the sync itself when there is no direct path, which is large.
This change keeps the first job and drops the second, unless the user asks
for it.

## Goals

- With the default settings, no sync session runs over n0's relays.
- A user can still choose relayed syncs over n0 (`transfer`), or over a
  relay of their own (a URL), where the data is always allowed.
- A daemon's owner can protect n0 for every client, whatever the clients
  set.
- When no direct path comes, the sync fails quickly and says what to do.

## Non-goals

- Turning relays off for connecting. `disabled` stays as it is today.
- Throttling relayed transfers ourselves.
- Fixing why some links never go direct (#416). That issue stays separate.

## Anti-goals

- Bulk data reaching n0 "just for a moment": while the path is down, while
  waiting for a better one, or for the start of a session. "Almost none" is
  the bar, not zero bytes: iroh keeps the relay path open beside the direct
  one, so a few packets may cross n0 between a path change and irsync
  closing the connection, and iroh may resend a lost packet over the relay
  on its own. That is accepted; patching iroh to rule it out is not part of
  this work (decided by the maintainer).
- Hiding the change. Someone with `relay = "default"` in a config file must
  find out, not get a different behaviour quietly.

## Approaches considered

1. **New values for the one `relay` setting** (chosen). `connect`,
   `transfer`, `disabled` or a URL. Every case is one word, no pair of
   settings can contradict each other, and it keeps the single key that
   commit 5eb5750b made from `relay` and `relay_mode`. The cost:
   `default` goes away, so old configs break loudly.
2. **A second setting, `--relay-data yes|no`.** It leaves `--relay` as
   it is, but brings back two keys where one does, allows meaningless pairs
   (`--relay disabled --relay-data yes`), and undoes 5eb5750b.
3. **Writing the choice into the URL** (`default?data`). Too clever, easy
   to get wrong. Dropped.

## The settings

`--relay` on the command line, `relay` in `[defaults]` and in a server's
entry (`irsync server add --relay`), and `daemon.relay` take:

| Value      | Relay used                | May the sync run over it?        |
|------------|---------------------------|----------------------------------|
| `connect`  | n0's public relays        | no: only over a direct path      |
| `transfer` | n0's public relays        | yes                              |
| `disabled` | none                      | (no relay; as today)             |
| a URL      | your own relay            | yes, but not over n0's           |

- `connect` is the default everywhere `default` was.
- `default` is refused wherever a relay is read: the flag, `config set`,
  and loading `irsync.toml`. The message names the replacements, for
  example: `relay "default" was renamed: use "connect" (n0's relays to
  connect, syncs only over a direct path) or "transfer" (syncs may also run
  over n0's relays)`.
- The daemon's start line shows `relay: connect (n0)` or
  `relay: transfer (n0)`.
- `--direct-timeout=N` on the client, and `direct_timeout` in `[defaults]`,
  in a server's entry and in `[daemon]`: how long to wait for a direct
  path. A duration in the existing duration format, default `15s`.
  Precedence as for the other dial settings: flag, server, `[defaults]`,
  built-in. *(My call: `[daemon]` gets the key too, because the daemon
  waits on its own side; see "Which side decides". No daemon flag, as the
  daemon's other timeouts have none.)*

`transfer` behaves as `default` does today, and `direct_timeout` does
nothing for it. A URL is held back from n0's relays like `connect`: a
client with its own relay can still end up on n0's when it dials a daemon
whose home relay is n0's, and the rule is that only n0's relays are kept
free of syncs. *(My call, from that rule.)* So `direct_timeout` applies to
a URL too.

## What is held back, and what is not

With `connect` (or a URL), nothing of a **sync session** after its
`Hello` goes over n0's relays: no file list, no checksums, no file data.
These may still use the relay, because they are small and are the relay's
job: the QUIC and TLS handshake, iroh's own path and hole-punching
traffic, a `Hello` (the daemon has to read it to tell a sync from the
rest), the pull's `Probe`, `pair`'s check that the daemon answers, and
listing a server's exports (`irsync host:`). The client still waits for a
direct path before it sends a sync's `Hello`, so with `connect` on both
sides not even that crosses n0.
*(My call: listings and the admin commands stay allowed over the relay;
they are small and a user waiting for one would rather it worked.)*

**Which relay counts as n0's.** The check is on the relay URL of the
selected path, not on "is it a relay". A path through n0's relay map
(iroh's `presets::N0`) is held back; a path through any other relay is
allowed. This matters when a `connect` client dials a daemon whose home
relay is self-hosted: that relay is fine.

## The client

1. Connect as today.
2. Watch the selected path (the client's `watch_paths` in
   `session/reconnect.rs` already does; the one in `net/tap/mod.rs` only
   logs).
3. With `connect`, do not send the `Hello` until the selected path is
   direct, or through a relay that is not n0's.
4. If that does not happen within `direct_timeout`, close the connection
   and fail the run, with:

   ```
   irsync: no direct path to myserver after 15s; n0's relays are used only to connect.
     Allow transfers over them with --relay transfer (the daemon must allow them too), or run a relay of your own and set it on both sides (--relay URL).
   ```

   This is a final error, not a reason to redial, unless the daemon has
   acknowledged a session in this run. *(My call: redialling would only wait another
   15 s for the same NAT.)*
5. **The direct path drops mid-sync.** When the selected path moves to
   n0's relay, close the connection at once, as if the network had dropped.
   The existing reconnect logic takes over: it redials and goes through
   steps 3 and 4 again for each attempt. A failed wait counts as a failed
   attempt, and the usual outage limit (`ReconnectOpts::max`) ends the run;
   running the command again resumes. Closing, rather than pausing the
   streams, is what keeps any bytes from reaching n0, and it reuses tested
   code. *(My call.)*

## The daemon: which side decides

Each side applies its own setting. The stricter one wins, with no protocol
change, following the pattern `pq_key_exchange = "require"` already uses
(`PQ_REQUIRED_CLOSE` in `net/endpoint.rs`, used in `daemon.rs`):

- A daemon with `connect` (or a URL) reads the `Hello`. For a push or
  a pull, once the client's access to the path is checked, it then waits until the selected path is direct or through a
  relay other than n0's, up to its own `direct_timeout`, before it answers.
  Other requests (listings, `Probe`, admin, the `pair` check) are
  answered at once. The wait does not count toward `HELLO_TIMEOUT`. If none
  comes, it closes the connection with a new close code and reason,
  `DIRECT_REQUIRED_CLOSE`.
- A client that sees that close code fails with: `irsync: myserver allows
  syncs only over a direct path, and none was found`, plus the hint that
  its owner can set `relay` to `transfer` or to a relay of their own. It
  does not redial for this unless the daemon acknowledged a session earlier
  in this run (then step 5 applies).
- Mid-sync, the daemon closes the connection as the client does in step 5.
- An older client, which knows nothing of this, sees an ordinary closed
  connection; that is acceptable during the beta.
- Only a daemon with `transfer` does not wait, so a `connect` client is
  held back by its own side alone. A daemon with a URL waits like one with
  `connect`, but holds back only n0's relays.

The `pair` check and listings are let through on the daemon as on the
client.

## Docs

Rewrite what this changes, in the book's plain style:

- `docs/PRODUCT.md`: "A relay is used only when no direct path exists"
  becomes: a relay helps the two sides connect; by default the sync itself
  runs only over a direct path.
- `book/src/how-to/direct-and-relay.md`: the new default, `transfer`, a
  URL, `--direct-timeout`, and what the failure looks like.
- `book/src/explanation/connections.md` and `explanation/networking.md`:
  the two jobs of a relay, and why n0's are kept to the first.
- `book/src/reference/limitations.md`: "Relays are slow" becomes "Syncs
  need a direct path by default".
- `book/src/reference/configuration.md` and `reference/command-line.md`:
  the values, `direct_timeout` and `--direct-timeout`. These feed the man
  pages: run `python3 -m unittest discover -s tools/tests`.
- `book/src/tutorial/first-sync.md`: the daemon's start line.
- `--help` text in `cli/mod.rs`.
- `CHANGELOG.md` at the next release: an Upgrading entry (`default` is
  gone; the new default is stricter). Written then, not on this branch.

## Tests

- Config and flag parsing: the four values, `default` refused with the
  message, `direct_timeout` precedence, `config get` defaults
  (`commands_e2e.rs` and `manage_config.rs` expect `default` today).
- The gating needs a relay in tests. iroh's test relay
  (`run_relay_server` in iroh's test utilities) can serve that; the "which
  relay is n0's" check then needs a test hook so that the local relay counts
  as n0's. Cases: no direct path → the client fails after the timeout with
  the message; daemon `connect` + client `transfer` → the daemon's close
  code and message; a URL relay → the sync runs over it; a direct path →
  the sync runs as today.
- The mid-sync drop: if the fault layer can move a connection from direct
  to relay, test that the connection closes and resumes once a direct path
  returns. Otherwise leave a note in the plan on why it is not covered.

## Left to the builder

- Exactly where in `run_with_reconnect` / `attempts` the wait goes, and
  how it shares the path stream with `watch_paths`.
- The close code's number and reason bytes, beside `PQ_REQUIRED_CLOSE`.
- How the "is this n0's relay" check reads iroh's path info (the selected
  path's relay URL against the N0 relay map), and the test hook's shape.
- The wording of messages and docs, within the above.
