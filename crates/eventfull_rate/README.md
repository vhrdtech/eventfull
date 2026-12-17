# eventfull_rate

The rate producer: the items of an events track counted per time window, written as a series track of a run of its own. Works on any events track: bursts, decoded protocol frames, GPIO edges, log lines.

- `Settings`: the window and the step between windows' starts, an optional filter on a numeric field of the items (a burst's peak above a level), an optional span of the input. A rerun with other settings is another run.
- `Counter`: the windows' counts from item starts, without a store.
- `Producer`: reads the input's sealed items, live or after the recording, and writes the counts as a series of `u32` through the store. A filter's field decodes by the item type's bundle; definitions it leaves out (`exact_units`' `Fixed`) come from the caller's snapshot resolver (`ww_snapshots::Resolver`).
