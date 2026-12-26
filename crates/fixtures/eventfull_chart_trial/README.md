# eventfull_chart_trial

Tests only, for `eventfull_chart_api` and `eventfull_chart_draw`.

- `charts`: a Smith chart with circles, the ladder of a protocol, a battery pack of coloured cells, one chart with every
  kind of mark, and an overlay. Written by hand, as a module sends them. `tests/pictures` has them as SVG.
- `drawing`: the body of the fuzz target `chart-drawing`. Its seeds are in `seeds/`, and a test replays them.
- `examples/measure.rs`: what 100 000 marks cost to encode, check and convert, which set the limits.
