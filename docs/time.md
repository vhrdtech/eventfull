# The time model

Time in eventfull is exact. Every conversion either gives the exact answer or names the rounding it applied. This page
is the first of [How eventfull works](how-it-works.md).

## Clocks and ticks

A **clock** has three parts:

- A stable key that tracks and maps refer to.
- An origin that says what tick 0 is, as a name and never as a number: a device boot, the Unix epoch, the start of a
  media file, the start of the run, or a free-running counter.
- An exact rate, a fraction in ticks per second, so 48 000, 60 000/1001 and 125 000 000 are all exact.

Times are `i64` ticks of a clock. The type system keeps points and amounts apart:

- `Tick` is a point on a clock, `Ticks` an amount of ticks, `At` a point together with its clock.
- `TickSpan` is a half-open span `[start, end)` on one clock. An instant is a span with `start == end`.
- Points on different clocks never mix. Converting between them needs a clock map.

A device that restarts is a new clock: the counter is the same, the epoch is new. Each track names the clock its items
are timed on, and one run can hold tracks on many clocks.

## Series timing

A series stores no time per sample. It stores a start tick and a `Period`: the exact number of ticks per sample. On a
1 ns clock, 48 kHz is a period of 62500/3 ticks, which is exact. The tick of sample *i* follows from the two:

```text
tick(i) = start + i * period
```

The result is rounded to a whole tick only when a caller names a `Rounding`. A gap or a restart starts a new stretch
with its own start tick and first index.

## Clock maps

A `ClockMap` relates the ticks of clock A to those of clock B. It is a list of segments. Each segment covers a
half-open range of A and says `b = b0 + (a - a0) * slope`, with an exact fraction as the slope and an error bound.

The figure shows a device clock mapped onto the host clock, and the host clock onto the view's reference clock. A tick
of the device converts along that path, one segment per step.

```mermaid
flowchart LR
    D[Device clock<br/>boot, 125 MHz] -->|segment: b0, a0, slope| H[Host clock<br/>Unix epoch, 1 ns]
    H -->|segment: slope 1| R[View's reference clock]
    D -. composed map .-> R
```

The rules of a map keep every conversion honest:

- Segments are strictly increasing. A backward step of a clock is a gap or a new clock, never a decreasing segment.
- A tick in a gap is unmapped, and a conversion says so instead of guessing.
- A map inverts exactly and composes along a path (A to B to C). A slope that no longer fits is refused or refitted
  within the error bound, never rounded silently.
- A query span converts outward (start rounded down, end rounded up), so a query on another clock never misses an item.

Maps are data. A timeshift never rewrites items: it is a map segment with slope 1.

## Long captures

An `i64` of 1 ns ticks covers 292 years, but a capture at a finer tick runs out sooner. An `EpochChain` joins several
clocks of one counter by exact offsets, and a `WideTick` reads them as one `i128` coordinate.

## The view's coordinate

Drawing needs floating point, and a plain `f64` second count loses precision an hour into a picosecond-scale zoom. A
view therefore draws in three steps:

1. It keeps an `AxisAnchor`: a tick on its reference clock. Positions are `f64` seconds from that anchor.
2. It moves the anchor to the visible window when the offset grows past 10⁶ times the visible span
   (`ANCHOR_DISTANCE_SPANS_MAX`).
3. One `Affine` per map segment turns a track's ticks into the view's seconds.

Items stay raw ticks of their own clock. A frame converts the query range once and draws through the affine. Exact
arithmetic is for queries, ids and anchors, never for every pixel.

Next: [the files of a project](files.md).
