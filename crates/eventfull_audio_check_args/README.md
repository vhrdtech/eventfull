# eventfull_audio_check_args

The command line of `eventfull-audio-check` as clap types, so the binary stays a dispatcher:

- `Cmd`: `list`, `probe`, `state`, `record` (`DeviceCmd`, on the backend); `wav`, `run` (`FileCmd`, a file alone).
- `BackendArg`: `--backend wasapi|fake`. `EndpointArg`: `--endpoint`, an id or text of a name.
- `RecordArgs`: rate, channels, `--bits 24/32`, `--float`, `--period default|min|2ms|1500us`, seconds, the file (`.wav`, or `.wwt` for a project's run), `--note`; `ask()` gives the library's `FormatAsk`.

Neither `eventfull_audio_check` nor the backends depend on clap.
