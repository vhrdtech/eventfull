# eventfull_export_api

The contract between an app and what writes its data in the file formats of other programs, as wire_weaver types.
The same contract serves a format built into the app and one in a program of its own.

- `ExportModuleApi`: `check`, `begin`, `write`, `finish`, `take`, `cancel`. The app pushes blocks, each answer gives bytes
  for the files.
- `Formats`: the formats of a module, as its shape carries them. `Formats::of` reads them from a shape and checks them.
- `Request`: tracks with a clock, facts and one of four shapes: tables, samples, CAN frames, digital levels.
- `Block`: the data in typed columns. Integers, decimals, fractions and ticks stay exact; "not recorded" differs from
  empty and from 0.
- `Verdict`: what the files would not keep, before anything is written, and which files there are.
- `CONTRACT`: the contract's id, wire version and time limits. The other limits are constants too.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types, `local`
the async trait `ExportModule`.

A format is written against `eventfull_export_module`; an app exports through `eventfull_export_host`.
