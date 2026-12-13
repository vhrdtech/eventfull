//! `frame-index [FILE]`: how fast `eventfull_ffmpeg`'s packet scan indexes a long variable-rate video.
//!
//! Without FILE it writes a synthetic four-hour 720p recording to a scratch folder: frames of 1, 1 and 2 sixtieths of
//! a second, a keyframe every two seconds, two B-frames, a cut every ten seconds, a tone. A FILE that does not exist
//! is written first and kept, so a second run measures only the scan. It prints the frames, keyframes and the time.

use std::path::Path;
use std::time::Instant;

use eventfull_ffmpeg::synth::{self, Recording};
use eventfull_picture::FrameIndex;
use exact_units::Millis;

/// Four hours.
const LENGTH: Millis<i64> = Millis::new(4 * 3600 * 1000);

/// Four hours of 720p at a variable rate with sound.
fn long() -> Recording {
    Recording {
        width: 1280,
        height: 720,
        length: LENGTH,
        fps: 60,
        gop: 80,
        cuts: (1..LENGTH.get() / 10_000).map(|s| Millis::new(s * 10_000)).collect(),
        jump: None,
        audio: true,
        b_frames: 2,
        stamp: false,
        durations: vec![1, 1, 2],
    }
}

pub fn run(file: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let scratch = tempfile::tempdir()?;
    let path = file.map_or_else(|| scratch.path().join("4h-720p-vfr.mp4"), Path::to_owned);
    if !path.exists() {
        let t = Instant::now();
        synth::write(&path, &long())?;
        println!("wrote {} in {:.1} s", path.display(), t.elapsed().as_secs_f64());
    }
    println!("{}", eventfull_ffmpeg::runtime());
    let size = std::fs::metadata(&path)?.len();
    let t = Instant::now();
    let index = eventfull_ffmpeg::scan(&path)?;
    let took = t.elapsed().as_secs_f64();
    let frames = index.len();
    let keyframes = index.to_list().frames().iter().filter(|f| f.keyframe).count();
    let length = index.frame(frames.saturating_sub(1)).map_or(0.0, |f| f.span.end().0 as f64 / 1e9);
    println!(
        "{}: {frames} frames, {keyframes} keyframes, {length:.0} s, {:.1} MB indexed in {took:.2} s: {:.0} frames/s, {:.0}x real time",
        path.display(),
        size as f64 / 1e6,
        frames as f64 / took.max(1e-9),
        length / took.max(1e-9),
    );
    Ok(())
}
