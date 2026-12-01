# eventfull_audio_out

The sound device of `eventfull_player`, through cpal: ALSA on Linux (PipeWire through its ALSA plugin), WASAPI on Windows, CoreAudio on a Mac.

- `CpalOut` implements `eventfull_player::AudioOut`: open the default device (`CpalOut::open_default`) or one by id (`output_devices`, `DeviceChoice::Id`).
- Its shape is the device's own rate and channels, so the player resamples once, to them.
- The play position: each callback's buffer and the device's playback timestamp give the sound heard by now, smoothed against a period's jitter, never going back.
- A device that disappears, changes or stops asking for samples reports an `AudioFault`; the player then runs on the wall clock and shows the message.

Native: `alsa-sys` on Linux, so a build there needs ALSA's development files (`alsa-lib`).
