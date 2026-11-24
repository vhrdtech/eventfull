# How eventfull works

This page explains how eventfull stores timestamped data and how it draws that data as a timeline. It covers four
things in the order data travels: the time model, the files a run is written to, the store that reads them, and the
widget that renders them. It describes what is built. Planned work is in [FEATURES.md](../FEATURES.md).

## What eventfull holds

eventfull records streams of timestamped data. A **track** is one stream. There are two kinds:

- An **events track** holds items with a start time, an optional end time, optional flags and a payload. An item whose
  end equals its start is an instant. A packet, a log line, a frame boundary or a task that ran for a while is an item.
- A **series track** holds samples taken at a fixed rate, such as the current of a motor at 48 kHz. A sample has no
  time of its own: its time follows from its index.

A **run** is everything one producer wrote in one go: a capture, a test session, an import. A run is immutable once it
is finished. A new attempt is a new run, never an edit of an old one. Several runs can hold the same track, and the
store decides which one a reader sees (see [Which run a reader sees](#which-run-a-reader-sees)).

A track is named by an identity, not by a number handed out at run time: a schema root, a name path and optional
dimensions such as a device serial. The 64-bit hash of the identity is the `TrackId`. The same signal in two runs has
the same `TrackId`, which is how a timeline lines runs up.

Items and samples live on disk in [ww_tape](https://github.com/vhrdtech/ww_tape) files. ww_tape owns every byte of
those files. eventfull only maps its own model onto ww_tape's records, and never reads a byte layout itself.

| Crate | What it is |
|---|---|
| `eventfull_core` | The contract: track identity, run records, the `Project` trait and its entries, as wire_weaver types. No I/O. |
| `eventfull_time` | Clocks, ticks, periods, clock maps, epochs. |
| `eventfull_store` | Runs on disk: writers, readers, the store with its pointers and journal. |
| `eventfull_view` | The view model without egui: axis, lane list, layouts of event and series lanes. |
| `eventfull_timeline` | The egui widget over a store and the painters of the texts. |
| `eventfull_gpu` | The lane bodies drawn on the GPU. |

## The time model

Time in eventfull is exact. Every conversion either gives the exact answer or names the rounding it applied.

### Clocks and ticks

A **clock** has a stable key, an origin and an exact rate. The origin says what tick 0 is, as a name and never as a
number: a device boot, the Unix epoch, the start of a media file, the start of the run, or a free-running counter.
The rate is an exact fraction in ticks per second, so 48 000, 60 000/1001 and 125 000 000 are all exact.

Times are `i64` ticks of a clock. The type system keeps points and amounts apart:

- `Tick` is a point on a clock, `Ticks` an amount of ticks, `At` a point together with its clock.
- `TickSpan` is a half-open span `[start, end)` on one clock. An instant is a span with `start == end`.
- Points on different clocks never mix. Converting between them needs a clock map.

A device that restarts is a new clock: the counter is the same, the epoch is new. Each track names the clock its items
are timed on, and one run can hold tracks on many clocks.

### Series timing

A series stores no time per sample. It stores a start tick and a `Period`: the exact number of ticks per sample. On a
1 ns clock, 48 kHz is a period of 62500/3 ticks, which is exact. The tick of sample *i* is `start + i * period`, and it
is rounded to a whole tick only when a caller names a `Rounding`. A gap or a restart starts a new stretch with its own
start tick and first index.

### Clock maps

A `ClockMap` relates the ticks of clock A to those of clock B. It is a list of segments. Each segment covers a
half-open range of A and says `b = b0 + (a - a0) * slope`, with an exact fraction as the slope and an error bound.

- Segments are strictly increasing. A backward step of a clock is a gap or a new clock, never a decreasing segment.
- A tick in a gap is unmapped, and a conversion says so instead of guessing.
- A map inverts exactly and composes along a path (A to B to C). A slope that no longer fits is refused or refitted
  within the error bound, never rounded silently.
- A query span converts outward (start rounded down, end rounded up), so a query on another clock never misses an item.

Maps are data. A timeshift never rewrites items: it is a map segment with slope 1.

### Long captures

An `i64` of 1 ns ticks covers 292 years, but a capture at a finer tick runs out sooner. An `EpochChain` joins several
clocks of one counter by exact offsets, and a `WideTick` reads them as one `i128` coordinate.

### The view's coordinate

Drawing needs floating point, and a plain `f64` second count loses precision an hour into a picosecond-scale zoom.
A view therefore keeps an `AxisAnchor`: a tick on its reference clock. Positions are `f64` seconds from that anchor.
The view moves the anchor to the visible window when the offset grows past 10⁶ times the visible span
(`ANCHOR_DISTANCE_SPANS_MAX`). One `Affine` per map segment turns a track's ticks into the view's seconds.

Items stay raw ticks of their own clock. A frame converts the query range once and draws through the affine. Exact
arithmetic is for queries, ids and anchors, never for every pixel.

## Files

### A run is a directory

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

A **chain** is a sequence of numbered **pieces**. A piece is one `.wwt` file that a reader can open alone, because each
piece repeats the definitions it needs (clocks, maps, track definitions, the run record). A piece is cut when it
reaches `PIECE_BYTES_DEFAULT` (256 MiB) or a chunk count.

All events tracks of a run share the `events/` chain. A series track whose declared rate reaches
`RunOptions::own_chain_bytes_per_s` (1 MiB/s by default), or that asks for it, gets a chain of its own. Other series share the events chain.

### Chunks

Items are written in **chunks**. A chunk holds up to 4096 items of one track (`CHUNK_ITEMS_MAX`), or fewer once its
payload reaches 1 MiB (`CHUNK_BYTES_DEFAULT`). Each chunk is one block with its own checksum. Blocks of different
tracks interleave in write order, and a reader fetches one track's chunks alone through the piece's index.

An events chunk stores its columns separately: starts, optional ends, optional flags, payload lengths and payloads.
A series chunk stores one column per channel, so a single channel decodes alone, and its head carries its time grid.

### The time codec

Event starts are the bulk of the data, so they get a compact encoding. A chunk stores its starts in one of two modes:

- **Implicit**: every gap between starts is equal, so a first tick and a period describe the whole chunk. A perfectly
  periodic track costs almost nothing.
- **Linear frame of reference**: items are cut into groups of 128. Each group stores a line (a first tick and a slope)
  and, per item, only a small residual from that line, packed to the bits the group's widest residual needs. The
  encoder keeps the slope only when it narrows the residuals. A track with a 1 ms period and a little jitter stores
  only the bits of the jitter, not those of the period, and data without a trend loses nothing.

Ends are stored as durations above each group's shortest, and the group's shortest plus its widest bound the longest
item, which an overlap query uses to stop scanning backward. Flags are packed per group, and each group also records
the OR of its flags. The decoder is integer only and deterministic: the same items always give the same bytes.

A search finds an item by bisecting the chunk directory, then the group first ticks, then inside the group. An item by
ordinal is one lookup, so anchors and links that name an ordinal stay cheap. The exact layouts are in ww_tape's book.

### Summaries

A reader that draws a zoomed-out track must not touch every item. The writer therefore also writes **summary nodes**,
a tree over item numbers rather than over time, so a sparse track has no empty nodes:

- For events, a level-0 node covers 2048 items and each level above covers 16 nodes of the level below. A node holds
  its first and last start, the OR of its flags and, for spans, its latest end. The count is implicit.
- For a series, a level-0 node covers a power of two of samples that the track picks, with the statistics the track
  declares (minimum, maximum, sum). Each level above covers 16 nodes below.

### Order, late items and recovery

An events track may receive items out of order. Each item goes into the track's open chunk at the place its start
gives. An item becomes final once the track holds 64 later items (the reorder window, `REORDER_WINDOW_DEFAULT`), and the
oldest final items are sealed into a chunk. An item that starts before the newest final item is **late**. It goes to the
run's **backfill run**, a second run made when the first late item arrives and shown inside its parent. So a sealed
chunk never changes, and the run's own tracks stay strictly ordered. A reader merges the two. `Store::straighten`
rewrites a run and its backfill run as one ordered run on request.

A crash costs little. A reader finds a piece by its tail, or from its newest checkpoint, or by scanning, and trusts
only blocks whose checksum holds. `RunWriter::recover` reopens a run whose writer stopped and seals what its live log
still holds. `ReadMode::Salvage` reads past damage and marks items that may be wrong. Damage never fails an open.

## The store

`Store` ties runs together. It has a **run root**, which can be deleted and rebuilt, and a **user root** for what people
make, which can live in a git repository.

### Writing and live reads

`Store::begin_run` returns a writer. Each track is written through its own handle (`EventsWriter`, `SeriesWriter`)
on its own thread. A handle takes the shared chain's lock only for the moment it writes a sealed chunk.

A reader in the same process takes a **snapshot** of a live run. It copies the list of sealed chunks and the open
chunk, and waits at most for a track's short open-chunk lock. It never waits for a seal to be written. A reader in
another process follows the run's files (`RunFollower`, `StoreOptions::follow`) and sees an item once its chunk is
sealed.

Changes raise a hub with one flag per subscriber. A `Subscription` compares versions when it looks, so nothing queues
up when nobody looks. `eventfull_async` turns the same flags into futures and streams on any executor.

### Which run a reader sees

A **current pointer** names, per track identity, an ordered list of layers. Each layer is a run and an optional range.
The newest layer that reaches a tick owns it, so a rerun of one range is a layer over the old run. `Store::timeline`
merges the layers on read. `Timeline::coverage` says which run owns each sub-range. A layer whose data is missing
still owns its range, so a hole shows as a hole and does not fall back to older data.

### The journal and deleting runs

Each store session appends to its own journal file: runs started and finished, pointers set, runs deleted and
collected. The journals of all sessions merge by a Lamport stamp, so the result does not depend on the order the files
are read in. Several processes can open one run root, each writing its own runs and journal.

Deleting is two steps. `Store::delete` marks a run. `Store::gc` removes the files of marked runs that no pointer, no
hold and no input of a kept run still names. gc needs the store lock exclusively, so it refuses while another process
has the root open. A run held by a reader is never collected.

### The catalogue

The `Catalogue` answers "which tracks does a view show, and what are they?". It returns one `TrackFacts` per track
identity: label, path, dimensions, clock, kind, relations and a producer's hints. The facts come from the newest layer
whose run defines the track. A track of a run being written appears before any pointer names it. The catalogue's
version moves only on a structural change (a run seen or gone, a pointer change, a new track), so item changes cost
nothing and a view rebuilds its lanes on the version alone.

## Placing lanes

`eventfull_view::lanes` turns the catalogue and a saved layout into an ordered list of lanes. The order is fixed by
these rules, strongest first, and never by hash map order:

1. The person's layout: pinned lanes, hidden lanes, groups the person made.
2. The producer's hints: a track may ask to sit beside or over another, be hidden, or take a size class.
3. Relations: a child track nests in its parent's lane, and a derived track hangs under its source.
4. The readable path of the track identity.
5. The `TrackId`.

Tracks whose clock has a map to the view's reference clock share the main axis. Any other clock gets a lane group of
its own, laid out on its own axis so no time is invented between unrelated clocks.

An **overlay lane** draws layers of other tracks over its host track, for example an event track as bands over a series.
A layer is refused, and keeps a lane of its own, when it is hidden, on another lane group, already in an overlay, past
the layer limit or of a third value type (an overlay holds at most two value scales).

## Rendering

### Cost follows the pixels

Every lane reads a bounded amount per frame, however long the track is. The bound is a number of items, nodes or
segments per point of the lane's length. When a read would exceed it, the lane says where it stopped.

An **events lane** asks the store for **segments**: an item alone, or a run of items too close together to tell
apart, with its count, flags and extent. The cut depends on the items and the zoom only, never on where the window
starts, so panning never changes what a group shows. Zooming in cuts segments finer and zooming out joins them. The
lane merges neighbours under 3 points apart, draws an instant as a diamond that never disappears, gives errors a pass of
their own on top, and places labels by fitting the longest text.

A **series lane** reads the summary level whose nodes hold at most a point's worth of samples, and folds the nodes into
columns one point wide: a min-max envelope with a mean line. Zoomed in far enough it reads the samples and draws a line
with a dot per sample. A gap or restart cuts the line, and a change of the track's scale is marked where it happens.

### The view cache of bins

Reading the store for every frame of a zoomed-out 10 million item track would still be wasteful. The widget therefore
keeps a `BinCache` per track. A bin counts the items that start in a stretch of time and holds their flags OR, first
and last start, latest end and ordinals. Bins sit on a global grid of the view's clock, with widths that double per
level, so panning reuses bins and tiles never have a seam. A frame takes the level whose bins are 2 to 4 per point.

A tile of bins is built once, when a frame first needs it, from the best source at hand: the nearest finer cached level
(zooming out costs no read), else the store. Where a bin holds few items the store's items are walked. Where it holds
many, each bin's end is found by a bisection and summarised from the stored item tree. A bin is always exact. Tiles
unused for a timeout (10 seconds by default) are dropped, and at most 4096 are kept, so memory follows the screen.

### The widget

`eventfull_timeline::widget::Timeline` is the egui widget over a store. A frame never reads the store itself:

1. A **worker thread** follows the store through a subscription and keeps the catalogue.
2. It lays out the visible lanes with `eventfull_view` into a **draw list**. Two lists take turns: the UI thread
   draws the last finished one while the worker fills the other. A warm pan allocates nothing on the worker.
3. Lanes are rebuilt only when the catalogue's version or the layout changes, never because new items arrived.
4. The first frame's bin building has a budget per list (`BIN_BUILD_COST_PER_LIST`, 200 000 items walked). A lane
   whose bins are not built yet draws the store's segments, and the next list continues.

Input is a primary drag to pan, a right drag to zoom and a double click to fit the run. Hovering a mark lists its first
16 items in a tooltip, read on the worker. A decoder chosen per item type (`Timeline::set_decoders`) supplies labels,
a lone item's colour category and the tooltip lines. A series of a run still being written is read from the files as
far as they hold it and followed in place at each change.

The widget measured against large stores (`eventfull_benchmarks widget`): a pan frame of a 10 million event track
takes under 0.3 ms on the UI side, and 100 tracks of 100 000 events each under 6 ms, well inside a 16.7 ms frame. The
first draw list of a very long series is slower; FEATURES.md records the current numbers.

### Lane bodies on the GPU

The widget does not paint lane bodies with egui. It hands each visible lane body to a `SurfaceProvider`, and
`eventfull_gpu::GpuLanes` draws all of them in one paint callback on wgpu:

- An event lane's glyphs become instanced rectangles, segments, diamonds, hatches and gradients.
- A series lane's envelopes become range columns, and its traces and dashed lines become segments. Columns are mapped to
  points on the CPU, so a log axis draws as a linear one does.
- Antialiasing is done in the shader.

Texts (labels, counts, cut marks) stay with egui's painter and are drawn after the bodies. `GpuLanes::new` needs
eframe's wgpu renderer and refuses with `NoWgpu` under glow. A warm frame allocates nothing in the provider. Image
snapshot tests render on a CPU rasteriser (llvmpipe), so they give the same pixels on every machine.

## Where to read more

- [FEATURES.md](../FEATURES.md) lists every feature, bug and plan with its status.
- [CHANGELOG.md](../CHANGELOG.md) records each change.
- Each crate's `README.md` and module documentation give the details of its part.
- ww_tape's book documents the file format, the codecs and the summary tree.
