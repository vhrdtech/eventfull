# eventfull_time

The time types of eventfull, on [exact_units](https://github.com/romixlab/exact_units):

- `Clock`: a stable key and an origin (free, boot, Unix epoch, media start, run start, next epoch). It has an exact rate in tick/s and an exact resolution in seconds.
- `Tick`, `Ticks`, `At`, `TickSpan`: `i64` points and amounts on one clock, half-open spans; points on different clocks never mix.
- `Moment`, `ExactTicks`: an exact point between two ticks (a tick and a fraction) and the exact difference of two. They convert through clock maps both ways, and a conversion tells where it had to round.
- `Period`, `SeriesTiming`: exact ticks per sample, so 48 kHz on a 1 ns clock and 60000/1001 fps stay exact. A position is rounded only by a named `Rounding`.
- `ClockMap`, `MapSegment`, `MapPath`: strictly increasing piecewise linear maps with `Ratio64` slopes and an error bound per segment.
  - They invert exactly and convert query spans outward, so a query never misses an item.
  - They compose: a slope past `u64` is refused or refitted into the error bound, never rounded silently.
  - A backward clock step is a gap or a new clock, not a decreasing segment.
- `EpochChain`, `WideTick`: clocks of one counter joined by exact offsets, read as one `i128` coordinate, for captures longer than an `i64` covers at their tick.
- `AxisAnchor`, `Affine`: a view's f64 seconds from an anchor tick, rebased near the visible window, and one affine per map segment for drawing.

The fields of clocks and map segments are those of ww_tape v2's `ClockDef` and `MapSegment`, one to one.

`no_std` with `alloc`; builds for `wasm32-unknown-unknown`.
