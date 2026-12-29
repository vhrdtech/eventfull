# eventfull_reader_api

The contract between an app and what reads the files of other programs, as wire_weaver types. The same contract serves a
reader built into the app and one in a program of its own.

- `ReaderModuleApi`: `recognise`, `begin`, `take`, `give`, `read`, `cancel`. The module asks for bytes at an offset, the app
  gives them. The app alone opens the file and never says where it is.
- `Readers`: the readers of a module, as its shape carries them, with file extensions and first bytes. `Readers::of` reads
  them from a shape and checks them.
- `Found`: the tables, grids and recordings of the file with their conditions, and what would be left out. It comes before
  any row, and the app then asks for what it wants of it (`Wanted`).
- `Recording`: tracks over their own clocks, with the start, the definitions of the item types and a typed value that tells
  programs of it (`about`). Each `FoundTrack` may say how many items it has: stated by the file, or an estimate.
- `ReaderModuleApi::feed`: a block feed (`eventfull_feed_api`) for the tracks. The module answers `Next::Open` for one
  recording after another, the app attaches the feed for each. `Next::Room` waits until the app has taken more frames.
- `Rest::short`: the tracks that came with fewer items than the file states, each with its reason.
- `LeftOut`: what the reader met and does not give, with its place in the file. Nothing is dropped in silence.
- `JobCheck`: follows a job and the frames of its feed on either side. It names the first thing that is not due: a file
  read over and over, a wait for frames that cannot come, or more items than the file states.
- `RecordingSink`, `JobEnd` (feature `sink`): where an app puts recordings. It is no part of the contract with a module.
- `CONTRACT`: the contract's id, wire version and time limits. The other limits are constants too.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types and the
checks, `local` the async trait `ReaderModule`.
