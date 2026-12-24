# eventfull_audio_check

Checks of an audio input backend over the `eventfull_audio_in` contract, for any backend; `eventfull-audio-check`
(crate `eventfull_audio_check_cli`) is its command line.

- `choose_endpoint`, `choose_format`: an endpoint by id or by text of its name; a format among those the device takes, the refusal naming them all.
- `record`: frames captured into a WAV file exactly as delivered, the last block cut at the frame asked for, nothing filled or converted; a `Report` of positions, the start offset, gaps, overruns, stalls, flags, events, the time between blocks, the device rate against the host clock and the stop cause.
- `record_run`, `replay`: the same capture into a run of a store (`eventfull_audio_record`), and the `Report` made again from what the run holds. Equal reports, hash included, mean the run holds the device's samples, block times and events unchanged.
- `WavWriter`, `parse`: WAV (`WAVE_FORMAT_EXTENSIBLE` with valid bits and channel mask) written and read back.
- `Stats`: an FNV-1a hash of the sample bytes, peaks per channel and samples whose padding bits are not zero. The report hashes the bytes the device delivered; `eventfull-audio-check wav` hashes the file's data, so equal hashes mean the file holds the device's samples unchanged.
- `ClockEstimate`: the device rate, a line fitted by least squares to every block's position and host time, with its residual, how far it can be off and the run length that makes it good to 10 ppm (at least 150 s, since USB host times step by 1 ms).
- `listen`: levels before a recording, a recording that joins them without the device opening again, the listener after it, and how listening ends, each checked.
- `show`: all of it as text.

## The first device position

In exclusive event-driven capture a stream's first device position can be one buffer instead of 0. Microsoft's
`IAudioCaptureClient::GetBuffer` page says two things: the position is that of the packet's first frame (the parameter),
and it is that of the frame being recorded at that moment (the remarks), which is one buffer further. The stream
measures which holds, and a first position of one buffer is a start offset, not a gap, when either is true:

- The block was read less than a buffer's duration after its host time. The host time is then the block's end.
- The first block was read too soon after the start for two buffers to have been captured.

Otherwise it stays a gap with the frames lost. The report's `start` lines give the times either way.

## Hardware checks (AUD-2, UMC202HD)

Run from m1-omarchy over `ssh bogdan`. Read-only on that PC apart from the build folder and the recordings: no keys or
secrets copied there, no default format, driver or privacy setting changed, nothing installed. Only step 13 changes the
card's gain and mute, and puts them back itself; note both before and after.

### 1. Get the binary there

A. Cross-built on m1-omarchy (needs `cargo-xwin` there); only the executables go to the PC:

```sh
git clone --branch s/19dec2026-audio-in-wasapi-2 git@github.com:vhrdtech/eventfull.git && cd eventfull
cargo xwin build --release --target x86_64-pc-windows-msvc -p eventfull_audio_check_cli
cargo xwin test --release --target x86_64-pc-windows-msvc -p eventfull_audio_wasapi --no-run   # prints the paths of the test exes: take the one of tests/it/main.rs
ssh bogdan "mkdir audio-check"
scp <target dir>/x86_64-pc-windows-msvc/release/eventfull-audio-check.exe <test exe> bogdan:audio-check/
```

B. Built there, only if Rust is already installed (`ssh bogdan cargo --version`; install nothing), the source sent
without a key by `git archive` from that clone:
`git archive --format=tar s/19dec2026-audio-in-wasapi-2 | ssh bogdan "mkdir audio-check && tar -x -C audio-check"`, then
in `audio-check`: `cargo build --release -p eventfull_audio_check_cli` and `cargo test --release -p eventfull_audio_wasapi`.

Below, `check` is `audio-check\eventfull-audio-check.exe`, run in the `audio-check` folder.

### 2. Commands and what they should print

