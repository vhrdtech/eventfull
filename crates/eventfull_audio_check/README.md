# eventfull_audio_check

Checks of an audio input backend over the `eventfull_audio_in` contract, for any backend; `eventfull-audio-check`
(crate `eventfull_audio_check_cli`) is its command line.

- `choose_endpoint`, `choose_format`: an endpoint by id or by text of its name; a format among those the device takes, the refusal naming them all.
- `record`: frames captured into a WAV file exactly as delivered, the last block cut at the frame asked for, nothing filled or converted; a `Report` of positions, gaps, overruns, stalls, flags, events, the time between blocks, the device rate against the host clock and the stop cause.
- `WavWriter`, `parse`: WAV (`WAVE_FORMAT_EXTENSIBLE` with valid bits and channel mask) written and read back.
- `Stats`: an FNV-1a hash of the sample bytes, peaks per channel and samples whose padding bits are not zero. The report hashes the bytes the device delivered; `eventfull-audio-check wav` hashes the file's data, so equal hashes mean the file holds the device's samples unchanged.
- `show`: all of it as text.

## Hardware checks (AUD-2, UMC202HD)

Run from m1-omarchy over `ssh bogdan`. Read-only on that PC apart from the build folder and the recordings: no keys or
secrets copied there, no volume, default format, driver or privacy setting changed, nothing installed.

### 1. Get the binary there

A. Cross-built on m1-omarchy (needs `cargo-xwin` there); only the executables go to the PC:

```sh
git clone --branch s/19dec2026-audio-in-wasapi git@github.com:vhrdtech/eventfull.git && cd eventfull
cargo xwin build --release --target x86_64-pc-windows-msvc -p eventfull_audio_check_cli
cargo xwin test --release --target x86_64-pc-windows-msvc -p eventfull_audio_wasapi --no-run   # prints the paths of the test exes: take the one of tests/it/main.rs
ssh bogdan "mkdir audio-check"
scp <target dir>/x86_64-pc-windows-msvc/release/eventfull-audio-check.exe <test exe> bogdan:audio-check/
```

B. Built there, only if Rust is already installed (`ssh bogdan cargo --version`; install nothing), the source sent
without a key by `git archive` from that clone:
`git archive --format=tar s/19dec2026-audio-in-wasapi | ssh bogdan "mkdir audio-check && tar -x -C audio-check"`, then
in `audio-check`: `cargo build --release -p eventfull_audio_check_cli` and `cargo test --release -p eventfull_audio_wasapi`.

Below, `check` is `audio-check\eventfull-audio-check.exe`, run in the `audio-check` folder.

### 2. Commands and what they should print

| # | Command | Expected |
|---|---------|----------|
| 0 | the wasapi test exe (or `cargo test -p eventfull_audio_wasapi`) | `system.rs` passes: endpoints listed, an unknown id refused as no such endpoint |
| 1 | `check list` | a line `Line (UMC202HD 192k)` (or similar) `active`, its device line `usb 1397:0507  <driver name> (service usbaudio2, Microsoft <version>)` |
| 2 | `check probe --endpoint UMC` | `2 ch int 24/32 mask 0x3: 44.1 48 88.2 96 176.4 192 kHz`; a second group with `mask 0x0` may appear; 24/24 is asked too and expected refused: report any other group. `declared` 24 to 24 bits per rate; `device fmt` Windows' setting (44100 Hz int 24/32 on run 1), `mix format` the shared engine's (48000 Hz float on run 1); `effects` lists the FxProperties values by name (run 1's registry: stream and mode modes `default`, name `Microsoft Audio Home Theater Effects`, the Voca effect pack key). Note `periods`, `volume`, `same device` |
| 3 | `check state --endpoint UMC` | `consent allowed` (a `denied` makes capture fail with access denied); volume and mute as they are; the sessions holding the device |
| 4 | `check record --endpoint UMC --rate 96000 --bits 24/32 --seconds 10 --out r96.wav` | `frames 960000 of 960000`, `gaps 0`, `overruns 0`, `events ... 0 lost`, `padding bits not zero in 0 samples`, `stopped by the caller`, `result clean`, exit code 0; file 7680068 bytes (68-byte header, 7680000 data) |
| 5 | `check wav r96.wav` | `96000 Hz 2 ch int 24/32 mask 0x3`, `frames 960000`, `hash` equal to step 4's |
| 6 | `check record --endpoint UMC --rate 192000 --bits 24/32 --seconds 10 --out r192.wav` | as 4 with `frames 1920000 of 1920000`; file 15360068 bytes |
| 7 | `check wav r192.wav` | `frames 1920000`, the hash of step 6 |
| 8 | `check record --endpoint UMC --rate 96000 --period min --seconds 10 --out r96min.wav` | as 4 at the shortest period |

For each recording, also send: the `stream` line (period, buffer, `MMCSS Pro Audio` or `normal priority`), the first
device position, `stalls` and the longest time between blocks (should stay under twice the period), `flags` (silent
blocks with nothing plugged in are expected; timestamp errors are not), and `clock` (the device rate by the host clock;
within about 100 ppm of nominal).

### 3. Measurements

- **ssh against the desktop session.** Steps 4 and 6 over ssh, then the same two commands run by Bogdan in a terminal
  on his desktop (no scheduled task: that would be a settings change). Compare `MMCSS` or not, `stalls`, the longest
  time between blocks and `result`. An ssh session may lack audio access altogether; then the record fails at open,
  and its message is the result.
- **Capture at 96 kHz while the output plays at 48 kHz.** Only with Bogdan's agreement and only if the UMC202HD is
  already the default playback device: in one session play a sound in a loop
  (`powershell -c "$p = New-Object Media.SoundPlayer 'C:\Windows\Media\Alarm01.wav'; 1..20 | % { $p.PlaySync() }"`),
  in another run step 4. The outcome is not known in advance: the open refused (which refusal), the playback cut or
  changed, a gap, or `stopped` by an invalidation. Send what happens, both sides.

### 4. Send back

The full output of every step, the exit codes and the two file sizes. Keep the WAV files on that PC unless asked.
