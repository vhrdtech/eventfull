//! `packet-seek [SCRATCH]`: a seek of a run's packet tracks as a decoder's source ([TapePackets], TL-124), on one
//! hour and on six hours of 60 fps, so a cost that grows with the recording shows.
//!
//! For each length it writes a synthetic stream to a closed run in SCRATCH: an IDR picture every two seconds, two
//! B-frames between references, packets of `PAYLOAD` bytes (default 512). Then, on one source opened once, it seeks to
//! ticks spread over the run, each seek and the packets up to the first one timed: what a player's or a detector's
//! seek pays before the decoder gets a packet.

use std::time::{Duration, Instant};

use eventfull_ffmpeg::PacketSource;
use eventfull_packets::TrackIds;
use eventfull_packets::synth::Stream;
use eventfull_packets_ffmpeg::TapePackets;
use eventfull_time::Tick;

use crate::packet_index::{defs, written};

/// Seeks timed on one source.
const SEEKS: u64 = 500;
/// The runs' lengths.
const SPANS: [Duration; 2] = [Duration::from_hours(1), Duration::from_hours(6)];

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let payload = std::env::var("PAYLOAD").ok().map(|p| p.parse()).transpose()?.unwrap_or(512);
    for span in SPANS {
        let hours = span.as_secs() / 3600;
        let dir = tempfile::tempdir_in(scratch)?;
        let frames = span.as_secs() * 60;
        let stream = Stream { b_frames: 2, seed: 1, ..Stream::at_fps(frames, 60, 120) };
        let t = Instant::now();
        let (store, run) = written(dir.path(), &stream, payload)?;
        let defs = defs();
        let ids = TrackIds { packets: defs.packets_id(), keys: defs.keys_id() };
        let written_s = t.elapsed().as_secs_f64();
        let mut source = TapePackets::open(store, run, &[ids])?;
        let end = i64::try_from(frames)? * 1_000_000_000 / 60;
        let mut us: Vec<f64> = (0..SEEKS)
            .map(|k| {
                // spread over the run, never in step with its groups
                let at = Tick(end / i64::try_from(SEEKS).expect("small") * i64::try_from(k).expect("small") + 7_777_777);
                let t = Instant::now();
                source.seek(at).expect("the seek");
                let next = source.next().expect("a packet after the seek");
                let us = t.elapsed().as_secs_f64() * 1e6;
                assert!(!matches!(next, eventfull_ffmpeg::Next::End), "a packet at {}", at.0);
                us
            })
            .collect();
        us.sort_by(f64::total_cmp);
        let at = |p: usize| us[(us.len() * p / 100).min(us.len() - 1)];
        println!(
            "== {hours} h at 60 fps, {frames} packets of {payload} bytes, {} keys, written in {written_s:.1} s: seek to the first packet median {:.1} us, p99 {:.1} us, max {:.1} us",
            frames / 120,
            at(50),
            at(99),
            us[us.len() - 1]
        );
    }
    Ok(())
}
