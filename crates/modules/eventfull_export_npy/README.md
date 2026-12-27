# eventfull_export_npy

Samples as an `.npz` archive that `numpy.load` opens: the samples, the rate, the gaps and the facts. A grid, such as a spectrogram, and a table too.

- `samples` is `(frames, channels)` in the type recorded, aligned so that it can be mapped.
- `missing` lists the gaps as first frame and length. Missing frames are 0, or NaN in floats.
- `rate` is a fraction, `scale` holds the factor and offset of each scaled channel.

A grid of values over time and one more axis, such as frequency:

- `values` is `(steps, places)` in the type recorded.
- `time` holds the tick of each step and `clock` the ticks a second as a fraction. A wider distance is a gap.
- `axis` holds each place of the other axis, `scale` the factor and offset of the values.

A table, an array a column under the column's name:

- Whole numbers are `<i8` or `<u8`, floats, decimals and fractions `<f4` or `<f8`, texts `<U`, yes and no `|b1`.
- A cell without a value is NaN in floats. Other columns that have such cells get an array `NAME_missing` that is true there.
- Times are whole nanoseconds; `facts` says from when, and names the array and the unit of each column.
- The cells are held until the last row, at most 512 MiB of them.
