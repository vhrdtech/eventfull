# eventfull_edges

The edges producer: where a series track crosses a level, or where a bit changes, as an events track of a run of its own. Each edge is an instant with an `Edge` item: whether the signal rises there, and the part of a tick between the item's start and the crossing.

- `Settings`: the level and its hysteresis in the unit of the track, the direction, the channel, a span. A series of bits takes no level. A rerun with other settings is another run.
- `Detector`: the arithmetic over one channel's values, without a store.
- `Producer`: follows an input's sealed chunks through `eventfull_follow`, live or after the recording, and writes the result's run through the store.

A crossing of a level lies between two samples and is placed on the straight line between them. An edge of bits lies at the first sample of the new value. An edge counts once the signal has gone from one side of the hysteresis band to the other. So noise on a slow slope makes one edge, at its last crossing of the level. A gap, lost samples and samples that are no numbers start afresh: no edge is guessed across them.
