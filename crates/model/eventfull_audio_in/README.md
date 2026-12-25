# eventfull_audio_in

The audio input contract of eventfull, for sound cards in general:

- `Format`: rate, channels with their speaker mask, container and valid bits, integer or float; exactly what the device delivers.
- `AudioInput`: a backend lists `Endpoint`s, probes one (`Probe`: every format the device accepts as asked, one by one; controls, effects, clock, known quirks), reads its `State` (volume per channel, mute, sessions, privacy consent) and opens a `CaptureStream`.
- `CaptureStream`: `Block`s (device position, performance-counter time, every buffer flag, the samples untouched) and `Event`s (discontinuities, host overruns, stalls, control changes, stop causes) in order.
- `Refusal`: why a call failed; a refused format names every format the device takes, so nothing is converted.
- `AudioInputApi`: one endpoint as a wire_weaver API root for a host to mount as a device: probe, state and `Notice`s (gain, mute, who holds it, privacy, the same device's rates, stream events) read; the format, period and `Setup` (input kind, gain, +48 V and pad per channel, kept with a recording) edit; `levels`, `counters`, `clock` and `live` measure the stream, `take` tells the recording's number, size and marks.
- Listening, before anything is recorded: `listen(format, period, take_over)` opens the stream, or joins the one that runs, and sends `Live` readings with the listener's own held peaks, which `clear` starts anew. `activity` tells closed, listening or recording; `in_use` names the other programs with the device. A recording at the same format joins the running stream at its next block (`Event::StartOffset` tells its position) and leaves it running for those who still listen; at another format the device opens again. The last listener's stream closes after `LISTEN_LINGER` (2 s).
- `ring`: the bounded, preallocated ring from a backend's capture thread to its reader; `Continuity` names every gap.

The types are wire_weaver's (wire `w2.6`). No I/O: `eventfull_audio_wasapi` implements the traits on Windows. Feature `serve` adds `AudioInputServer`, which serves one endpoint of any `AudioInput` in the host's process as a mount backend. Feature `fakes` adds `FakeInput`, a scripted source of generated samples with gaps, flags, overruns and a device going away.
