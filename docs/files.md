# The files of a project

A project is one ww_tape file, with a folder beside it for the runs' bulk. This page explains how the file, its chains
and the chunks inside them are laid out. It is the second page of [How eventfull works](how-it-works.md).

## A project is one file

A project is a file `<name>.wwt`. Every run of the project is an owner in it. The file holds:

- the project's entries: each call (a run begun or closed, a put, a hide, an undo) is one record, in the order made;
- every run's record, clocks, clock maps and track definitions;
- the chunks of every events track and every slow series.

A folder beside it, `<name>.files/`, holds the **stream files**. A track that asks for it, or a series whose declared rate
is high, is written to a file of its own, named by its run and its track. A run is named by its `RunId` in 48 hex
digits: a hash of the run record, then a 64-bit nonce. In deterministic mode the nonce is 0, so the same seeded run gets
the same id every time. A track id is 16 hex digits.

```text
<name>.wwt                              the project file: entries, runs, clocks, events tracks, slow series
<name>.files/<run id>-<track id>.wwt    a stream file: one track on a chain of its own
.<name>.compact                         the copy a compact writes; renamed over the project file, else removed at the next open
```

There is no run directory, no store journal and no separate catalogue: the project file's entries are the journal.

## Chains and pieces

A **chain** is a sequence of **pieces**. The project file is one chain and each stream file is another. A piece is a
stretch of its file that a reader can open alone, because each piece repeats the definitions it needs (each states
the wire version of its type, which a reader checks first and refuses if newer or of another line):

- the clocks and the clock maps;
- the track definitions;
- the run record.

A piece is cut when it reaches its size (`PIECE_BYTES_DEFAULT`, 256 MiB, for a stream file) or a chunk count, or when
`ProjectFile::cut` asks. A project file is written as one piece: its mux cuts only at the index's state entries, when
asked, or by `ProjectOptions::cut`, which is off by default. The figure shows a project with one stream file.

A close of a project file also cuts when the next opening then reads much less (`ProjectOptions::gather`). Such a
**gather** puts the project's state and every definition in force into the new piece. The project file also defines the
track of each stream file of a closed run, under an owner that is not the run. An opening of a gathered project reads the
newest piece and the indexes of the pieces before it, and opens no stream file. For each closed run whose live log holds
nothing that its chunks lack, the gather also writes marks that switch the log off. Any other run is opened by the whole
file's index, so its last items show too.

A close gathers when the open wrote something, no run is open, and the bytes an opening would pass over reach both 32 MiB
and four times what the gather writes. The close then takes longer: 2.5 s for a project of 1.08 GB and 1,001 runs, which
gets 14 MB. Everything the user wrote is in the file before the gather starts. A process killed during it leaves a project
that opens as it was, and the next close that wrote gathers again. A gather that fails, on a full disk for example, does
not fail the close: `ProjectFile::close_told` tells it.

```mermaid
flowchart TB
    P[name.wwt: project file chain] --> P0[piece 0] --> P1[piece 1]
    F[name.files/: stream files] --> S[run id-track id.wwt: chain of its own]
    S --> S0[piece 0] --> S1[piece 1]
    P0 --> E1[entry] --> C1[chunk: track A] --> C2[chunk: track B] --> E2[entry]
```

Which chain a track is written to depends on whether its producer asks for one of its own:

- Every events track of a run shares the project file, unless it asks for `EventsChain::Own`, as a bulk track does: a
  packet track (`eventfull_packets`) goes to a stream file, so the project file stays small.
- Every series track shares the project file, unless it asks for `SeriesChain::Own`, as a producer needing one does
  (SDR, video), which gets a stream file.
- A project holds at most `RunOptions::own_chains_max` (128) stream files open while written.
- A memory project keeps no files: its pieces stay in a bounded ring.

The chunks of a stream file are aligned to 4 KiB, so a reader maps the file and reads them in place.

## Locks

A file being written is locked by the kernel's lock on the open file itself (`ww_tape_fs`). No lock file is made, so a
crash leaves nothing to clean up. The project file holds one while a store is open to write, and each stream file holds
one while its track is written. A second writer of a file, in this process or another, is refused. A forked child that
inherits the descriptor does not keep the lock.

