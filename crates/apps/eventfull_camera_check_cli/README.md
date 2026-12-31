# eventfull_camera_check_cli

The command `eventfull-camera-check` shows a camera input backend's cameras, formats and controls, sets a control, and measures a stream.

```sh
eventfull-camera-check list
eventfull-camera-check formats --open-camera
eventfull-camera-check measure --open-camera --seconds 600
eventfull-camera-check set --open-camera "power line" "50 Hz"
eventfull-camera-check measure --backend fake --seconds 10
```

Every command but `list` opens the camera. Its light may go on, and another program may be kept from it. A real camera is opened only with `--open-camera`; without it the command refuses. No command keeps, shows or sends a picture. A control that was set stays set.

`--backend v4l2` (the default) needs 64-bit Linux. `--backend fake` is a made-up webcam. The work is in `eventfull_camera_check`.
