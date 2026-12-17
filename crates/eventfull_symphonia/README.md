# eventfull_symphonia

Sound files for eventfull, pure Rust, no native code; builds for `wasm32-unknown-unknown`.

- `SoundFile`: a WAV (8 to 32-bit integers, 32 and 64-bit floats) or FLAC file through symphonia. It is an `eventfull_sound::SoundRead` at the file's own rate and channels, and `next_block` reads its samples as stored, as `i16`, `i32` or `f32`.
- `Reshape`: any `SoundRead` read at any rate and channel count. Channels are mixed; a rate change goes through rubato's band-limited sinc resampler, fed from before and after the span so its edges are exact.

A player takes `Reshape<SoundFile>`. Opening a file by path (`SoundFile::open_path`) is native only; `SoundFile::open` takes any symphonia `MediaSource`, such as bytes in memory.

Depends on `eventfull_sound` and `eventfull_time`, on `symphonia` with its `wav`, `flac` and `pcm` features only, and on `rubato` without its FFT resampler.
