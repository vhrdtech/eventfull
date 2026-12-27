//! FFmpeg reads the films: another implementation of every part of them.

use std::path::Path;
use std::process::Command;

use eventfull_export_video::{Sound, Sounds, copy_with_mix};

use crate::scene::{RATE, SIZE, difference, film, film_and_growing, picture};

/// What `program` prints; `None`, said aloud, where the PC has it not.
fn run(program: &str, arguments: &[&str]) -> Option<Vec<u8>> {
    match Command::new(program).args(arguments).output() {
        Ok(output) => {
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{program}: {said}");
            assert_eq!(said, "", "{program} finds nothing wrong");
            Some(output.stdout)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipped: {program} missing");
            None
        }
        Err(error) => panic!("{program}: {error}"),
    }
}

fn probe(path: &Path, what: &str) -> Option<String> {
    let path = path.to_str().expect("a plain path");
    let printed = run("ffprobe", &["-v", "warning", "-show_entries", what, "-of", "csv=p=0", path])?;
    Some(String::from_utf8(printed).expect("text"))
}

/// The strength of `hertz` in the first second of a sound track.
fn strength(path: &Path, track: usize, hertz: f32) -> Option<f32> {
    let map = format!("0:a:{track}");
    let path = path.to_str().expect("a plain path");
    let raw = run("ffmpeg", &["-v", "warning", "-i", path, "-map", &map, "-ac", "1", "-f", "f32le", "-"])?;
    let samples: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).take(48_000).collect();
    let (mut sine, mut cosine) = (0.0, 0.0);
    for (at, sample) in samples.iter().enumerate() {
        let angle = at as f32 * hertz * std::f32::consts::TAU / 48_000.0;
        sine += sample * angle.sin();
        cosine += sample * angle.cos();
    }
    Some(sine.hypot(cosine) * 2.0 / samples.len() as f32)
}

#[test]
fn ffmpeg_decodes_every_frame() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("film.mp4");
    let (_, bytes) = film(3, Sounds::None);
    std::fs::write(&path, bytes).expect("written");
    let raw = run(
        "ffmpeg",
        &[
            "-v",
            "warning",
            "-i",
            path.to_str().expect("plain"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ],
    );
    let Some(raw) = raw else { return };
    let frames: Vec<&[u8]> = raw.chunks((SIZE[0] * SIZE[1] * 4) as usize).collect();
    assert_eq!(frames.len(), 3 * RATE as usize);
    for (number, frame) in frames.iter().enumerate().step_by(10) {
        let off = difference(frame, &picture(number as u32));
        assert!(off < 4.5, "frame {number} is off by {off:.2}");
    }
}

#[test]
fn ffmpeg_reads_the_colours_the_length_and_the_tracks() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("film.mp4");
    std::fs::write(&path, film(3, Sounds::Both).1).expect("written");
    let Some(streams) = probe(&path, "stream=codec_name,color_range,color_space,color_transfer,color_primaries") else {
        return;
    };
    assert_eq!(streams, "h264,tv,bt709,bt709,bt709\naac\naac\naac\n");
    assert_eq!(
        probe(&path, "stream_disposition=default").as_deref(),
        Some("1\n1\n0\n0\n"),
        "the mix alone is played"
    );
    let length: f64 = probe(&path, "format=duration").expect("asked before").trim().parse().expect("a number");
    assert!((length - 3.0).abs() < 0.03, "{length} s");
}

#[test]
fn the_first_track_has_both_sounds_and_the_others_one() {
    let folder = tempfile::tempdir().expect("a folder");
    let (path, copy) = (folder.path().join("film.mp4"), folder.path().join("copy.mp4"));
    let bytes = film(3, Sounds::Both).1;
    std::fs::write(&path, &bytes).expect("written");
    let mut to = std::fs::File::create(&copy).expect("a file");
    copy_with_mix(&mut std::io::Cursor::new(bytes), &mut to).expect("copied");
    for (file, track, wanted) in [
        (&path, 0, [true, true]),
        (&path, 1, [true, false]),
        (&path, 2, [false, true]),
        (&copy, 0, [true, true]),
    ] {
        for (hertz, wanted) in crate::scene::TONES.into_iter().zip(wanted) {
            let Some(strength) = strength(file, track, hertz) else { return };
            assert_eq!(strength > 0.2, wanted, "track {track} at {hertz} Hz: {strength}");
        }
    }
    assert_eq!(probe(&copy, "stream=codec_name").as_deref(), Some("h264\naac\n"));
}

#[test]
fn ffmpeg_plays_a_film_that_still_grows() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("film.part.mp4");
    std::fs::write(&path, film_and_growing(3, Sounds::One(Sound::Data)).2).expect("written");
    let Some(frames) = probe(&path, "packet=codec_type") else { return };
    assert!(frames.lines().filter(|line| *line == "video").count() >= 2 * RATE as usize, "{frames}");
}
