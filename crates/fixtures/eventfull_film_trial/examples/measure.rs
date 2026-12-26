//! What a film costs and what thin coloured lines come back as: `cargo run --release -p eventfull_film_trial --example measure`.

#![expect(clippy::print_stdout, reason = "it prints what it measured")]

use std::io::Cursor;
use std::time::{Duration, Instant};

use eventfull_export_video::{Encoder, FilmSettings, Movie, Sounds};

/// The size of a film, in pixels, and its frames a second.
const SIZE: [u32; 2] = [1920, 1080];
const RATE: u32 = 60;

/// The frames that are filmed.
const FRAMES: u32 = 60;

/// The colour below everything.
const GROUND: [u8; 3] = [18, 18, 18];

/// The colours of the lines, by name.
const COLOURS: [(&str, [u8; 3]); 4] = [
    ("red", [255, 60, 50]),
    ("green", [60, 220, 110]),
    ("blue", [80, 140, 255]),
    ("orange", [250, 170, 40]),
];

fn put(rgba: &mut [u8], x: u32, y: u32, [r, g, b]: [u8; 3]) {
    let at = ((y * SIZE[0] + x) * 4) as usize;
    if let Some(pixel) = rgba.get_mut(at..at + 4) {
        pixel.copy_from_slice(&[r, g, b, 255]);
    }
}

/// Lanes of coloured waveforms that go left by four pixels a frame.
fn scrolling(number: u32) -> Vec<u8> {
    let mut rgba = [GROUND[0], GROUND[1], GROUND[2], 255].repeat((SIZE[0] * SIZE[1]) as usize);
    for (lane, (_, colour)) in (0..8u32).zip(COLOURS.into_iter().cycle()) {
        for x in 0..SIZE[0] {
            let phase = f64::from(x + number * 4) * 0.02 * f64::from(lane + 1);
            let y = f64::from(lane * 128 + 90) + phase.sin() * 40.0 + (phase * 7.3).sin() * 10.0;
            put(&mut rgba, x, y as u32, colour);
            put(&mut rgba, x, y as u32 + 1, colour);
        }
    }
    rgba
}

/// The name of a line, its first column and its colour.
type Line = (String, u32, [u8; 3]);

/// Upright lines: for each colour, of one to three pixels, at an even and at an odd place.
fn lines() -> (Vec<u8>, Vec<Line>) {
    let mut rgba = [GROUND[0], GROUND[1], GROUND[2], 255].repeat((SIZE[0] * SIZE[1]) as usize);
    let mut places = Vec::new();
    let mut x = 100;
    for (name, colour) in COLOURS {
        for width in 1..=3 {
            for odd in [0, 1] {
                for column in 0..width {
                    (0..SIZE[1]).for_each(|y| put(&mut rgba, x + odd + column, y, colour));
                }
                let place = if odd == 0 { "even" } else { "odd" };
                places.push((format!("{name}, {width} px, {place}"), x + odd, colour));
                x += 40;
            }
        }
    }
    (rgba, places)
}

fn middle(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times.get(times.len() / 2).copied().unwrap_or_default()
}

fn milliseconds(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}

fn main() {
    let settings = FilmSettings { size: SIZE, rate_max: RATE, sounds: Sounds::None };
    let at = |number: u32| Duration::from_secs(1) * number / RATE;

    let mut encoder = Encoder::new(Cursor::new(Vec::new()), settings).expect("a film starts");
    let mut times = Vec::new();
    for number in 0..FRAMES {
        let picture = scrolling(number);
        let start = Instant::now();
        encoder.frame(at(number), &picture).expect("a frame fits");
        times.push(milliseconds(start));
    }
    let (filmed, file) = encoder.finish(at(FRAMES)).expect("a film ends");
    println!("scrolling lanes, {} x {}, {FRAMES} frames", SIZE[0], SIZE[1]);
    println!("  a frame written   {:>7.1} ms", middle(times));
    println!("  a second of film  {:>7} kB", filmed.bytes / 1000);
    let mut movie = Movie::open(file).expect("the film opens");
    let start = Instant::now();
    movie.frame(at(FRAMES - 1)).expect("a frame is read");
    println!("  the {FRAMES}th frame read from the first on  {:>7.1} ms", milliseconds(start));

    let (picture, places) = lines();
    let mut encoder = Encoder::new(Cursor::new(Vec::new()), settings).expect("a film starts");
    encoder.frame(Duration::ZERO, &picture).expect("a frame fits");
    let (_, file) = encoder.finish(at(1)).expect("a film ends");
    let frame = Movie::open(file).expect("the film opens").frame(Duration::ZERO).expect("a frame is read");
    println!("upright lines on {GROUND:?}: as drawn, as the film shows their first column");
    for (name, x, colour) in places {
        let from = ((500 * SIZE[0] + x) * 4) as usize;
        println!("  {name:<20} {colour:?} -> {:?}", frame.rgba.get(from..from + 3).unwrap_or_default());
    }
}
