# eventfull_step_api

The contract between an app and what makes a better table of a table, as wire_weaver types: a baseline taken away, a fit of
bands. The same contract serves a step built into the app and one in a program of its own.

- `StepModuleApi`: `check`, `begin`, `write`, `finish`, `take`, `cancel`. The app pushes blocks of rows, each answer may
  give rows of the result.
- `Steps`: the steps of a module, as its shape carries them: the tables and columns each needs, and the settings a person
  draws in the plot. `Steps::of` reads them from a shape and checks them.
- `Plan`: which tables come out, said before anything runs. The `Relation` of each column to the input says whether it
  replaces a column, is taken from it or lies over it. The app draws by that; a module never draws.
- `Findings`: bands with errors, marks, figures such as a ratio of areas, limits of what did not show, and notes. Pairs of
  bands of one fit say how their errors correlate.
- `JobCheck`: follows a run on either side and names the first thing that is not due.
- `CONTRACT`: the contract's id, wire version and time limits. The other limits are constants too.

A step is for tables. Recorded tracks have a contract of their own. The same input, settings and version give the same
result bit for bit, however the rows are cut into blocks.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types and the
checks, `local` the async trait `StepModule`.
