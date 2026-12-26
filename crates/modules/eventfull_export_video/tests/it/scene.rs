//! What the tests film: pictures with thin lines and moving shapes, and tones.

use std::io::Cursor;
use std::time::Duration;

use eventfull_export_video::{Encoder, FilmSettings, Filmed, SOUND_RATE, Sound, Sounds};

/// The size of the films, in pixels.
pub const SIZE: [u32; 2] = [320, 192];

/// The frames of a second.
pub const RATE: u32 = 30;

/// The time of frame `number`.
pub fn at(number: u32) -> Duration {
    Duration::from_nanos(u64::from(number) * 1_000_000_000 / u64::from(RATE))
}

/// A dark picture with coloured lines two pixels wide, and a block that moves four pixels a frame.
pub fn picture(number: u32) -> Vec<u8> {
    let [width, height] = SIZE;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let left = number * 4 % (width - 40);
    for y in 0..height {
        for x in 0..width {
            let colour: [u8; 3] = if (60..100).contains(&y) && (left..left + 40).contains(&x) {
                [230, 180, 40]
            } else if y % 32 < 2 {
                [60, 200, 120]
            } else if x % 64 < 2 {
                [80, 140, 240]
            } else {
                [20, 22, 28]
            };
            rgba.extend([colour[0], colour[1], colour[2], 255]);
        }
    }
    rgba
}

/// A tone of `hertz` for `seconds`, left and right the same.
pub fn tone(hertz: f32, seconds: u32) -> Vec<f32> {
    let sample = |at: u32| (at as f32 * hertz * std::f32::consts::TAU / SOUND_RATE as f32).sin() * 0.3;
    (0..SOUND_RATE * seconds).flat_map(|at| [sample(at); 2]).collect()
}

/// The tones of the data and of the voice.
pub const TONES: [f32; 2] = [440.0, 1000.0];

/// A film of `seconds` in memory, its bytes and its state before it was finished.
pub fn film(seconds: u32, sounds: Sounds) -> (Filmed, Vec<u8>) {
    let (filmed, bytes, _) = film_and_growing(seconds, sounds);
    (filmed, bytes)
}

/// A film, and the file as a crash right before its end leaves it.
pub fn film_and_growing(seconds: u32, sounds: Sounds) -> (Filmed, Vec<u8>, Vec<u8>) {
    let given: &[(Sound, f32)] = match sounds {
        Sounds::None => &[],
        Sounds::One(sound) => &[(sound, TONES[0])],
        Sounds::Both => &[(Sound::Data, TONES[0]), (Sound::Voice, TONES[1])],
    };
    let mut file = Shared::default();
    let settings = FilmSettings { size: SIZE, rate_max: RATE, sounds };
    let mut encoder = Encoder::new(file.clone(), settings).expect("a film starts");
    for second in 0..seconds {
        for (sound, hertz) in given {
            encoder.sound(*sound, &tone(*hertz, 1)).expect("the sound fits");
        }
        for number in second * RATE..(second + 1) * RATE {
            encoder.frame(at(number), &picture(number)).expect("the frame fits");
        }
    }
    let growing = file.take();
    let (filmed, _) = encoder.finish(at(seconds * RATE)).expect("a film ends");
    (filmed, file.take(), growing)
}

/// A file in memory that two hold: the encoder writes, the test looks.
#[derive(Clone, Default)]
pub struct Shared(std::rc::Rc<std::cell::RefCell<Cursor<Vec<u8>>>>);

impl Shared {
    pub fn take(&mut self) -> Vec<u8> {
        self.0.borrow().get_ref().clone()
    }
}

impl std::io::Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for Shared {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.borrow_mut().seek(to)
    }
}

/// The mean difference of two pictures, in steps of a colour's 256, the alpha left out.
pub fn difference(one: &[u8], other: &[u8]) -> f64 {
    assert_eq!(one.len(), other.len(), "two pictures of one size");
    let colours = one.iter().zip(other).enumerate().filter(|(place, _)| place % 4 != 3);
    let sum: u64 = colours.map(|(_, (a, b))| u64::from(a.abs_diff(*b))).sum();
    sum as f64 / (one.len() / 4 * 3) as f64
}
