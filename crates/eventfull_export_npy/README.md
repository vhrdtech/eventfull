# eventfull_export_npy

Samples as an `.npz` archive that `numpy.load` opens: the samples, the rate, the gaps and the facts.

- `samples` is `(frames, channels)` in the type recorded, aligned so that it can be mapped.
- `missing` lists the gaps as first frame and length. Missing frames are 0, or NaN in floats.
- `rate` is a fraction, `scale` holds the factor and offset of each scaled channel.
