# eventfull_picture

The picture contract of eventfull:

- `Picture`: a decoded picture in checked `Plane`s, its `PixelFormat` and `YuvColour` (`Matrix`, `Range`).
- `FrameRef`, `FixedRate`: a video's frame index, a frame's presentation span and keyframe flag.

No I/O and no native code. `no_std` with `alloc`; builds for `wasm32-unknown-unknown`.
