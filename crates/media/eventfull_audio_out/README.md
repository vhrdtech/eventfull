# eventfull_audio_out

The sound device of `eventfull_player`, through cpal: ALSA on Linux (PipeWire through its ALSA plugin), WASAPI on Windows, CoreAudio on a Mac.

- `CpalOut` implements `eventfull_player::AudioOut`: open the default device (`CpalOut::open_default`) or one by id (`output_devices`, `DeviceChoice::Id`).
- Its shape is the device's own rate and channels, so the player resamples once, to them.
- The play position: each callback's buffer and the device's playback timestamp give the sound heard by now, smoothed against a period's jitter, never going back.
- A device that disappears, changes or stops asking for samples reports an `AudioFault`; the player then runs on the wall clock and shows the message. With `Player::reopen_with(opener(..))` the player opens it again as soon as it is back, or the next default output, whatever its rate and channels.

Native: `alsa-sys` on Linux, so a build there needs ALSA's development files (`alsa-lib`).

## What a host adds

A host that depends on `eventfull_audio_out` builds `alsa-sys` on Linux; eventfull's own allow lists do not cover the host's build.

- A host that runs spirit_level names `alsa-sys` in its `no-sys-crates` allow list, with the reason: it links the system's ALSA library through cpal, the sound devices on Linux (ALSA, PipeWire through its ALSA plugin).
- Its build machines and CI need ALSA's development files (`alsa-lib` on Arch, `libasound2-dev` on Debian and Ubuntu).
- A host without a sound device in a build or a test (CI, headless) leaves `CpalOut` out: the player takes any `AudioOut`, and `eventfull_player`'s feature `fakes` gives `FakeAudioOut`.

```toml
[lints.no-sys-crates]
allow = ["alsa-sys"]
reason = "alsa-sys links the system ALSA library through cpal in eventfull_audio_out: the sound devices on Linux"
```
