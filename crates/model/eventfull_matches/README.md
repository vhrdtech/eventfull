# eventfull_matches

Which items, or which stretches of time, of a track match a filter (TL-387):

- `ItemMatchesBuilder`, `ItemMatches`: items by their ordinal in a run's track, for events, spans, states and packets.
- `SpanMatchesBuilder`, `SpanMatches`: stretches of the track's clock, for sampled series, heat maps and pictures.
- `Verdict`: a range matches where any of it does, else it is not judged where any of it is not, else it does not match.

A builder takes pieces in any order and gives snapshots that never change and share what they have in common. Of ten million items a rare match takes under 0.03 bytes an item, every second one under 0.17. `no_std` with `alloc`; builds for `wasm32-unknown-unknown`.
