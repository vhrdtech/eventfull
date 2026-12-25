# eventfull_audio_check_cli

`eventfull-audio-check`: an audio input backend's endpoints, the formats a device takes, its state, and recordings to
WAV or a project's run exactly as the device delivers them, with a report of every gap, overrun and stall. It changes nothing on the
system: no volume, no default format, no driver setting.

```sh
eventfull-audio-check list
eventfull-audio-check probe --endpoint UMC
eventfull-audio-check record --endpoint UMC --rate 96000 --seconds 10 --out r96.wav
eventfull-audio-check wav r96.wav
eventfull-audio-check listen --endpoint UMC --rate 48000 --seconds 5
eventfull-audio-check record --endpoint UMC --rate 96000 --out takes.wwt --note "gain at 12 o'clock"
eventfull-audio-check run takes.wwt
```

`--backend wasapi` (the default, Windows only) or `--backend fake` (a simulated UMC202HD); `wav` and `run` need neither. The work is in
`eventfull_audio_check`, whose README has the hardware checks.
