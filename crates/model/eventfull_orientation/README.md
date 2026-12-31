# eventfull_orientation

How the numbers of a track say an orientation, and the one form every such convention is turned into.

- `TrackOrientations`: the saved convention of a track, a typed value at the project path `settings/orientation/TRACK`. One
  edit of the project puts it, and an undo takes it back. Every lane and every tool that shows the track agrees by it.
- `Turn`: the inner form, a unit quaternion, w first, from the thing's axes to the world's, the world's Z up.
- `OrientationOwned::pose`: the turn that numbers say, with what is wrong with them. Numbers that are off are told, never
  corrected in silence.
- `Turn::between`: between two samples, the shorter way round.
- `recognise`: the conventions that names and units say by themselves. Four numbers without names are never one.

## The axes

The thing's nose points along its X axis, its left side along Y, its top along Z. The world's `up` axis says which way is
up. It leaves the heading open: a turn about `up` is not judged, so where north lies is the producer's to say.

## How long a convention lives

It is a setting a person makes, not data. It outlives its track, also when no run holds the track any more, and the project
keeps every version of it. A tool that searches for the convention therefore writes it once, when the person confirms it,
and never while it tries.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types.
