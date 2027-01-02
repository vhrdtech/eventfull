# The store

`Store` ties runs together. This page explains how runs are written and read live, which run a reader sees, and how
runs are deleted. It is the third page of [How eventfull works](how-it-works.md).

A store is an open project file (see [The files of a project](files.md)). Every run, put and hide in it is an entry of
that file, so the project file is the whole record of what the store holds.

## Writing and live reads

`Store::begin_run` returns a writer. Each track is written through its own handle (`EventsWriter`, `SeriesWriter`)
on its own thread. A handle sends a sealed chunk to the project's one writer queue, or writes it to its own stream file.

A reader sees a live run in one of two ways:

- A reader in the same process takes a **snapshot**. It copies the list of sealed chunks and the open chunk, and waits
  at most for a track's short open-chunk lock. It never waits for a seal to be written.
- A reader in another process opens the project file to read (`Store::open_read`, `Follow`) and follows it as it grows. It sees an item once
  its chunk is sealed.

Changes raise a hub with one flag per subscriber. A `Subscription` compares versions when it looks, so nothing queues
up when nobody looks. `eventfull_async` turns the same flags into futures and streams on any executor.

## Which run a reader sees

A **put** shows a run over tracks, whole or over a range. The puts of a track give it an ordered list of layers (`Store::layers`). A **layer** names, per track identity, an ordered list of layers. Each layer is a run and an optional range.
The newest layer that reaches a tick owns it, so a rerun of one range is a layer over the old run.

The figure shows a track with a first run and a rerun of its middle. The reader sees the first run, then the rerun,
then the first run again.

```mermaid
flowchart TB
    subgraph Pointer[Layers of one track]
        L2[Layer 2: rerun, ticks 400..600]
        L1[Layer 1: first run, whole range]
    end
    L2 -->|owns 400..600| V[What a reader sees]
    L1 -->|owns the rest| V
```

`Store::timeline` merges the layers on read, and `Timeline::coverage` says which run owns each sub-range. A layer
whose data is missing still owns its range. A hole therefore shows as a hole and does not fall back to older data.

## Items of several lanes

`Store::lane_items` gives a `LaneItems`, which answers one question for the items of many lanes over a list of ranges. The
answer is of one version of the project and holds what the timeline of that moment gives, holes included. Ranges name their
clock, and one question may have ranges on several: each lane is read over those of its own clock.

Each lane's answer ends with a stamp. An application keeps the items with their stamps, and names the stamps when it asks
again. A lane whose stamp still stands is answered `LaneEnd::Same`, and no chunk of it is read. Stamps compare only between
answers of the same `LaneItems`.

```rust,ignore
let lanes = store.lane_items(LaneItemsLimits::default());
let mut page = lanes.ask(&ask, now)?;
loop {
    take(&page.parts);
    let Some(next) = page.next else { break };
    page = lanes.page(&next, now)?;
}
```

All pages of an answer are of its version, also when runs are written or put between them. The version is held for a limited
time. A page asked for later is refused as `ItemsRefused::VersionGone`, and the question is asked anew.

## Entries

Each call on the project is an entry on the project's track, or on a run's facts track. It records:

- runs begun, closed and reopened;
- puts and withdrawals;
- runs hidden and shown again;
- undo and redo.

An open reads the entries back in file order and rebuilds the model. A second process that reads the file follows the
same entries, so it sees the same runs and layers.

A cut leaves undo and redo as they were in a project in one file, and in memory where no piece was ever dropped and all are
kept. In a folder of pieces, or in memory with old pieces dropped, no entry before a cut is undone until the next open.
`Store::end_undo` ends undo on purpose, so that a compact can free what only an undo needed.

## Deleting runs

Deleting takes two steps:

1. `Store::delete_run` hides a run. Its puts no longer show, and its bytes stay in the project file. `Store::restore_run` shows it again.
2. `Store::compact` removes the bytes of every hidden run from the project file and deletes their stream files.

A compact is refused while a run is written or a reader holds a hidden run. After a compact, `restore_run` refuses the
run. Its entries stay. A store in memory is compacted once it spilled to a file.

## The catalogue

The `Catalogue` answers "which tracks does a view show, and what are they?". It returns one `TrackFacts` per track
identity:

- label, path and dimensions;
- clock and kind;
- relations and a producer's hints.

The facts come from the newest layer whose run defines the track. A track of a run being written appears before any
pointer names it. The catalogue's version moves only on a structural change: a run seen or gone, a put or withdrawal, a
new track. Item changes therefore cost nothing, and a view rebuilds its lanes on the version alone.

Next: [placing lanes and rendering](rendering.md).
