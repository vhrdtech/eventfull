# eventfull_chart_api

The contract by which a module puts marks on scales, as wire_weaver types. The module says what it means; the app draws
it with its own axes, fonts, colours and theme. A module never sends a picture, a font, a colour, a link or a command.

- `Drawing`: a `Chart` with panes, axes and layers, or an `Overlay` of layers on a chart of the app.
- `Mark`: lines, points, bars, sticks, areas, bands, regions, rules, cells, contours, circles, outlines, arrows, names and
  boxes. Every place is a pair of numbers on the scales of its pane.
- `On`: what the axes under an overlay count. It must be equal to what the app offered as its `Ground`,
  also in the names of an axis (`names_key`).
- `Data`: where the numbers come from. A start and a step, a column that is sent, or a column of a table that the app
  offered and has already.
- `Look`: what marks mean (`Role::Warning`), dashes, a symbol, a width. Never a colour.
- `Layer::ids`, `Layer::card`, `Layer::click`: which thing a mark is, what its card says, and the one thing a click does.
- `Click`: shows a track, selects a row, filters a table or copies a value, each by its place in what the app `Offered`.
  The app gives each thing a key that it never gives to another. Setting a property of a device is refused unless a person
  allowed it, and always in an overlay.

## The call

- `Charts` is what a module's shape says: each chart with its settings, the tables it needs, and how many tracks and properties
  its clicks may name.
- `Request`: one chart with its tables, settings, tracks, properties, the panes under an overlay, and the size and zoom of the tile.
- `ChartModuleApi`: `begin`, `write` for each block of rows, `finish`, `take` for each message that comes out, and `cancel`. The
  first message is the drawing, the others are its blocks.
- `JobCheck` counts the turns on both sides: a message before all rows went in, or an end without a drawing, breaks the contract.
- `Keys` are the app's keys of what a request names. A module never sees them.

A call has 5 s (`CONTRACT`).

## How a drawing is taken

1. `Drawing::read` checks the structure on the bytes as they are, without memory of its own: every count, text, scale and
   place in a list, and that columns which belong together are as long.
2. A `Filler` takes the numbers in blocks of at most `BLOCK_BYTES_MAX`. Its memory grows only with what came, up to 8 bytes for
   each of `VALUES_MAX` numbers. Numbers with a start and a step take none.
3. `Filler::finish` looks at every number and gives a `Checked`. Only that is drawn, by `eventfull_chart_draw`.
4. `Checked::card` gives the lines of a card with what a click does. The click is checked again against what the app offers
   at that moment. Its thing is found by key: a thing that is gone is never replaced by the one in its place.

A refusal is a `Refused`: the place (`mark 7 in layer 2 of pane 1`) and the reason. It never repeats a text of the module.
A module runs the same checks over its own bytes before it sends them.

## What a number may be

- A value may be NaN where nothing was recorded: heights, the second number of a line, cells, shades, numbers on a card.
- A place may not: the first number of a line, edges, radii, corners, arrows. Nothing is infinite or past `VALUE_MAX`.
- A number of a column closer to 0 than `VALUE_MIN` is 0. In the drawing itself it is refused.
- Edges rise, errors and radii are not below 0, folded stretches and gaps are in order and apart.

## Limits

Every limit is a constant in `limits.rs`.

- Marks, circles and lines of equal value share one budget: half of one leaves half of the others.
- A number written into a cell counts as a text, and a shaded point counts as a mark.
- Series that go back and forth along x have a limit of their own.
- A pane has one scale of colours.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types, the
`Filler` and `Checked`.
