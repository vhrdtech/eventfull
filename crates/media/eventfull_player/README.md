# eventfull_player

A media player over eventfull's media contracts, generic over `VideoRead` and `SoundRead`:

- Readers on their own threads for the picture, the sound and thumbnails, with bounded queues ahead of the playhead.
- The clock: the sound device's play position (`AudioOut`: samples taken from the `SoundFeed`, the device's latency), else the wall clock times the speed.
- Seek and scrub with a generation number; the J / K / L speeds of `eventfull_view::Transport`, muted above 1; past a set speed every frame of a fast video (a proxy at a low rate) where it covers the playhead, else keyframes only; reverse by group of pictures.
- `Player::renew_sound`: opens the sound's source anew while it plays, for a host whose mix changed. The old sound plays on until the new one is ready, then crosses over; the playhead never stops.
- `PlayerFrames`: an `eventfull_view::frames::FrameSource` for the frame view and the picture lane.
- `Player::drive`: puts the view's playhead (`PlaySource::Host`) and follows its transport.
- Sound only: `PlayerInput::<NoVideo, _>` with a host's `SoundRead` and an `ExtentSource`, a run's span. A live extent (a run being written, its end at `Store::covered`) grows: the sound is read up to its end, and play stands there without pausing until it moves on.
- Live streams: `Player::go_live` plays a set time behind the edge of a live extent. With `PlayerSettings::live_refill` play that ran dry waits until so much is ahead. An extent whose start moves on is followed: `Player::lost` tells what was dropped under the playhead.

Pure Rust, no async runtime. `eventfull_audio_out` implements `AudioOut` on a real device; feature `fakes` gives `FakeAudioOut`.
