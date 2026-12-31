# eventfull_camera_v4l2

Cameras on Linux behind the contract of `eventfull_camera_in`, through Video4Linux (V4L2), the kernel's interface to cameras.

- `V4l2Input::cameras` reads sysfs, the udev database and `/proc`. It opens no device, so no camera's light goes on.
- Asking for formats, setting a control and capturing open the device file. A camera that another program streams from is refused as busy, with that program's name where `/proc` tells it.
- The camera takes the format as asked, or the call refuses it; the driver's nearest choice is never used in silence.
- The driver's answers are untrusted. Every list has a named limit, and sizes, strides, lengths and times are checked before use. `Probe::left_out` tells what a probe leaves out.

Everything but the device itself works over two traits, `Calls` and `Frames`. The kernel implements them in `linux/`. Feature `fakes` adds `Recorded`, a driver played from a text file of replies, and the body of the fuzz target `camera-replies`. The tests use these alone and open no camera. The `unsafe` calls are in `eventfull_v4l2_sys`.

The backend needs 64-bit Linux. Elsewhere the crate holds only its pure parts.