Another process opens the project to read with `Store::open_read`: it takes no lock, writes nothing and follows the
file as it grows. `Store::compact` removes the bytes of hidden runs: it writes the copy to `.<name>.compact`, syncs it
and renames it over the project file. A kill leaves the old project or the compacted one; the next open removes a copy
left behind. A reader open to read sees the new file at its next refresh and follows it from the start.

An open to read costs what the file's last stretch and its runs still written cost, not what its whole history costs.
The project file's index is read once per process and shared by every reader of the file. The follow starts right after
the file's newest checkpoint. What lies before comes from the index: the blocks of definitions and entries, then the
blocks of the runs not closed there. A closed run is read from its files when it is asked for, and a run reopened later
takes its blocks then. Where the index can't vouch for everything before the checkpoint, the follow reads the file from
its first block.

## Chunks

Items are written in **chunks**. A chunk holds up to 4096 items of one track (`CHUNK_ITEMS_MAX`), or fewer once its
payload reaches 1 MiB (`CHUNK_BYTES_DEFAULT`). Each chunk is one block with its own checksum. Blocks of different
tracks interleave in write order, and a reader fetches one track's chunks alone through the piece's index.

A chunk stores its columns separately, so a reader decodes only the columns it needs:

| Chunk | Columns |
|---|---|
| Events | starts, optional ends, optional flags, payload lengths, payloads |
| Series | one column per channel; the head carries the time grid |

## The time codec

Event starts are the bulk of the data, so they get a compact encoding. A chunk stores its starts in one of two modes:

- **Implicit**: every gap between starts is equal, so a first tick and a period describe the whole chunk. A perfectly
  periodic track costs almost nothing.
- **Linear frame of reference**: items are cut into groups of 128. Each group stores a line (a first tick and a slope)
  and, per item, only a small residual from that line, packed to the bits the group's widest residual needs. The
  encoder keeps the slope only when it narrows the residuals. A track with a 1 ms period and a little jitter stores
  only the bits of the jitter, not those of the period, and data without a trend loses nothing.

The other columns are packed per group of 128 items too:

- Ends are stored as durations above the group's shortest. The group's shortest plus its widest bound the longest
  item, which an overlap query uses to stop scanning backward.
- Flags are packed per group, and each group also records the OR of its flags.
- The decoder is integer only and deterministic: the same items always give the same bytes.

A search finds an item by bisecting the chunk directory, then the group first ticks, then inside the group. An item by
ordinal is one lookup, so anchors and links that name an ordinal stay cheap. The exact layouts are in ww_tape's book.

## Summaries

A reader that draws a zoomed-out track must not touch every item. The writer therefore also writes **summary nodes**,
a tree over item numbers rather than over time, so a sparse track has no empty nodes:

- For events, a level-0 node covers 2048 items and each level above covers 16 nodes of the level below. A node holds
  its first and last start, the OR of its flags and, for spans, its latest end. The count is implicit.
- For a series, a level-0 node covers a power of two of samples that the track picks, with the statistics the track
  declares (minimum, maximum, sum). Each level above covers 16 nodes below.

## Order and late items

An events track may receive items out of order. The track keeps its own items strictly ordered in four steps:

1. Each item goes into the track's open chunk at the place its start gives.
2. An item becomes final once the track holds 64 later items (the reorder window, `REORDER_WINDOW_DEFAULT`).
3. The oldest final items are sealed into a chunk, which never changes again.
4. An item that starts before the newest final item is **late**. It goes to the run's **backfill run**, a second run
   made when the first late item arrives and shown inside its parent.

A reader merges a run and its backfill run. `Store::straighten` rewrites the two as one ordered run on request.

## Recovery

A crash costs little, and damage never fails an open:

- A reader finds a piece by its tail, or from its newest checkpoint, or by scanning, and trusts only blocks whose
  checksum holds.
- `RunWriter::recover` reopens a run whose writer stopped and seals what its live log still holds.
- `ReadMode::Salvage` reads past damage and marks items that may be wrong.

A close waits for the disk, so a power failure after it takes nothing. `Outlasts::Process` leaves the wait out, for a
program that runs for one log line. A power failure may then take the newest runs. When it leaves a hole in the newest
piece, the runs before still read, and an open to write is refused with `Refused::Hole`.

Next: [the store](store.md).
