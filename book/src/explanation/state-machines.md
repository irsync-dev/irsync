# How a transfer moves through its states

Each side of a transfer keeps a few small state machines. A state machine
here is just a record of where something stands (a file is being hashed, or
waits for an answer) and a fixed list of what may happen next. The
[Protocol](../reference/protocol.md#states) reference lists every move of every machine, one
row at a time, with a drawing of each. This page tells the same story in
order: how one file gets from the sender to the receiver, and what happens
when something gets in the way.

## Who keeps which machine

- **The client's connection** ([table](../reference/protocol.md#the-clients-connection)): the
  client dials, says `Hello`, runs the session, and dials again when the
  connection drops.
- **A connection on the daemon** ([table](../reference/protocol.md#a-connection-on-the-daemon)):
  the daemon checks the key and the request, finds the session, and runs it
  or leaves it for a resume.
- **The session**, once on each side: on the
  [receiver](../reference/protocol.md#the-session-on-the-receiver), which plans and decides when
  the session is over, and on the [sender](../reference/protocol.md#the-session-on-the-sender),
  which follows.
- **A file**, once for each file in flight, again on each side: on the
  [receiver](../reference/protocol.md#a-file-on-the-receiver) and on the
  [sender](../reference/protocol.md#a-file-on-the-sender).
- **A stored session** ([table](../reference/protocol.md#a-stored-session)): the record on
  disk that lets a later connection, or a later run, carry on.

The receiver leads. It compares the two listings, decides which files need
data, asks for them, and says when the session ends. The sender answers.
That holds whichever end is the client: in a push the client sends, in a
pull it receives.

## One file, start to end

Take a file that is new on the receiver, on a connection that holds.

```d2
shape: sequence_diagram
receiver
sender
receiver -> sender: "PlanItem"
sender -> sender: "Hashing"
sender -> receiver: "ChunkListStart"
receiver -> receiver: "Opening, Receiving"
receiver -> sender: "NeedChunks"
sender -> receiver: "chunks, on data streams, each ending with the mark"
receiver -> receiver: "Verifying"
receiver -> receiver: "Placing"
receiver -> sender: "FileAck DONE"
```

1. **The receiver plans it.** Its planner meets the file in the merged
   listings, finds it missing or different, stores it in the session's plan
   and sends a `PlanItem`. The file is now *Requested* on the receiver.
2. **The sender hashes it.** The `PlanItem` starts the file's machine on
   the sender in *Hashing*: it reads the file and cuts it into chunks, each
   with its hash. If the receiver has not granted room for another chunk
   list yet, the file waits in *Waiting for room*.
3. **The chunk list goes out.** The sender sends it and the file is
   *Listed*. From now on the sender answers the receiver's requests for
   chunks.
4. **The receiver opens the `.part`.** With the whole list in, the file
   moves to *Opening*: the receiver opens the partial file, takes over any
   chunks an earlier connection verified, and works out which chunks it
   lacks. It asks for those with `NeedChunks`, and copies locally what an
   older copy of the file already holds. The file is *Receiving*.
5. **The receiver checks the whole file.** Each chunk is checked against its
   hash as it is written. Once every chunk is in, the file is *Verifying*:
   the receiver checks the hash of the whole file.
6. **The sender has already said yes.** Each data stream ends with a mark:
   once the sender has read the stream's chunks, it looks at the source
   again, and is it still the file it hashed? If so, it says so at the end
   of the stream. When every stream of the file carried the mark, the
   receiver goes on to place it. Otherwise it asks: it sends `MayPlace` and
   the file is *Confirming*; the sender, now *Checking*, looks at the
   source again and answers `PlaceVerdict` unchanged.
7. **The receiver places it.** In *Placing* it renames the `.part` over the
   destination, records the file in its index, and sends `FileAck` `DONE`.
   Both sides now count the file *Placed*, and the stored progress marks it
   done.

The check in step 6 is what keeps a file that changed during the
transfer from being placed with old content: the sender only says yes once
it has looked again. Saying it at the end of the data saves the round trip
of asking.

A file whose content the receiver already has skips the transfer: after
*Opening* it goes straight to *Confirming*, and the receiver only updates
the metadata. A file that needs nothing at all is *Up to date* at planning
and never gets a `PlanItem`.

## When something gets in the way

### The source changes

The sender may notice that the file changed while it hashed it, while it
sent chunks or looked again at the end of a stream, or when the receiver
asked `MayPlace`. Each file gets one
retry. With the retry left, the sender says `WithdrawChunkList` (after a
`PlaceVerdict` changed, if the receiver had asked), goes back to *Hashing*
and sends a new chunk list. The receiver lets go of what it held for the
old list and opens the new one. If the file changes again, the
retry is spent: the sender sends `SourceError` and the file is *Given up*
on both sides. The run reports it and exits 23.

### The whole-file hash does not match

Every chunk passed its check, but the hash of the whole file did not. The
receiver sends `FileAck` `HASH_MISMATCH` and keeps the `.part`. The
sender uses the file's retry: it hashes again and sends a new list, and the
receiver adopts what it can from the `.part`. A second mismatch fails the
file (*Failed*), and the run exits 23.

### The connection drops

The session waits; the file machines do not. On the sender, every file in
flight is forgotten, with its retry. On the receiver, each `.part` writer
records how far it got. A file that was already being placed gets up to
10 seconds to finish, and is then recorded as done. The daemon's connection
ends in *Left for a resume*, the stored session becomes *Dormant*, and the
client is *Waiting to redial*.

On the next connection the client resumes the session. The receiver plans
the files that are not done again, under the same file ids, and each starts
over from *Requested* on the receiver and *Hashing* on the sender, with its
retry back. The receiver's `.part` keeps its verified chunks, so only the
rest crosses the network. [Sessions and resume](sessions-and-resume.md)
says more.

### The end of the session

The receiver's session moves from *Planning* to *Transferring* once every
path is planned, and to *Finishing* once nothing is in flight. Two checks
can come in between:

- With `--paranoid`, the receiver sends `Recheck` (*Re-checking*). The
  sender stats every file again and names the ones that changed; the
  receiver plans those again under new file ids, and they go through the
  file machines once more, with no retry left.
- With `-H`, the receiver asks about each name it is about to link to a
  file sent in this session (*Checking links*). A name that is now a file of its own is sent as one.

Then the receiver makes the hard links, runs the last deletions, sets the
directories' metadata and sends `SessionDone`. The sender's session only
ends there: it never decides on its own that the work is over. Both sides
delete the stored session, and the client closes the connection.

## Why it is built this way

Each machine's rules live in one small function that takes the state and
one event and says what to do, without touching files or the network. The
tables in the reference are the specification, and the code is tested
against them, row by row and with random sequences of events.
[How the state machines are built](../contributing/state-machines.md) has
the details for contributors.
