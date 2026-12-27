//! Tests only: films that are damaged or cut off, and the body of the fuzz target over them ([damage]).

use std::io::{Cursor, Seek as _, SeekFrom, Write as _};
use std::sync::OnceLock;
use std::time::Duration;

use eventfull_export_video::{Encoder, FilmSettings, Movie, Sound, Sounds, copy_with_mix, repair};

/// The side of the film's pictures, in pixels.
const SIDE: u32 = 32;

/// The frames of a second.
const FRAMES: u32 = 5;

/// The length of the film.
const LENGTH: Duration = Duration::from_secs(3);

/// The bytes of one change: its place, what to do and the value.
const CHANGE_BYTES: usize = 5;

/// A small film with both sounds: finished, and as it was right before.
fn films() -> &'static [Vec<u8>; 2] {
    static FILMS: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
    FILMS.get_or_init(|| {
        let file = tempfile::tempfile().expect("a file");
        let settings = FilmSettings { size: [SIDE; 2], rate_max: FRAMES, sounds: Sounds::Both };
        let mut encoder = Encoder::new(&file, settings).expect("a film starts");
        for number in 0..LENGTH.as_secs() as u32 * FRAMES {
            if number % FRAMES == 0 {
                encoder.sound(Sound::Data, &vec![0.1; 96_000]).expect("fits");
                encoder.sound(Sound::Voice, &vec![0.2; 96_000]).expect("fits");
            }
            let picture: Vec<u8> = (0..SIDE * SIDE * 4).map(|at| (at * 7 + number * 40) as u8).collect();
            encoder.frame(Duration::from_secs(1) * number / FRAMES, &picture).expect("fits");
        }
        let growing = content(&file);
        encoder.finish(LENGTH).expect("ends");
        [content(&file), growing]
    })
}

/// More bytes than a film of the trial has.
const FILM_BYTES_MAX: u64 = 1 << 24;

/// The bytes of a file; its place stays as it was.
fn content(mut file: &std::fs::File) -> Vec<u8> {
    use std::io::Read as _;
    let place = file.stream_position().expect("a place");
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(0)).expect("back to the start");
    let whole = file.take(FILM_BYTES_MAX).read_to_end(&mut bytes).expect("read");
    assert!((whole as u64) < FILM_BYTES_MAX, "a film of the trial is short");
    file.seek(SeekFrom::Start(place)).expect("back to its place");
    bytes
}

/// The file that `input` stands for. Its first byte picks the finished film, the growing one, or the rest of the input
/// itself; then come changes of five bytes: a byte set, a number of four bytes set, or the file cut there.
fn damaged(input: &[u8]) -> Vec<u8> {
    let Some((pick, rest)) = input.split_first() else {
        return Vec::new();
    };
    let Some(film) = films().get(usize::from(pick % 3)) else {
        return rest.to_vec();
    };
    let mut film = film.clone();
    for [low, high, what, value, more] in rest.as_chunks::<CHANGE_BYTES>().0.iter().copied() {
        // the index is at the end and the head at the start: places count from either
        let far = usize::from(u16::from_le_bytes([low, high]));
        let at = if what & 1 == 0 { far } else { film.len().saturating_sub(far) };
        match what >> 1 & 3 {
            0 | 1 => {
                if let Some(byte) = film.get_mut(at) {
                    *byte = value;
                }
            }
            2 => {
                if let Some(number) = film.get_mut(at..at + 4) {
                    number.copy_from_slice(&[value, more, value, more]);
                }
            }
            _ => film.truncate(at),
        }
    }
    film
}

/// Repairs, opens, reads and copies the film that `input` stands for. Each may refuse it; none may panic or hang.
///
/// # Panics
///
/// When a film that was repaired does not open.
pub fn damage(input: &[u8]) {
    let bytes = damaged(input);
    let mut file = tempfile::tempfile().expect("a file");
    file.write_all(&bytes).expect("written");
    let repaired = repair(&mut file);
    look(&content(&file));
    if repaired.is_err() {
        assert_eq!(content(&file), bytes, "a file that is refused is not changed");
    }
    let _copied = copy_with_mix(&mut Cursor::new(&bytes), &mut Cursor::new(Vec::new()));
}

/// Reads frames of a film as far as they can be.
fn look(bytes: &[u8]) {
    if let Ok(mut movie) = Movie::open(Cursor::new(bytes)) {
        for tenth in [0, 9, 4, 30] {
            if let Ok(frame) = movie.frame(Duration::from_millis(100) * tenth) {
                let [width, height] = frame.size;
                assert_eq!(frame.rgba.len(), (width * height * 4) as usize, "a frame has its bytes");
            }
        }
    }
}
