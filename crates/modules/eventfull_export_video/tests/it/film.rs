//! A film and its frames read back by this crate.

use std::io::Cursor;
use std::time::Duration;

use eventfull_export_video::{Encoder, FilmSettings, Movie, Sound, Sounds, VideoError};

use crate::scene::{RATE, SIZE, at, difference, film, picture};

/// The mean error of a frame of the scene, in steps of 256. Most of it is colour at half the resolution on thin lines.
const ERROR_MAX: f64 = 4.0;

fn settings(size: [u32; 2], sounds: Sounds) -> FilmSettings {
    FilmSettings { size, rate_max: RATE, sounds }
}

#[test]
fn every_tenth_frame_comes_back_as_it_went_in() {
    let (filmed, bytes) = film(4, Sounds::None);
    assert_eq!((filmed.length, filmed.frames), (Duration::from_secs(4), 4 * RATE));
    assert_eq!(filmed.bytes, bytes.len() as u64, "it says how large the file is");
    let mut movie = Movie::open(Cursor::new(bytes)).expect("the film opens");
    assert_eq!((movie.size(), movie.length()), (SIZE, Duration::from_secs(4)));
    for number in (0..4 * RATE).step_by(10) {
        let frame = movie.frame(at(number) + Duration::from_millis(1)).expect("the frame is read");
        let off = difference(&frame.rgba, &picture(number));
        assert!(off <= ERROR_MAX, "frame {number} is off by {off:.2}");
        assert!(difference(&frame.rgba, &picture(number + 10)) > off, "frame {number} is itself and no later one");
    }
}

#[test]
fn a_frame_is_the_same_whatever_was_asked_before() {
    let (_, bytes) = film(3, Sounds::None);
    let mut movie = Movie::open(Cursor::new(bytes)).expect("the film opens");
    let first = movie.frame(at(70)).expect("read");
    for before in [0, 69, 70, 89] {
        movie.frame(at(before)).expect("read");
        assert_eq!(movie.frame(at(70)).expect("read"), first, "after frame {before}");
    }
    let last = movie.frame(Duration::from_secs(100)).expect("after the end the last one shows");
    assert_eq!(last.until, movie.length());
}

#[test]
fn a_picture_that_stands_costs_little_and_can_be_jumped_into() {
    let mut encoder = Encoder::new(Cursor::new(Vec::new()), settings(SIZE, Sounds::None)).expect("starts");
    encoder.frame(Duration::from_secs(7), &picture(0)).expect("the first frame shows from the start");
    encoder.frame(Duration::from_secs(10), &picture(30)).expect("fits");
    let (filmed, file) = encoder.finish(Duration::from_secs(20)).expect("ends");
    assert_eq!((filmed.length, filmed.frames), (Duration::from_secs(20), 20), "one frame a second");
    let mut movie = Movie::open(file).expect("opens");
    let standing = movie.frame(Duration::from_millis(5500)).expect("read");
    assert!(difference(&standing.rgba, &picture(0)) <= ERROR_MAX, "the first picture stands");
    assert_eq!(standing.since, Duration::from_secs(5));
}

#[test]
fn what_does_not_fit_is_refused_and_the_film_goes_on() {
    for size in [[321, 192], [0, 0], [320, 8], [4098, 100], [4096, 2160]] {
        let refused = Encoder::new(Cursor::new(Vec::new()), settings(size, Sounds::None));
        assert!(matches!(refused, Err(VideoError::Size(..))), "{size:?}");
    }
    let mut encoder = Encoder::new(Cursor::new(Vec::new()), settings(SIZE, Sounds::One(Sound::Data))).expect("starts");
    encoder.frame(at(0), &picture(0)).expect("fits");
    encoder.frame(at(1), &picture(1)).expect("fits");
    assert!(matches!(encoder.frame(at(1), &picture(1)), Err(VideoError::Order)));
    assert!(matches!(encoder.frame(at(2), &[0; 16]), Err(VideoError::Frame { got: 16, .. })));
    assert!(matches!(encoder.sound(Sound::Voice, &[0.0; 2]), Err(VideoError::Sound(_))), "it has no voice");
    assert!(matches!(encoder.sound(Sound::Data, &[0.0; 3]), Err(VideoError::Sound(_))), "half a sample");
    encoder.frame(at(2), &picture(2)).expect("the film goes on");
    let (filmed, _) = encoder.finish(at(3)).expect("ends");
    assert_eq!(filmed.frames, 3);
}

#[test]
fn one_sound_far_ahead_of_the_other_is_refused() {
    let mut encoder = Encoder::new(Cursor::new(Vec::new()), settings(SIZE, Sounds::Both)).expect("starts");
    let second = vec![0.0; 96_000];
    for _ in 0..10 {
        encoder.sound(Sound::Data, &second).expect("ten seconds wait");
    }
    assert!(matches!(encoder.sound(Sound::Data, &second), Err(VideoError::Sound(_))));
    encoder.sound(Sound::Voice, &second).expect("the other one catches up");
    encoder.sound(Sound::Data, &second).expect("there is room again");
}

#[test]
fn a_film_without_a_frame_is_none() {
    let encoder = Encoder::new(Cursor::new(Vec::new()), settings(SIZE, Sounds::None)).expect("starts");
    assert!(matches!(encoder.finish(at(1)), Err(VideoError::Damaged(_))));
}
