//! A film whose program crashed, at any byte.

use std::fs::File;
use std::io::{Cursor, Read as _, Seek as _, SeekFrom, Write as _};
use std::time::Duration;

use eventfull_export_video::{Movie, Repaired, Sound, Sounds, VideoError, repair};

use crate::scene::{at, difference, film, film_and_growing, picture};

fn file_of(bytes: &[u8]) -> File {
    let mut file = tempfile::tempfile().expect("a file");
    file.write_all(bytes).expect("written");
    file
}

fn content(file: &mut File) -> Vec<u8> {
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(0)).expect("back to the start");
    file.read_to_end(&mut bytes).expect("read");
    bytes
}

/// Where each box of the file starts, and its type.
fn boxes(bytes: &[u8]) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
        found.push((at, String::from_utf8_lossy(&bytes[at + 4..at + 8]).into_owned()));
        at += size as usize;
    }
    found
}

#[test]
fn a_file_cut_anywhere_keeps_its_full_seconds() {
    let (_, _, growing) = film_and_growing(4, Sounds::One(Sound::Data));
    let boxes = boxes(&growing);
    let ends: Vec<usize> = boxes
        .iter()
        .skip_while(|(_, kind)| kind != "moof")
        .filter(|(_, kind)| kind == "moof")
        .map(|(at, _)| *at)
        .skip(1)
        .chain([growing.len()])
        .collect();
    assert!(ends.len() >= 3, "a fragment a second: {boxes:?}");
    // around every border, and steps in between
    let near = boxes.iter().flat_map(|(at, _)| at.saturating_sub(2)..=at + 17);
    let cuts = near.chain((0..growing.len()).step_by(growing.len() / 60)).chain([growing.len()]);
    for cut in cuts.filter(|cut| *cut <= growing.len()) {
        let full = ends.iter().filter(|end| **end <= cut).count() as u64;
        let mut file = file_of(&growing[..cut]);
        match repair(&mut file) {
            Ok(Repaired::Finished { length, .. }) => {
                assert_eq!(length.as_secs(), full, "cut at {cut}");
                let mut movie = Movie::open(Cursor::new(content(&mut file))).expect("it opens");
                assert_eq!(movie.length(), length, "cut at {cut}");
                let last = movie.frame(length).expect("its last frame is read");
                let off = difference(&last.rgba, &picture(full as u32 * 30 - 1));
                assert!(off < 4.0, "cut at {cut}: the last frame is off by {off:.2}");
            }
            Err(VideoError::Damaged(_)) => {
                assert_eq!(full, 0, "cut at {cut}: a full second is lost");
                assert_eq!(content(&mut file), &growing[..cut], "a file that is not repaired is not changed");
            }
            other => panic!("cut at {cut}: {other:?}"),
        }
    }
}

#[test]
fn a_finished_film_is_left_as_it_is() {
    let (_, bytes) = film(2, Sounds::Both);
    let mut file = file_of(&bytes);
    assert_eq!(repair(&mut file).expect("looked at"), Repaired::Whole);
    assert_eq!(content(&mut file), bytes);
}

#[test]
fn a_crash_while_the_film_is_finished_loses_nothing() {
    let (_, bytes, growing) = film_and_growing(3, Sounds::One(Sound::Data));
    // the index is behind the film, the start is not written yet
    let mut torn = bytes;
    let head = boxes(&growing).iter().find(|(_, kind)| kind == "moov").expect("the tracks are described").0;
    torn[..head].copy_from_slice(&growing[..head]);
    let mut file = file_of(&torn);
    let repaired = repair(&mut file).expect("repaired");
    assert!(
        matches!(repaired, Repaired::Finished { length, .. } if length == Duration::from_secs(3)),
        "{repaired:?}"
    );
    let mut movie = Movie::open(Cursor::new(content(&mut file))).expect("it opens");
    assert!(difference(&movie.frame(at(89)).expect("read").rgba, &picture(89)) < 4.0, "its last frame is there");
}

#[test]
fn a_file_that_is_no_film_is_refused() {
    for bytes in [&b""[..], b"hello", &[0; 4096], b"\0\0\0\x10ftypisom\0\0\0\0"] {
        assert!(repair(&mut file_of(bytes)).is_err());
        assert!(Movie::open(Cursor::new(bytes)).is_err());
    }
}
