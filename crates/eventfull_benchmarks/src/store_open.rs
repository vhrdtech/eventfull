//! `store-open [SCRATCH]`: what a reader of a project file pays to open it while another writer records hours of
//! video into it, on one hour and on four hours of 60 fps: [Store::open_read] against [ProjectFile::read_id].
//!
//! For each length it writes a synthetic stream to a run in SCRATCH that stays open, its writer held as a recording
//! holds it: an IDR picture every two seconds, two B-frames between references, packets of `PAYLOAD` bytes (default
//! 512). Then, the page cache warm from the write, it times an open to read (every entry and run read, the run being
//! written followed), the id read from the file's start, and an open to read again once the run is closed.

use std::time::Instant;

use eventfull_packets::synth::{Faults, Stream};
use eventfull_packets::{KEYS, PACKETS, PacketWriter};
use eventfull_store::{CloseAs, Follow, ProjectFile, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
use exact_units::Magnitude;

use crate::packet_index::defs;
use crate::series_ingest::record;

/// Hours of the runs.
const HOURS: [u64; 2] = [1, 4];
/// Runs of each open, the median printed.
const REPS: usize = 5;

/// The median of `REPS` runs of `f`, in milliseconds.
fn median_ms(mut f: impl FnMut() -> Result<(), Box<dyn std::error::Error>>) -> Result<f64, Box<dyn std::error::Error>> {
    let mut ms = Vec::with_capacity(REPS);
    for _ in 0..REPS {
        let t = Instant::now();
        f()?;
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    Ok(ms[REPS / 2])
}

/// The size of the project file at `path` and of its stream files, in bytes.
fn bytes_on_disk(path: &std::path::Path) -> Result<u64, Box<dyn std::error::Error>> {
    let mut bytes = std::fs::metadata(path)?.len();
    let files = eventfull_store::layout::files_dir(path);
    if files.exists() {
        for e in std::fs::read_dir(files)? {
            bytes += e?.metadata()?.len();
        }
    }
    Ok(bytes)
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let payload = std::env::var("PAYLOAD").ok().map(|p| p.parse()).transpose()?.unwrap_or(512);
    for hours in HOURS {
        let dir = tempfile::tempdir_in(scratch)?;
        let path = dir.path().join("project.wwp");
        let frames = hours * 3600 * 60;
        let stream = Stream {
            frames,
            fps: 60,
            gop: 120,
            b_frames: 2,
            faults: Faults::default(),
            seed: 1,
        };
        let t = Instant::now();
        let store = Store::open(&path, StoreOptions::deterministic())?;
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
        store.project().flush()?;
        let written_s = t.elapsed().as_secs_f64();
        let mb = bytes_on_disk(&path)? as f64 / 1e6;
        let follow = || Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh);
        let open_ms = median_ms(|| {
            drop(follow()?);
            Ok(())
        })?;
        let id_ms = median_ms(|| {
            std::hint::black_box(ProjectFile::read_id(&path)?);
            Ok(())
        })?;
        pw.finish()?;
        drop(pw);
        w.close(CloseAs::Closed)?;
        let closed_ms = median_ms(|| {
            drop(follow()?);
            Ok(())
        })?;
        println!(
            "== {hours} h at 60 fps, {frames} packets of {payload} bytes, {mb:.0} MB, written in {written_s:.1} s: while written open_read {open_ms:.1} ms, read_id {id_ms:.3} ms; closed open_read {closed_ms:.1} ms"
        );
    }
    Ok(())
}
