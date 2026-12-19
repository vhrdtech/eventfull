# eventfull_audio_record

Records an audio capture stream onto a run of an `eventfull_store` project, and reads it back byte for byte.

`Recorder` takes the blocks and events of any `eventfull_audio_in` backend, in order:

| Track | Holds |
|---|---|
| `Sound` | the samples, every channel interleaved, in the container the device delivered; a gap where frames are missing |
| `Sound.blocks` | a span per block: device position, frames, performance-counter times, flags (`BlockMark`) |
| `Sound.events` | start offset, gaps and overruns with the frames lost, volume and mute changes, the stop (`Event`) |

The run's settings are the recording's source: format with valid bits, endpoint, device, driver and version, period,
volume and mute at the start, and the person's note of the physical settings.

The run's clock is the device's own: tick 0 is the stream's first frame. Nothing is resampled or filled.

When the run finishes it gets a map from that clock to the host's: a line per stretch of device positions that run on,
fitted to every block's host time by least squares (`ClockFit`). Its error bound is the farthest any block's host time
lies from the line as stored, so a reader knows how far a mapped time can be off. `Finished::host_map` says why a run
has none (fewer than three blocks with times).

`Recording` reads a run back: the source, the stretches without a gap, the samples as the device delivered them, the
blocks and the events.

The capture thread never waits on the store: it fills the stream's ring, which the recording thread empties.
