# eventfull_audio_alsa

ALSA `hw:` capture behind `eventfull_audio_in`'s contract, on Linux (the crate is empty elsewhere):

- `AlsaInput::endpoints`: every capture device of every card as `hw:CARD=<id>,DEV=<n>`, with its kernel module and a USB card's identity read from sysfs.
- `probe`: the hardware asked format by format (rates, channels, containers and the valid bits the card declares), periods, the capture gain and mute controls; the formats the contract does not carry are listed as left out. The device is opened, never started.
- `state`: the card's capture gain and mute, the programs with its devices open (from `/proc`), the device reservation's holder and whether this user may open the device node.
- `open`: capture on its own thread from the mapped buffer (or `snd_pcm_readi` on a card without mmap) into a bounded ring with no allocation in the loop. Blocks carry `CLOCK_MONOTONIC` times; an xrun is a flagged gap with the frames lost, and gain or mute changes arrive as events.
- `watch`: the card plugged or unplugged (kernel uevents), its controls changed (ALSA control events) and programs starting or stopping on its outputs.

Nothing is converted: no `plug` layer, only the formats the hardware takes. A stream takes the card from a desktop sound server through the device reservation (`org.freedesktop.ReserveDevice1`, over zbus) and gives it back when it closes; a holder that does not let go is named in the refusal.

Building needs ALSA's development files (`alsa-sys` links the system libasound).

`eventfull-audio-check` (crate `eventfull_audio_check`) drives it from the command line; its README has the hardware checks.