| # | Command | Expected |
|---|---------|----------|
| 0 | the wasapi test exe (or `cargo test -p eventfull_audio_wasapi`) | `system.rs` passes: endpoints listed, an unknown id refused as no such endpoint |
| 1 | `check list` | a line `Line (UMC202HD 192k)` (or similar) `active`, its device line `usb 1397:0507  <driver name> (service usbaudio2, Microsoft <version>)` |
| 2 | `check probe --endpoint UMC` | `2 ch int 24/32 mask 0x3: 44.1 48 88.2 96 176.4 192 kHz`; a second group with `mask 0x0` may appear; 24/24 is asked too and expected refused: report any other group. `declared` 24 to 24 bits per rate; `device fmt` Windows' setting (44100 Hz int 24/32 on run 1), `mix format` the shared engine's (48000 Hz float on run 1); `effects` lists the FxProperties values by name (run 1's registry: stream and mode modes `default`, name `Microsoft Audio Home Theater Effects`, the Voca effect pack key). Note `periods`, `volume`; `same device` names the output and whether it is in use |
| 3 | `check state --endpoint UMC` | `consent allowed` (a `denied` makes capture fail with access denied); volume and mute as they are; the sessions holding the device; `same device` as in step 2 |
| 4 | `check record --endpoint UMC --rate 96000 --bits 24/32 --seconds 10 --out r96.wav` | `frames 960000 of 960000`, `start offset 960 frames` (or `start at position 0`), `gaps 0`, `overruns 0`, `events ... 0 lost`, `padding bits not zero in 0 samples`, `stopped by the caller`, `result clean`, exit code 0; file 7680068 bytes (68-byte header, 7680000 data) |
| 5 | `check wav r96.wav` | `96000 Hz 2 ch int 24/32 mask 0x3`, `frames 960000`, `hash` equal to step 4's |
| 6 | `check record --endpoint UMC --rate 192000 --bits 24/32 --seconds 10 --out r192.wav` | as 4 with `frames 1920000 of 1920000`; file 15360068 bytes |
| 7 | `check wav r192.wav` | `frames 1920000`, the hash of step 6 |
| 8 | `check record --endpoint UMC --rate 96000 --period min --seconds 10 --out r96min.wav` | as 4 at the shortest period, `start offset 288 frames` |
| 9 | `check record --endpoint UMC --rate 48000 --bits 24/32 --seconds 300 --out r48long.wav` (115 MB) | as 4 with `start offset 480 frames`; the `clock` line `within` 10 ppm or the run length still needed |
| 10 | with playback running on the UMC output at 48 kHz: `check probe`, `check state`, and step 4 | `same device's render endpoint ... is in use at 48000 Hz by process N` in all three; step 4 refused, naming the 48 kHz format |

For each recording, also send: the `stream` line (period, buffer, `MMCSS Pro Audio` or `normal priority`), both `start`
lines. Blocks read next to 0 ms after their host time prove the start offset; blocks read a whole period after it mean
the first buffer was really lost. Also send `stalls` and the longest time between blocks (should stay under twice the period), `flags` (silent
blocks with nothing plugged in are expected; timestamp errors are not), and both
`clock` lines: the rates of steps 4, 6, 8 and 9 should agree within their stated errors.

### 3. Measurements

- **ssh against the desktop session.** Steps 4 and 6 over ssh, then the same two commands run by Bogdan in a terminal
  on his desktop (no scheduled task: that would be a settings change). Compare `MMCSS` or not, `stalls`, the longest
  time between blocks and `result`. An ssh session may lack audio access altogether; then the record fails at open,
  and its message is the result.
- **Capture at 96 kHz while the output plays at 48 kHz.** Only with Bogdan's agreement and only if the UMC202HD is
  already the default playback device: in one session play a sound in a loop
  (`powershell -c "$p = New-Object Media.SoundPlayer 'C:\Windows\Media\Alarm01.wav'; 1..20 | % { $p.PlaySync() }"`),
  in another run step 10. On run 2 the card took only 48 kHz while its output played.

### 4. Recording into a run (AUD-5)

Built as in 1 A; the disk needs 270 MB free.

| # | Command | Expected |
|---|---------|----------|
| 11 | `check record --endpoint UMC --rate 96000 --bits 24/32 --seconds 300 --out takes.wwt --note "gain at 12 o'clock, Line"` (the note says how the card is set) | `frames 28800000 of 28800000`, `start offset 960 frames`, `gaps 0`, `overruns 0`, `events ... 0 lost`, `padding bits not zero in 0 samples`, `padding    0 samples`, `clock` about -192 ppm, `stopped by the caller`, `result clean`, exit code 0; `host map 1 segment(s)`, its line `from 0.000 s` at -191.9 ppm within 5.8 (the `clock` line's rate), every block within about 0.5 to 1.5 ms (USB host times step by 1 ms; residual about 0.29 ms rms); `takes.wwt` alone, about 134 MB for 230 MB of samples (the valid 24 bits stored, delta-coded, CORE-20); no `takes.files` folder |
| 12 | `check run takes.wwt` | the lines from `stream` to `result` the same as step 11's, `hash`, `clock` and `host map` included, under the same `run` id; above them the endpoint, `usb 1397:0507` with the driver and its version, volume, mute and the note as given |

`check run` reads the project file alone, so it also runs on another PC with `takes.wwt` copied over.

### 4b. Live readings, gain and mute (AUD-8)

| # | Command | Expected |
|---|---------|----------|
| 13 | `check state --endpoint UMC`, then `check live --endpoint UMC --rate 96000 --seconds 30 --try-gain -6 --try-mute`, then `check state --endpoint UMC` again | a line a second: each channel's peak, RMS and held peak in dBFS (`-inf` with nothing plugged in), `clock` near -192 ppm with an error that shrinks, `gaps 0 overruns 0 stalls 0`, `queued` frames; at 15 s `set master gain to -6 dB ... done` and `mute on ... done`, the levels 6 dB lower then `-inf` if a signal is plugged in; at the end each `... back to ...: done`, `restored   gain and mute as before`, the counters line, exit code 0. Both `state` runs print the same volume and mute |
| 14 | `check follow --endpoint UMC --seconds 60`; meanwhile start and stop a program that plays on the UMC202HD's output, muted | `probed #1 the first`; for each start and stop a `told` line, `a program started or stopped on the same device's output`, then one `probed #N again: ...` about half a second after a burst ends. Nothing told while nothing changes |

### 5. Send back

The full output of every step, the exit codes and the two file sizes. Keep the WAV files on that PC unless asked.

## Hardware checks (AUD-15, listening)

On the PC with the card, Windows or Linux; `check` is `eventfull-audio-check`. No sound is kept, no gain or mute changed.
Have some signal on an input to see the levels move.

| # | Command | Expected |
|---|---------|----------|
| 1 | `check listen --endpoint UMC --rate 48000 --seconds 5` | `in use by no other program`, the `stream` line, a level line a second under `-- listening`, `-- recording` and `-- the recording stopped`; five `pass` lines: levels come with nothing recorded; the recording joins the running stream (its first block's position is past the listener's, so the device never reopened); no gap in it; the listener hears on; the stream closes 2 s or a little more after the last listener. `result every check passed`, exit code 0 |
| 2 | as 1 with `--unplug`; pull the USB plug at `UNPLUG THE DEVICE NOW` | the first four `pass` lines, then `the unplugged device ends listening: stopped: Some(DeviceGone)` and `the stream is closed`; exit code 0 |
| 3 | plug the card in again, then step 1 | as step 1 |
| 4 | with another program recording from the card: step 1, then with `--take-over` | `in use` names the program (on Linux through PipeWire: `Another program (through pipewire)`); step 1 is refused with the holder, or already at the probe on Linux; `--take-over` listens where the holder lets go |

## Hardware checks (AUD-10, ALSA)

On a Linux PC with a capture card, `--backend alsa` (the default on Linux). Nothing plays; a step that changes the
card's gain or mute puts both back and prints them before and after. A sound server holding the card (PipeWire through
WirePlumber) is asked through the device reservation to let go and gets it back when the stream closes; `state` names
the holder.

| # | Command | Expected |
|---|---------|----------|
| 0 | `EVENTFULL_ALSA_DEVICE=hw:CARD=<id>,DEV=0 cargo nextest run -p eventfull_audio_alsa --run-ignored all` | all pass, `captures_from_a_card` too, also while `pw-record` records from the card |
| 1 | `check list` | each capture device as `hw:CARD=<id>,DEV=<n>`, its card and kernel module; a USB card with `usb vid:pid` |
| 2 | `check probe -e hw:CARD=<id>,DEV=0` | `backend alsa hw mmap`; the formats the hardware takes, valid bits as the card declares them (`msbits`); `left out` lines for formats the contract does not carry; volume and mute when the card has a capture control |
| 3 | `check state -e ...` | `reserved` names the sound server, `sessions` the programs with the device open |
| 4 | `check record -e ... --rate 48000 --seconds 5 --out r48.wav` | `result clean`, `start at position 0`, no gap; while it runs `state` names `eventfull-audio-check` as the holder, after it the sound server again |
| 5 | as 4 at 96 kHz, `kill -STOP` the process 2 s in and `kill -CONT` it 0.3 s later | one gap of about 0.3 s of frames, flagged, `result not clean`; the frames lost are the card's pointer's, exact |
| 6 | `check live -e ... --rate 48000 --seconds 6 --try-gain -6 --try-mute` | `restored gain and mute as before`, `gain or mute changes 1` or more |
| 7 | `check follow -e ... --seconds 4`; meanwhile `amixer -c <n> sset Capture` one step down, then back | a `told one of its properties changed` per change, then `probed #N again` |

While a sound server streams from the card, `probe` (and so `record` and `live`, which probe first) is refused as held:
the probe never takes the reservation, since that makes the server drop the whole card.

Run 1 (gpd-omarchy, ALC245 on `hw:CARD=Generic_1,DEV=0`, 21 Dec 2026): all steps as expected. The card takes 2 ch
int 16/16 and 32/32 (msbits 32) at 44.1, 48, 96 and 192 kHz, periods from 0.083 ms; step 4 at -38 ppm, residual
0.006 ms; step 5 lost 26 686 frames in one flagged gap; gain and mute 30 dB and muted before and after steps 6 and 7.
