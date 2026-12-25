# eventfull_table_api

What the contracts of steps and readers share: tables on the wire, as wire_weaver types. One check serves both sides of
both contracts.

- `Column`, `Condition`: what a table is, close to `eventfull_dataset`, whose tables a host fills from them.
- `Block`: rows as typed columns. A missing number is NaN, any other missing cell is marked.
- `Note`, `JobError`: what the person is told, and why a module refuses.
- `DrawnPlaces`, `DrawnRegions`, `DrawnBands`: settings drawn in a plot. Each carries the unit of its axis.
- `Band`, `Mark`: what was found on an axis across, each number of a band a `Measure` with its error.
- `MadeBy`: the module, its version, the step or reader and the settings that made a table.
- `Tally`, `BlockCheck`, `IdleCheck`: the checks of messages, of blocks against their tables, and of work without an end.

Every limit is a constant. The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds
the owned types and the checks.
