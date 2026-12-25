# eventfull_histogram

The field histogram producer: the items of an events track counted per bin of a numeric field and per time window, written as a grid track of a run of its own. A heat map of it shows which values come how often over time: the IDs of CAN frames, the peaks of bursts.

- `Settings`: the window and the step between windows' starts, the field's path (`frame.id.Standard`), the bins along it, an optional span of the input. A rerun with other settings is another run.
- `Producer`: reads the input's sealed items, live or after the recording, counts them with `eventfull_rate`'s `Counter` a channel per bin, and writes the counts as a grid of `u32` through the store.
