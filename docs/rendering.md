# Placing lanes and rendering

The timeline turns the store's catalogue into lanes and draws each lane from a bounded amount of data. This page
explains the lane order, the reads of each lane, the bin cache, the widget and the GPU. It is the last page of
[How eventfull works](how-it-works.md).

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
A layer is refused, and keeps a lane of its own, when it is:

- hidden;
- on another lane group;
- already in an overlay;
- past the layer limit;
- of a third value type (an overlay holds at most two value scales).

## Cost follows the pixels

Every lane reads a bounded amount per frame, however long the track is. The bound is a number of items, nodes or
segments per point of the lane's length. When a read would exceed it, the lane says where it stopped.

An **events lane** asks the store for **segments**: an item alone, or a run of items too close together to tell
apart, with its count, flags and extent. The cut depends on the items and the zoom only, never on where the window
starts, so panning never changes what a group shows. Zooming in cuts segments finer and zooming out joins them. The
lane then draws in four passes:

- It merges neighbours under 3 points apart.
- It draws an instant as a diamond that never disappears.
- It gives errors a pass of their own on top.
- It places labels by fitting the longest text.

A **series lane** reads the summary level whose nodes hold at most a point's worth of samples. It folds the nodes into
columns one point wide: a min-max envelope with a mean line, which a host leaves out for sound. Where even the finest
nodes are wider than a point and the samples are too many to read, the columns are as wide as those nodes. Zoomed in
far enough, it reads the samples and draws a line with a dot per sample. A gap or restart cuts the line, and a change of the track's scale is marked where it
happens.

## The view cache of bins

Reading the store for every frame of a zoomed-out 10 million item track would still be wasteful. The widget therefore
keeps a `BinCache` per track. A bin counts the items that start in a stretch of time and holds their flags OR, first
and last start, latest end and ordinals. Bins sit on a global grid of the view's clock, with widths that double per
level, so panning reuses bins and tiles never have a seam. A frame takes the level whose bins are 2 to 4 per point.

A tile of bins is built once, when a frame first needs it, from the best source at hand:

- the nearest finer cached level, so zooming out costs no read;
- else the store's items, walked where a bin holds few of them;
- else the stored item tree, where a bin holds many: a bisection finds each bin's end, and the tree summarises it.

A bin is always exact. Tiles unused for a timeout (10 seconds by default) are dropped, and at most 4096 are kept, so
memory follows the screen.

## The widget

`eventfull_timeline::widget::Timeline` is the egui widget over a store. Each frame reads the store, lays the lanes
out and draws them, on the UI thread: what a frame draws is the store as of that frame.

```mermaid
sequenceDiagram
    participant S as Store
    participant U as UI thread, one frame
    S-->>U: subscription: something changed, repaint
    U->>S: segments, summaries, bins
    U->>U: lay out the draw list
    U->>U: draw the list
```

The frame does the reading and the layout:

1. The widget follows the store through a subscription and keeps the catalogue; a change asks for a repaint.
2. A frame lays out the visible lanes with `eventfull_view` into the **draw list** and draws it. A frame whose
   request and store are unchanged keeps its list. A warm pan's layout allocates nothing.
   Lanes new to the list or at a new scale first get their bins built, a lane a thread of a pool, joined before
   the layout: the lanes are laid out in order on the UI thread, so the list does not depend on the threads.
3. Lanes are rebuilt only when the catalogue's version or the layout changes, never because new items arrived.
4. Bin building has a budget (`BIN_BUILD_COST_PER_LIST`, 200 000 items walked): each lane built on the pool may
   spend it, and the list what they left of one. A lane
   whose bins are not built yet draws the store's segments, and the next frame continues.

The person steers the view with the pointer:

| Input | Effect |
|---|---|
| Primary drag | Pans |
| Right drag | Zooms |
| Double click | Fits the run |
| Hover over a mark | Lists its first 16 items in a tooltip |

A decoder chosen per item type (`Timeline::set_decoders`) supplies labels, a lone item's colour category and the
tooltip lines. A series of a run still being written is read from the files as far as they hold it and followed in
place at each change.

The widget was measured against large stores (`eventfull_benchmarks widget`):

| Scene | UI side of a pan frame |
|---|---|
| One track of 10 million events | under 0.3 ms |
| 100 tracks of 100 000 events each | under 6 ms |

Both are well inside a 16.7 ms frame. The first draw list of a very long series is slower; FEATURES.md records the
current numbers.

### Where a lane's layers come from

A project can show runs of other projects (CORE-160), and a newer put can hide an older layer. The lane head says so
(TL-204) with a badge before the gear: the projects the layers' data lies in, how many layers are hidden, how many
are missing.

| Tone | When |
|---|---|
| Red | a layer's project, or one on the way to it, was not found |
| Amber | a layer is hidden by a newer put |
| Neutral | a layer lies in another project |

The badge draws the longest text that fits: the names in full, the names folded into a count ("2 projects"), the one
fact that matters most, then its icon alone. Where the name's line has too little room and the lane is tall enough,
it takes a line of its own. Its tooltip always holds the full text.

A click opens the lane's layers, top first, hidden ones included (`Store::stack`). Each row names its project, its
state and whether it shows at all times or over a span; each project opens alone, read only
(`TimelineResponse::opened`, from `Store::referenced`), and the host shows it as a timeline of its own. A project
that cannot open shows its button disabled with the reason beside it. Below the rows, every project referenced is
folded. The host names projects with `Timeline::set_project_names`; otherwise each takes its file's name.

## Lane bodies on the GPU

The widget does not paint lane bodies with egui. It hands each visible lane body to a `SurfaceProvider`, and
`eventfull_gpu::GpuLanes` draws all of them in one paint callback on wgpu:

- An event lane's glyphs become instanced rectangles, segments, diamonds, hatches and gradients.
- A series lane's envelopes become range columns, and its traces and dashed lines become segments. Columns are mapped to
  points on the CPU, so a log axis draws as a linear one does.
- Antialiasing is done in the shader.

Texts (labels, counts, cut marks) stay with egui's painter and are drawn after the bodies. `GpuLanes::new` needs
eframe's wgpu renderer and refuses with `NoWgpu` under glow. A warm frame allocates nothing in the provider. Image
snapshot tests render on a CPU rasteriser (llvmpipe), so they give the same pixels on every machine.
