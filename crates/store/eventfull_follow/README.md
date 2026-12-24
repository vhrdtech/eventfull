# eventfull_follow

What the producers over a series track share: the input's facts, its sealed samples followed at full scale, and the record of the result's run.

- `SeriesInput`: a series track's definition, clock, period, sample type and the channel read, checked once.
- `Follower`: reads the input's sealed chunks without a copy, live or after the recording. It hands a `Sink` one channel's values at full scale 1: a real input's as `f32`, a complex one's as `Complex`. A gap or lost samples restart the sink.
- `record`: the run record naming the producer, its settings and the input track read.
- `Part`: a sample's part at full scale 1: an integer over its type's largest magnitude, a float as is.
