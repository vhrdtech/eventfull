# eventfull_bursts

The burst detector: bursts of a series track (cracks, clicks, hits) found and written as an events track of a run of its own. Each burst is a span with an `eventfull_core::Burst` item: peak, rise time, energy, spectral centroid, the largest short-term to long-term ratio and whether it was cut.

- `Settings`: the time constants of the envelope and the background, and two criteria with hysteresis. The level criterion is an energy threshold in dBFS, the ratio criterion the short-term over the long-term average in dB. Also the minimum gap between bursts, the longest burst and the centroid's frames. A rerun with other settings is another run.
- `Detector`: the arithmetic over one channel's real or complex values, without a store.
- `Producer`: follows an input's sealed chunks through `eventfull_follow`, live or after the recording, and writes the result's run through the store.

`examples/wav.rs` runs it over sound files and prints counts, timing and levels: `cargo run --release -p eventfull_bursts --example wav -- FILE...`.
