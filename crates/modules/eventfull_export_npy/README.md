# eventfull_export_npy

Samples as an `.npz` archive that `numpy.load` opens: the samples, the rate, the gaps and the facts. A grid, such as a spectrogram, too.

- `samples` is `(frames, channels)` in the type recorded, aligned so that it can be mapped.
- `missing` lists the gaps as first frame and length. Missing frames are 0, or NaN in floats.
- `rate` is a fraction, `scale` holds the factor and offset of each scaled channel.

A grid of values over time and one more axis, such as frequency:

- `values` is `(steps, places)` in the type recorded.
- `time` holds the tick of each step and `clock` the ticks a second as a fraction. A wider distance is a gap.
- `axis` holds each place of the other axis, `scale` the factor and offset of the values.
