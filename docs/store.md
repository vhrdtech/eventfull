# The store

`Store` ties runs together. This page explains how runs are written and read live, which run a reader sees, and how
runs are deleted. It is the third page of [How eventfull works](how-it-works.md).

A store has two roots:

- a **run root**, which can be deleted and rebuilt;
- a **user root** for what people make, which can live in a git repository.

## Writing and live reads

`Store::begin_run` returns a writer. Each track is written through its own handle (`EventsWriter`, `SeriesWriter`)
on its own thread. A handle takes the shared chain's lock only for the moment it writes a sealed chunk.

A reader sees a live run in one of two ways:

- A reader in the same process takes a **snapshot**. It copies the list of sealed chunks and the open chunk, and waits
  at most for a track's short open-chunk lock. It never waits for a seal to be written.
- A reader in another process follows the run's files (`RunFollower`, `StoreOptions::follow`). It sees an item once
  its chunk is sealed.

Changes raise a hub with one flag per subscriber. A `Subscription` compares versions when it looks, so nothing queues
up when nobody looks. `eventfull_async` turns the same flags into futures and streams on any executor.

## Which run a reader sees

A **current pointer** names, per track identity, an ordered list of layers. Each layer is a run and an optional range.
The newest layer that reaches a tick owns it, so a rerun of one range is a layer over the old run.

The figure shows a track with a first run and a rerun of its middle. The reader sees the first run, then the rerun,
then the first run again.

```mermaid
flowchart TB
    subgraph Pointer[Current pointer of one track]
        L2[Layer 2: rerun, ticks 400..600]
        L1[Layer 1: first run, whole range]
    end
    L2 -->|owns 400..600| V[What a reader sees]
    L1 -->|owns the rest| V
```

`Store::timeline` merges the layers on read, and `Timeline::coverage` says which run owns each sub-range. A layer
whose data is missing still owns its range. A hole therefore shows as a hole and does not fall back to older data.

## The journal

Each store session appends to its own journal file. It records:

- runs started and finished;
- pointers set;
- runs deleted and collected.

The journals of all sessions merge by a Lamport stamp, so the result does not depend on the order the files are read
in. Several processes can open one run root, each writing its own runs and journal.

## Deleting runs

Deleting takes two steps:

1. `Store::delete` marks a run.
2. `Store::gc` removes the files of marked runs that no pointer, no hold and no input of a kept run still names.

gc needs the store lock exclusively, so it refuses while another process has the root open. A run held by a reader is
never collected.

## The catalogue

The `Catalogue` answers "which tracks does a view show, and what are they?". It returns one `TrackFacts` per track
identity:

- label, path and dimensions;
- clock and kind;
- relations and a producer's hints.

The facts come from the newest layer whose run defines the track. A track of a run being written appears before any
pointer names it. The catalogue's version moves only on a structural change: a run seen or gone, a pointer change, a
new track. Item changes therefore cost nothing, and a view rebuilds its lanes on the version alone.

Next: [placing lanes and rendering](rendering.md).
