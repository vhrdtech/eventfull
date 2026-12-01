# eventfull_sound

The sound contract of eventfull:

- `Sound`: interleaved f32 samples at a `SoundShape` (rate, channels), placed by its first sample's tick.
- `SoundRead`: a source's sound by span, resampled to a shape and streamed (`SoundStream`), or samples by index at the stream's own rate; `AudioInfo`.

Ticks count the source's media clock, a nanosecond each. No I/O and no native code: a decoder implements `SoundRead`. `no_std` with `alloc`; builds for `wasm32-unknown-unknown`.
