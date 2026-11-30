# eventfull_picture

The picture contract of eventfull:

- `Picture`: a decoded picture in checked `Plane`s, its `PixelFormat` (I420, NV12, gray, RGB, RGBA) and `YuvColour` (`Matrix`, `Range`).
- `FrameRef`, `FixedRate`: a video's frame index, a frame's presentation span and keyframe flag.
- `VideoRead`: a video read by span, every frame or at a `FrameRate`, in its own planes or scaled (`FrameShape`, `Step`); `VideoInfo`, `HwDecode`.

Ticks count the source's media clock, a nanosecond each. No I/O and no native code: a decoder implements `VideoRead`. `no_std` with `alloc`; builds for `wasm32-unknown-unknown`.
