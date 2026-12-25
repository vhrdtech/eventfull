# eventfull_reader_api

The contract between an app and what reads the files of other programs, as wire_weaver types. The same contract serves a
reader built into the app and one in a program of its own.

- `ReaderModuleApi`: `recognise`, `begin`, `take`, `give`, `read`, `cancel`. The module asks for bytes at an offset, the app
  gives them. The app alone opens the file and never says where it is.
- `Readers`: the readers of a module, as its shape carries them, with file extensions and first bytes. `Readers::of` reads
  them from a shape and checks them.
- `Found`: the tables and grids of the file with their conditions, and what would be left out. It comes before any row, and
  the app then asks for the parts it wants.
- `LeftOut`: what the reader met and does not give, with its place in the file. Nothing is dropped in silence.
- `JobCheck`: follows a job on either side and names the first thing that is not due, a file read over and over included.
- `CONTRACT`: the contract's id, wire version and time limits. The other limits are constants too.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types and the
checks, `local` the async trait `ReaderModule`.
