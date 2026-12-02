//! `packet-index [SCRATCH]`: a video packet track's frame index, read on demand from its keys (TL-125) against a
//! scan of every packet, on one hour of 60 fps.
//!
//! It writes a synthetic stream to a run in SCRATCH: an IDR picture every two seconds, two B-frames between
//! references, packets of `PAYLOAD` bytes (default 4096, about 2 Mbit/s). Then, each timed on an index opened anew,
//! the page cache warm from the write:
//! - the scan: every packet placed, what a seek past the scan's front waits for; its first frame: one group;
//! - on demand: open (the keys, the frames after the last key), open to the first frame, open to a seek at the middle;
//! - seeks on one open index: the frame at a tick spread over the hour, each group read once, and the same again kept.

use std::sync::Arc;
use std::time::Instant;

use eventfull_core::RunId;
use eventfull_packets::synth::{Faults, Stream};
use eventfull_packets::{KEYS, PACKETS, PacketTrackDefs, PacketTrackSpec, PacketWriter, TapeFrames, TrackFile, TrackIds};
use eventfull_picture::FrameIndex;
use eventfull_store::{CloseAs, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;

use crate::series_ingest::record;

/// One hour at 60 fps.
const FRAMES: u64 = 3600 * 60;
/// Seeks timed on one open index.
const SEEKS: u64 = 500;
/// Runs of each open, the median printed.
const REPS: usize = 5;

/// The video track's definitions.
pub(crate) fn defs() -> PacketTrackDefs {
    PacketTrackDefs::new(&PacketTrackSpec {
        number: 1,
        keys_number: Some(2),
        clock: 1,
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name("video")]),
        label: "src.video".to_owned(),
        dimensions: Vec::new(),
    })
}

/// The stream written to a closed run of a store under `dir`.
pub(crate) fn written(dir: &std::path::Path, stream: &Stream, payload: usize) -> Result<(Arc<Store>, RunId), Box<dyn std::error::Error>> {
    let store = Arc::new(Store::open(&dir.join("project.wwp"), StoreOptions::deterministic())?);
    let mut w = store.begin_run(&record(125), RunOptions::deterministic())?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(0x3ed1a),
        ClockOrigin::MediaStart,
        Rate::new(Magnitude::pow10(9)),
        "media".into(),
    )?)?;
    let defs = defs();
    let packets = w.add_events_track_with(&defs.packets, PACKETS)?;
    let keys = defs.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS)).transpose()?;
    let mut pw = PacketWriter::new(w.id(), packets, keys);
    stream.write(&mut pw, payload)?;
    pw.finish()?;
    drop(pw);
    let run = w.id();
    w.close(CloseAs::Closed)?;
    Ok((store, run))
}

/// The median of `REPS` runs of `f`, in milliseconds.
fn median_ms(mut f: impl FnMut()) -> f64 {
    let mut ms: Vec<f64> = (0..REPS)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    ms[REPS / 2]
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let payload = std::env::var("PAYLOAD").ok().map(|p| p.parse()).transpose()?.unwrap_or(4096);
    let dir = tempfile::tempdir_in(scratch)?;
    let stream = Stream {
        frames: FRAMES,
        fps: 60,
        gop: 120,
        b_frames: 2,
        faults: Faults::default(),
        seed: 1,
    };
    let t = Instant::now();
    let (store, run) = written(dir.path(), &stream, payload)?;
    let defs = defs();
    let ids = TrackIds { packets: defs.packets_id(), keys: defs.keys_id() };
    let stream_file =
        eventfull_store::layout::stream_file(&eventfull_store::layout::files_dir(&dir.path().join("project.wwp")), run, ids.packets);
    println!(
        "== frame index of one hour at 60 fps: {FRAMES} packets of {payload} bytes ({:.0} MB), an IDR picture every 2 s, written in {:.1} s",
        std::fs::metadata(&stream_file)?.len() as f64 / 1e6,
        t.elapsed().as_secs_f64()
    );
    let open = || TapeFrames::open(Arc::clone(&store), run, ids).expect("the index opens");
    let scan = |ended: bool| {
        let mut file = TrackFile::open(&store, run, ids.packets).expect("the track");
        eventfull_packets::synth::scan(&mut file, ended).expect("the scan")
    };
    let whole = scan(true);
    let index = open();
    assert_eq!(index.len(), whole.len(), "the index and the scan hold the same frames");
    let mid = whole.frame(whole.len() / 2).expect("a middle frame").span.start();
    println!(
        "scan of every packet (a seek at a tick waits for the scan to reach it): {:8.1} ms",
        median_ms(|| _ = scan(true))
    );
    println!("on demand, open:                                      {:8.2} ms", median_ms(|| _ = open()));
    println!(
        "on demand, open to the first frame:                   {:8.2} ms",
        median_ms(|| _ = open().frame(0).expect("a first frame"))
    );
    println!(
        "on demand, open to a seek at the middle:              {:8.2} ms",
        median_ms(|| {
            let i = open();
            let o = i.ordinal_at(mid).expect("a frame at the middle");
            _ = i.frame(o).expect("the frame");
        })
    );
    let end = whole.frame(whole.len() - 1).expect("a last frame").span.end().0;
    let ticks: Vec<Tick> = (0..SEEKS)
        .map(|k| Tick(end / i64::try_from(SEEKS).expect("small") * i64::try_from(k).expect("small")))
        .collect();
    let index = open();
    let seek = |index: &TapeFrames| {
        let t = Instant::now();
        for &at in &ticks {
            let o = index.ordinal_at(at).expect("a frame");
            assert_eq!(Some(o), whole.ordinal_at(at), "the frame at {}", at.0);
            _ = index.frame(o).expect("the frame");
        }
        t.elapsed().as_secs_f64() * 1e6 / SEEKS as f64
    };
    println!("on demand, a seek spread over the hour, group read:   {:8.1} us", seek(&index));
    let near: Vec<Tick> = ticks.iter().take(4).copied().collect();
    let t = Instant::now();
    for _ in 0..SEEKS / 4 {
        for &at in &near {
            _ = index.frame(index.ordinal_at(at).expect("a frame"));
        }
    }
    println!(
        "on demand, a seek in a group kept:                    {:8.2} us",
        t.elapsed().as_secs_f64() * 1e6 / SEEKS as f64
    );
    Ok(())
}
