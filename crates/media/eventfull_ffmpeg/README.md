# eventfull_ffmpeg

FFmpeg for eventfull's media contracts, the one crate that links it (native):

- `VideoReader`: implements `VideoRead`. The frames of any span, every frame or one per slot of a rate, seeking to the keyframe before the span. In the decoder's own I420 or NV12, or scaled and converted through FFmpeg's filter graph with each frame's colour. An instant span is the frame-exact seek.
- Hardware decode on VA-API or CUDA (NVDEC), else a fallback (`VideoOptions`); frames copied to memory. `devices()` lists the decoders that open on this PC. Of several graphics chips the one that takes the stream decodes, or a named one (`NodeChoice`); `VideoReader::decoded_by` says who does. On the CPU, frame and slice threads up to one a core (`DecodeThreads`).
- `SoundReader`: implements `SoundRead`. The sound of any span resampled to a rate and channel count, silence where the file has none.
- `probe()`: a file's streams and length without decoding; `runtime()`: the libavcodec version.
- `Pump`: one read of a file. Packets go to packet sinks, decoded frames and sound to frame sinks; a cancel flag stops it. `Threaded` runs a frame sink on its own thread, frames shared without a copy. `run_ranges` reads ranges back to back on an output clock, frame-exact, sound cut to the sample.
- Sinks: `Remux` (streams copied), `VideoEncoder` (an encoder by name with options, every frame or at a rate), `ImageWriter` (JPEG files), `RawVideo` (frames of a shape), `RawSound` (f32 or s16), `SoundEncoder` (FLAC or another encoder by name), `Mux` (encoded video and sound in one file), `SoundEdit` (a closure changes the samples on the way).
- `FilterGraph`: FFmpeg's filters from a spec over frames; `SoundGraph` the same over sound; `Filtered` puts a sink behind them.
- Feature `synth`: a synthetic recording for tests and benches.

No `ffmpeg-next` type is part of the interface. Ticks count the file's media clock, a nanosecond each, tick 0 the earliest start of its video and audio stream.

The build needs FFmpeg's development files (libavcodec, libavformat, libavfilter, libswresample, found by pkg-config) and clang for bindgen.
