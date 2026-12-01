//! `media-read [FILE]`: how fast `eventfull_ffmpeg`'s range reader decodes every frame of a video, on the CPU (one
//! thread, then one a core) and on each GPU decoder that opens on this PC.
//!
//! Without FILE it writes a synthetic 1080p60 H.264 recording: twenty seconds, a cut each second, two B-frames, each
//! frame stamped. It prints frames per second and the factor over real time: above 1 a player keeps up.

use std::path::Path;
use std::time::{Duration, Instant};

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_ffmpeg::{DecodeThreads, FfmpegError, VideoOptions, VideoReader, devices};
use eventfull_picture::{FrameShape, HwDecode, Step};
use eventfull_time::{Tick, TickSpan};
use exact_units::Millis;

/// How one read of a whole video went.
struct Measured {
    decode: HwDecode,
    threads: DecodeThreads,
    frames: u64,
    size: (u32, u32),
    length: Duration,
    took: Duration,
}

/// Twenty seconds at 1080p60, a cut each second, two B-frames, each frame stamped.
fn busy() -> Recording {
    Recording {
        width: 1920,
        height: 1080,
        length: Millis::new(20_000),
        fps: 60,
        gop: 120,
        cuts: (1..20).map(|s| Millis::new(s * 1_000)).collect(),
        jump: None,
        audio: false,
        b_frames: 2,
        stamp: true,
        durations: Vec::new(),
    }
}

/// Read every frame of the video at `path` at its own size, lent without a copy, decoded on `decode` only, with
/// `threads` on the CPU.
fn read_all(path: &Path, decode: HwDecode, threads: DecodeThreads) -> Result<Measured, FfmpegError> {
    let started = Instant::now();
    let mut reader = VideoReader::open(path, VideoOptions::only(decode).with_threads(threads))?;
    let info = *reader.info();
    let length = info.length.map_or(i64::MAX, |l| l.0.max(0));
    let span = TickSpan::new(Tick(0), Tick(length)).expect("a length is not negative");
    let mut frames = reader.frames(span, FrameShape::Planes, Step::Every)?;
    let mut count = 0;
    while frames.next_frame()?.is_some() {
        count += 1;
    }
    Ok(Measured {
        decode: info.decode,
        threads,
        frames: count,
        size: (info.width, info.height),
        length: Duration::from_nanos(u64::try_from(length).unwrap_or(0)),
        took: started.elapsed(),
    })
}

pub fn run(file: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let scratch = tempfile::tempdir()?;
    let path = if let Some(file) = file {
        file.to_owned()
    } else {
        let path = scratch.path().join("1080p60.mp4");
        let t = Instant::now();
        synth::write(&path, &busy())?;
        println!("wrote {} in {:.1} s", path.display(), t.elapsed().as_secs_f64());
        path
    };
    println!("{}", eventfull_ffmpeg::runtime());
    let cpu = [
        (HwDecode::Software, DecodeThreads::ONE),
        (HwDecode::Software, DecodeThreads::count(0)),
    ];
    let gpus = devices().into_iter().filter(|d| *d != HwDecode::Software).map(|d| (d, DecodeThreads::ONE));
    for (decode, threads) in cpu.into_iter().chain(gpus) {
        let m = read_all(&path, decode, threads)?;
        let secs = m.took.as_secs_f64().max(1e-9);
        let threads = match (m.decode, m.threads.count) {
            (HwDecode::Software, 0) => ", a thread a core".to_owned(),
            (HwDecode::Software, 1) => ", one thread".to_owned(),
            (HwDecode::Software, n) => format!(", {n} threads"),
            _ => String::new(),
        };
        println!(
            "{:?}{threads}: {} frames of {}x{} in {:.2} s: {:.0} fps, {:.1}x real time",
            m.decode,
            m.frames,
            m.size.0,
            m.size.1,
            secs,
            m.frames as f64 / secs,
            m.length.as_secs_f64() / secs
        );
    }
    Ok(())
}
