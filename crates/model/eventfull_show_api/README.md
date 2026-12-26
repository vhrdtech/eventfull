# eventfull_show_api

The contract for showing the items of a track, as wire_weaver types: a batch of items with their type goes in, what a lane
and its cards show of each comes out. The same contract serves a decoder built into the app, a script, and a module that is
a program of its own.

- `ShowModuleApi`: `describe` gives the bundle that defines the items' types, `show` takes a `Batch`, `summary` a `GroupBatch`.
- `ShownItem`: a label, a shorter one, a colour by its name, how bad the item is, its row in the lane, its value with a unit,
  and the rows of its card.
- `Summary`: the rows that a group's card shows of its items together.
- `ShownBatchOwned::cleaned` and `SummaryOwned::cleaned`: every answer goes through them. Counts are checked, texts are cut
  and lose the characters that mislead.
- `Colour`: names of a theme's own colours. An answer never holds a raw one.

The answer hangs on nothing but the items: no time, no state from an earlier call. So an app keeps it, and draws a lane
without waiting for one.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types and the
cleaning, `local` the async trait `ShowModule`.
