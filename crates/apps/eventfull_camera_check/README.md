# eventfull_camera_check

Checks of a camera input backend over the contract of `eventfull_camera_in`, for any backend.

- `measure` runs a stream for a while and reports its rate, its jitter, the time from the driver's stamp to the arrival, its size per hour, and every frame lost, dropped, refused, cut or damaged. It keeps no picture.
- `choose` finds a camera or a control by what a person types, and reads a control's setting.
- `show` writes cameras, formats, controls and reports as text.

The rate is the slope of a least squares line through the frames' times over their numbers, so a lost frame does not bend it. Jitter is the distance of the frames from that line.

The command `eventfull-camera-check` is in `eventfull_camera_check_cli`.
