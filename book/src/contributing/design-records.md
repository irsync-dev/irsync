# Design records

The book describes irsync as it is. Why it is that way is recorded in
[`docs/`](../../../docs) in the repository: one decisions file per component, each entry
naming what was decided, why, and what it costs if the ruling turns out to
be wrong. Where a decisions file and the code disagree, the code is what
shipped.

| Record | What it holds |
| --- | --- |
| [IRSYNC_DECISIONS.md](../../../docs/IRSYNC_DECISIONS.md) | irsync's design and implementation decisions that the code does not show (its numbered rulings), and the points knowingly left open. |
| [FILESET_DECISIONS.md](../../../docs/FILESET_DECISIONS.md) | The rulings made while building `fileset`. |
| [FILEGEN_DECISIONS.md](../../../docs/FILEGEN_DECISIONS.md) | The rulings made while building `filegen`. |
| [IRSYNC_HARNESS_DECISIONS.md](../../../docs/IRSYNC_HARNESS_DECISIONS.md) | The rulings made while building `irsync-stress`, the irsync bugs the harness found, its acceptance run and its sweeps. |
| [NETSTRESS_DECISIONS.md](../../../docs/NETSTRESS_DECISIONS.md) | The calls made while building `irsync-netstress` and its fault layer, and the results of the real runs. |
| [SUPPLY_CHAIN_DECISIONS.md](../../../docs/SUPPLY_CHAIN_DECISIONS.md) | How the way from a commit to a user's install is guarded, and the trade-offs taken. |

## Architecture decision records

A decision that shapes irsync for a long time, and that had real
alternatives, gets an architecture decision record (ADR) of its own in
[`docs/adr/`](../../../docs/adr). An ADR is a short document about one
decision: the problem, the options that were weighed, what was chosen and
why, and what it costs. The decisions files above keep the many smaller
rulings made while building; an ADR is for the few that a newcomer should
read first.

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
   `docs/adr/ADR-XXXX-short-title.md`, where `XXXX` is the next free
   four-digit number. A number is never reused, not even that of a
   rejected ADR.
2. Write the title as the decision itself ("Resume sessions from the
   receiver's index"), not the topic ("Resuming").
3. Fill in every section, following the hints in the template, then delete
   the hints. A section that does not apply says "None" and why.
4. Open a pull request with the ADR at status Proposed, and link the issue
   it belongs to. The discussion happens in the review. When it is merged,
   its status is Accepted, or Rejected if it was turned down; a rejected
   ADR is kept, so nobody proposes the same thing without knowing.

An accepted ADR is not rewritten. To change course, write a new ADR that
names the old one under Supersedes, and change only the old one's status
line, to "Superseded by" with a link to the new one.

## History

[`docs/superpowers/`](../../../docs/superpowers)
is history: the specs ([`docs/superpowers/specs/`](../../../docs/superpowers/specs)), implementation plans ([`docs/superpowers/plans/`](../../../docs/superpowers/plans)) and
progress ledgers ([`docs/superpowers/ledgers/`](../../../docs/superpowers/ledgers)) that features were built from. They are not
updated as the code changes; read them for the reasoning at the time, and
the book and the code for the current state.

Open ideas, in no particular order, are in
[TODO.md](../../../TODO.md).
