# eventfull_audio_wasapi

WASAPI exclusive capture behind `eventfull_audio_in`'s contract, on Windows (the crate is empty elsewhere):

- `WasapiInput::endpoints`: every capture endpoint, present or not, with its device's USB ids and driver (service, provider, version) read from the device node.
- `probe`: the device asked format by format in exclusive mode (rates, channel masks, containers and valid bits), without opening it; the declared data ranges, the shared-mode format, periods, channel names, the volume and mute controls, bound effects, the other endpoints of the same device and known quirks. WASAPI exposes no clock source, so the probe says so.
- `state`: endpoint volume per channel, mute, audio sessions and the microphone privacy consent; read only.
- `open`: event-driven exclusive capture on its own thread under MMCSS "Pro Audio", into a bounded ring with no allocation in the loop. Every buffer flag is kept, device positions are checked for gaps, and volume or mute changes and a device going away arrive as events.

Nothing is converted: a stream runs at a format the device takes exactly as asked, or does not open, and the refusal names every format the device takes.

`eventfull-audio-check` (crate `eventfull_audio_check`) drives it from the command line; its README has the hardware checks.
