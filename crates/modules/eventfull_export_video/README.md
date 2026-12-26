# eventfull_export_video

Frames and sound as an MP4 film that every browser, phone and chat program plays: H.264 and AAC-LC, in pure Rust.

```rust
let settings = FilmSettings { size: [1280, 720], rate_max: 60, sounds: Sounds::Both };
let mut film = Encoder::new(File::create("film.part.mp4")?, settings)?;
film.frame(at, &rgba)?; // whenever a frame is there
film.sound(Sound::Voice, &samples)?; // 48 kHz, left and right by turns
let (filmed, file) = film.finish(end)?;
```

- `Encoder` writes a film while its frames come, at any times. A picture that stands is written once a second.
- `Movie` gives the frame that shows at a time.
- `repair` finishes a film whose program crashed: it keeps every full second.
- `copy_with_mix` copies a film with its first sound alone and its index at the start, without coding anything again.

## The file

A film grows in fragments of one second, each flushed when it is complete. At the end an index of the whole file is
written behind them, and then the first bytes, which turn the fragments into the content of an ordinary MP4. A crash
between the two leaves a file that `repair` finishes. A writer that syncs its file in `flush` also keeps this order when the
PC loses power.

A film with data sound and voice has three tracks: both mixed, which players play, then each alone. The fragments hold the
mix; the other two are in the file from the start, but a repaired film has the mix alone.

The index is in memory while the film grows: at most 256 bytes for a frame or a packet of sound.

## The H.264 encoder

Three encoders in pure Rust were compared on 60 frames of 1920 × 1080 at the constant quality 22, Main profile, without
B-frames where that can be set. The time is that of the CPU on one thread of a laptop (Ryzen AI 9). SSIM is FFmpeg's,
against the frames that went in.

| Film | Encoder | ms a frame | kB a second at 60 fps | SSIM |
|---|---|---|---|---|
| XY figure with a glow | `rusty_h264` 1.0.0, Fast | 32 | 4289 | 0.991 |
| | `filmcraft-h264enc` 0.9.0, Speed | 105 | 3076 | 0.984 |
| | `h264r` 0.2.0 | 416 | 5317 | 0.884 |
| Timeline that scrolls | `rusty_h264` | 21 | 328 | 0.998 |
| | `filmcraft-h264enc` | 86 | 1283 | 0.992 |
| | `h264r` | 458 | 3978 | 0.885 |
| Window with text | `rusty_h264` | 20 | 718 | 0.996 |
| | `filmcraft-h264enc` | 76 | 581 | 0.993 |
| | `h264r` | 393 | 815 | 0.990 |

`rusty_h264` is taken: a third to a quarter of the time at a higher likeness, and it decodes too. It writes no colour
description, so the file says that the colours are BT.709 in the limited range. One private trait hides it.

H.264 holds colour at half the resolution. A line of two pixels on even columns keeps its colour within 5 of 255. One of a
single pixel, or on odd columns, keeps its brightness and gets paler: red (255, 60, 50) comes back as (179, 79, 75).

`cargo run --release -p eventfull_film_trial --example measure` measures the speed, the size and the lines.
