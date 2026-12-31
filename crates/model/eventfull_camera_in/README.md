# eventfull_camera_in

The camera input contract of eventfull: what any backend tells about a camera and what comes out of it, with nothing converted.

- A `CameraInput` lists the cameras, asks one for its formats and controls (`Probe`), sets a control, and opens a stream. Listing opens no camera; asking does.
- A `CameraStream` gives frames and events in order. Each frame has a `FrameMark`: its number, the driver's time, the time of its arrival, its size in bytes, and its flags. The bytes are the camera's own.
- The events name what a mark cannot: frames lost, dropped or refused, a rate that is not the one asked, a stall, a control that changed, and why the stream stopped.
- A `Refusal` says why a camera cannot be opened: another program has it, access is denied, the format is not offered, or it is gone.
- `Follow` judges numbers, times, lengths and the rate once for every backend, so all of them agree on what counts as lost or cut.

A recording keeps the `Source`, the marks and the events. These types are saved data on wire `w1.0`. A recording has one format: when the size or the pixels change, the stream stops with `FormatChanged` and another recording starts. `Camera::id` and `Camera::bus` can hold a serial number, which is private data of the person who records.

The crate does no I/O; `eventfull_camera_v4l2` implements the traits on Linux. Feature `fakes` adds `FakeInput`, made-up cameras whose pictures carry a counter and whose delay is known. They can be busy, without access or unplugged, and they can lose, cut or damage frames.
