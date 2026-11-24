# The files of a run

A run is written to ww_tape files in a directory of its own. This page explains how the directory, its chains and the
chunks inside them are laid out. It is the second page of [How eventfull works](how-it-works.md).

## A run is a directory

A store has a run root. Each run is a directory named by its `RunId` in 48 hex digits: a hash of the run record, then
a 64-bit nonce. In deterministic mode the nonce is 0, so the same seeded run gets the same id every time.

```text
<root>/<run id>/events/00000000.wwt    the shared chain: every events track and every slow series
<root>/<run id>/events/00000001.wwt
<root>/<run id>/<track id>/00000000.wwt one high-rate series track, track id in 16 hex digits
<root>/<run id>/writer.lock            held while a writer lives
<root>/journal/<session>.wwt           the store journal, one file per store session
<root>/store.lock                      held shared by every open store; gc needs it exclusively
```

## Chains and pieces

A **chain** is a sequence of numbered **pieces**. A piece is one `.wwt` file that a reader can open alone, because each
piece repeats the definitions it needs:

- the clocks and the clock maps;
- the track definitions;
- the run record.

A piece is cut when it reaches `PIECE_BYTES_DEFAULT` (256 MiB) or a chunk count. The figure shows a run with the shared
chain and one series track on a chain of its own.

```mermaid
flowchart TB
    R[Run directory] --> E[events/ chain]
    R --> S[track id/ chain]
    E --> E0[piece 00000000.wwt] --> E1[piece 00000001.wwt]
    S --> S0[piece 00000000.wwt]
    E0 --> C1[chunk: track A] --> C2[chunk: track B] --> C3[chunk: track A]
```

Which chain a track is written to depends on its kind and its rate:

- Every events track of a run shares the `events/` chain.
- A series track whose declared rate reaches `RunOptions::own_chain_bytes_per_s` (1 MiB/s by default), or that asks
  for it, gets a chain of its own.
- Every other series shares the events chain.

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

Next: [the store](store.md).
