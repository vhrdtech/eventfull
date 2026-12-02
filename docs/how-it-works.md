# How eventfull works

This page explains how eventfull stores timestamped data and how it draws that data as a timeline. It describes what
is built. Planned work is in [FEATURES.md](../FEATURES.md).

The details follow the order in which data travels, one page each:

1. [The time model](time.md): clocks, ticks, series timing, clock maps and the view's coordinate.
2. [The files of a project](files.md): the project file, chains, chunks, the time codec, summaries and recovery.
3. [The store](store.md): writing, live reads, which run a reader sees, entries, deleting and the catalogue.
4. [Placing lanes and rendering](rendering.md): the lane order, reads bounded by pixels, the bin cache, the widget and
   the GPU.

## What eventfull holds

eventfull records streams of timestamped data. A **track** is one stream. There are two kinds:

- An **events track** holds items with a start time, an optional end time, optional flags and a payload. An item whose
  end equals its start is an instant. A packet, a log line, a frame boundary or a task that ran for a while is an item.
- A **series track** holds samples taken at a fixed rate, such as the current of a motor at 48 kHz. A sample has no
  time of its own: its time follows from its index.

A **run** is everything one producer wrote in one go: a capture, a test session, an import. A run is immutable once it
is finished. A new attempt is a new run, never an edit of an old one. Several runs can hold the same track, and the
store decides which one a reader sees (see [Which run a reader sees](store.md#which-run-a-reader-sees)).

A track is named by an identity, not by a number handed out at run time. The identity is a schema root, a name path and
optional dimensions such as a device serial. The 64-bit hash of the identity is the `TrackId`. The same signal in two
runs has the same `TrackId`, which is how a timeline lines runs up.

Items and samples live on disk in [ww_tape](https://github.com/vhrdtech/ww_tape) files. ww_tape owns every byte of
those files. eventfull only maps its own model onto ww_tape's records, and never reads a byte layout itself.

## From a producer to the screen

The figure shows the path of an item. A producer writes it through a run writer into the run's files. The store
reads those files, the view model lays out the visible part, and the widget draws it.

```mermaid
flowchart LR
    P[Producer] -->|EventsWriter, SeriesWriter| W[RunWriter]
    W --> F[(Project file and<br/>stream files:<br/>ww_tape chains)]
    F --> S[Store:<br/>puts, entries, catalogue]
    S --> V[eventfull_view:<br/>axis, lanes, layouts]
    V --> T[eventfull_timeline:<br/>widget, texts]
    T --> G[eventfull_gpu:<br/>lane bodies]
```

Each step is a crate of its own:

| Crate | What it is |
|---|---|
| `eventfull_core` | The contract: track identity, run records, the `Project` trait and its entries, as wire_weaver types. No I/O. |
| `eventfull_time` | Clocks, ticks, periods, clock maps, epochs. |
| `eventfull_store` | Runs on disk: writers, readers, the store with its puts and entries. |
| `eventfull_view` | The view model without egui: axis, lane list, layouts of event and series lanes. |
| `eventfull_timeline` | The egui widget over a store and the painters of the texts. |
| `eventfull_gpu` | The lane bodies drawn on the GPU. |

## Where to read more

- [FEATURES.md](../FEATURES.md) lists every feature, bug and plan with its status.
- [CHANGELOG.md](../CHANGELOG.md) records each change.
- Each crate's `README.md` and module documentation give the details of its part.
- ww_tape's book documents the file format, the codecs and the summary tree.
