//! `store-open [SCRATCH]`: what a reader of a project file pays to open it while another writer records hours of
//! video into it, on one hour and on four hours of 60 fps: [Store::open_read] against [ProjectFile::read_id].
//!
//! For each length it writes a synthetic stream to a run in SCRATCH that stays open, its writer held as a recording
//! holds it: an IDR picture every two seconds, two B-frames between references, packets of `PAYLOAD` bytes (default
//! 512). Then, the page cache warm from the write, it times an open to read (every entry and run read, the run being
//! written followed), the id read from the file's start, and an open to read again once the run is closed.
//!
//! Then the same run is written by a child process that is killed before it closes the run, as a writer that dies
//! leaves it: an open to read, an open to write (which recovers the run), and an open to read after that.

use std::io::BufRead;
use std::path::Path;
use std::time::{Duration, Instant};

use eventfull_packets::synth::Stream;
use eventfull_packets::{KEYS, PACKETS, PacketWriter};
use eventfull_store::{CloseAs, Follow, ProjectFile, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
use exact_units::Magnitude;

use crate::packet_index::defs;
use crate::series_ingest::record;
use crate::timing::ms;

/// The runs' lengths.
const SPANS: [Duration; 2] = [Duration::from_hours(1), Duration::from_hours(4)];
/// Runs of each open, the median printed.
const REPS: usize = 5;

/// The median of `REPS` runs of `f`.
fn median(mut f: impl FnMut() -> Result<(), Box<dyn std::error::Error>>) -> Result<Duration, Box<dyn std::error::Error>> {
    let mut times = Vec::with_capacity(REPS);
    for _ in 0..REPS {
        let t = Instant::now();
        f()?;
        times.push(t.elapsed());
    }
    times.sort();
    Ok(times[REPS / 2])
}

/// The size of the project file at `path` and of its stream files, in bytes.
pub(crate) fn bytes_on_disk(path: &std::path::Path) -> Result<u64, Box<dyn std::error::Error>> {
    let mut bytes = std::fs::metadata(path)?.len();
    let files = eventfull_store::layout::files_dir(path);
    if files.exists() {
        for e in std::fs::read_dir(files)? {
            bytes += e?.metadata()?.len();
        }
    }
    Ok(bytes)
}

/// The synthetic stream of `span` at 60 fps.
fn stream(span: Duration) -> Stream {
    Stream {
        b_frames: 2,
        seed: 1,
        ..Stream::at_fps(span.as_secs() * 60, 60, 120)
    }
}

/// The packets' bytes, `PAYLOAD` or 512.
fn payload() -> Result<usize, Box<dyn std::error::Error>> {
    Ok(std::env::var("PAYLOAD").ok().map(|p| p.parse()).transpose()?.unwrap_or(512))
}

/// A store at `path` with `span` of packets written to a run left open, and the run's writers.
fn written(path: &Path, span: Duration, payload: usize) -> Result<(Store, StoreWriter, PacketWriter), Box<dyn std::error::Error>> {
    let store = Store::open(path, StoreOptions::deterministic())?;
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
    stream(span).write(&mut pw, payload)?;
    store.project().flush()?;
    Ok((store, w, pw))
}

/// An open to read of the store at `path`, closed again.
fn open_read(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    drop(Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh)?);
    Ok(())
}

/// `store-open-write PROJECT`: the project opened to write and closed again, twice, as a service opens a store it
/// keeps. The open writes a session into the file: give it a copy.
pub fn write(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(path);
    for _ in 0..2 {
        let t = Instant::now();
        let store = Store::open(path, StoreOptions::deterministic())?;
        let open_ms = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        store.close()?;
        println!("== open to write {open_ms:.1} ms, close {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }
    Ok(())
}

/// `store-open-writer PATH HOURS`: the child of [run] that writes `HOURS` of packets to a run at PATH, says so on
/// its output and waits, the run open, to be killed.
pub fn writer(path: &str, hours: &str) -> Result<(), Box<dyn std::error::Error>> {
    let held = written(Path::new(path), Duration::from_hours(hours.parse()?), payload()?)?;
    #[expect(clippy::print_stdout, reason = "the line the parent waits for")]
    {
        println!("written");
    }
    std::thread::sleep(Duration::from_secs(3600));
    drop(held);
    Ok(())
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let payload = payload()?;
    for span in SPANS {
        let hours = span.as_secs() / 3600;
        let dir = tempfile::tempdir_in(scratch)?;
        let path = dir.path().join("project.wwp");
        let frames = stream(span).frames;
        let t = Instant::now();
        let (_store, mut w, mut pw) = written(&path, span, payload)?;
        let written_s = t.elapsed().as_secs_f64();
        let mb = bytes_on_disk(&path)? as f64 / 1e6;
        let open_ms = ms(median(|| open_read(&path))?);
        let id_ms = ms(median(|| {
            std::hint::black_box(ProjectFile::read_id(&path)?);
            Ok(())
        })?);
        pw.finish()?;
        drop(pw);
        w.close(CloseAs::Closed)?;
        let closed_ms = ms(median(|| open_read(&path))?);
        println!(
            "== {hours} h at 60 fps, {frames} packets of {payload} bytes, {mb:.0} MB, written in {written_s:.1} s: while written open_read {open_ms:.1} ms, read_id {id_ms:.3} ms; closed open_read {closed_ms:.1} ms"
        );

        let dir = tempfile::tempdir_in(scratch)?;
        let path = dir.path().join("project.wwp");
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .args(["store-open-writer", path.to_str().ok_or("a UTF-8 path")?, &hours.to_string()])
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().ok_or("the child's output")?).read_line(&mut line)?;
        child.kill()?;
        child.wait()?;
        let killed_ms = ms(median(|| open_read(&path))?);
        let t = Instant::now();
        drop(Store::open(&path, StoreOptions::deterministic())?);
        let recover_ms = t.elapsed().as_secs_f64() * 1e3;
        let recovered_ms = ms(median(|| open_read(&path))?);
        println!(
            "   writer killed: open_read {killed_ms:.1} ms; open to write, recovering the run, {recover_ms:.1} ms; open_read after {recovered_ms:.1} ms"
        );
    }
    Ok(())
}

/// `store-open-runs SCRATCH RUNS`: what the count of a project's runs costs a reader, whatever their size. It writes
/// RUNS closed runs to a project in SCRATCH, each of ten seconds of packets, then times an open to read and the open
/// of every run's reader, twice: the first reads the project file's index, the second finds it kept.
pub fn many(scratch: &str, runs: &str) -> Result<(), Box<dyn std::error::Error>> {
    let count: u64 = runs.parse()?;
    let dir = tempfile::tempdir_in(scratch)?;
    let path = dir.path().join("project.wwp");
    let t = Instant::now();
    {
        let store = Store::open(&path, StoreOptions::deterministic())?;
        let defs = defs();
        for n in 0..count {
            let mut w = store.begin_run(&record(n), RunOptions::deterministic())?;
            w.add_clock(&Clock::with_tick_resolution(
                ClockKey(0x3ed1a),
                ClockOrigin::MediaStart,
                Rate::new(Magnitude::pow10(9)),
                "media".into(),
            )?)?;
            let packets = w.add_events_track_with(&defs.packets, PACKETS)?;
            let keys = defs.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS)).transpose()?;
            let mut pw = PacketWriter::new(w.id(), packets, keys);
            Stream { frames: 600, ..stream(Duration::from_hours(1)) }.write(&mut pw, 512)?;
            pw.finish()?;
            drop(pw);
            w.close(CloseAs::Closed)?;
        }
    }
    let written_s = t.elapsed().as_secs_f64();
    let mb = std::fs::metadata(&path)?.len() as f64 / 1e6;
    let open_ms = ms(median(|| open_read(&path))?);
    let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh)?;
    let ids: Vec<_> = ProjectFile::read_state(&path)?.runs.keys().copied().collect();
    let every = || -> Result<f64, Box<dyn std::error::Error>> {
        let t = Instant::now();
        for id in &ids {
            drop(store.read_run(*id)?);
        }
        Ok(t.elapsed().as_secs_f64() * 1e3)
    };
    let first_ms = every()?;
    let again_ms = every()?;
    let per_run = again_ms / count as f64;
    println!(
        "== {count} runs written in {written_s:.1} s, project file {mb:.0} MB: open_read {open_ms:.1} ms; every run opened {first_ms:.1} ms, again {again_ms:.1} ms ({per_run:.2} ms a run)"
    );
    Ok(())
}

/// `store-open-file PROJECT`: the runs of the project file at PROJECT, closed or not, and what an open to read of it
/// costs, file by file: each file walked as the follower walks it, then the whole open.
pub fn file(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(path);
    let t = Instant::now();
    let state = ProjectFile::read_state(path)?;
    println!("== entries read in {:.1} ms: {} runs", t.elapsed().as_secs_f64() * 1e3, state.runs.len());
    let files = eventfull_store::layout::files_dir(path);
    for (id, run) in &state.runs {
        let name = eventfull_store::layout::run_name(id);
        let open = run.last_closed.is_none_or(|closed| closed < run.opened);
        let streams: u64 = std::fs::read_dir(&files)
            .map(|d| {
                d.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().starts_with(&name))
                    .filter_map(|e| e.metadata().ok())
                    .map(|m| m.len())
                    .sum()
            })
            .unwrap_or(0);
        println!(
            "   run {name}: {} closes {} recovered {} aborted {} removed {} tracks {}, stream files {:.0} MB",
            if open { "OPEN" } else { "closed" },
            run.closes,
            run.recovered,
            run.aborted,
            run.removed,
            run.tracks.len(),
            streams as f64 / 1e6
        );
    }
    let mut walked = vec![path.to_path_buf()];
    if let Ok(d) = std::fs::read_dir(&files) {
        let mut streams: Vec<_> = d
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "wwt"))
            .collect();
        streams.sort();
        walked.extend(streams);
    }
    for file in &walked {
        let t = Instant::now();
        let options = ww_tape_fs::follow::FollowOptions {
            start: ww_tape_fs::follow::FollowStart::First,
            poll: ww_tape_fs::follow::POLL_DEFAULT,
            tapes: ww_tape::PieceTapes::One,
        };
        let mut chain = ww_tape_fs::follow::ChainFollower::new(file, options)?;
        let (mut blocks, mut bytes, mut failed) = (0u64, 0u64, 0u64);
        loop {
            match chain.try_next() {
                Ok(Some(f)) => {
                    blocks += 1;
                    bytes += f.block.block().bytes().len() as u64;
                }
                Ok(None) => break,
                // the block is handed out next; any other error comes again at every call
                Err(ww_tape_fs::follow::FollowError::Definitions { .. }) => failed += 1,
                Err(e) => return Err(e.into()),
            }
        }
        println!(
            "   walk {}: {blocks} blocks, {:.0} MB, {failed} failed, {:.1} ms",
            file.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
            bytes as f64 / 1e6,
            t.elapsed().as_secs_f64() * 1e3
        );
    }
    let t = Instant::now();
    let files_open = eventfull_store::OpenFiles::new(eventfull_store::OPEN_FILES_MAX);
    let reader = eventfull_store::ChainReader::open(
        eventfull_store::PieceFiles::new(vec![path.to_path_buf()], files_open),
        eventfull_store::ReadMode::Prefix,
    )?;
    println!("== the project file read as one chain in {:.1} ms:", t.elapsed().as_secs_f64() * 1e3);
    for i in reader.pieces().first()..reader.pieces().end() {
        if let Some(p) = reader.piece_info(i) {
            println!(
                "   piece {i}: {:.0} MB to {:.0} MB, closed {}, tail {}",
                p.start as f64 / 1e6,
                p.end as f64 / 1e6,
                p.close.is_some(),
                p.tail.is_some()
            );
        }
    }
    drop(reader);
    let t = Instant::now();
    let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh)?;
    let start = store.follow_start().map_or_else(|| "its first block".to_owned(), |at| format!("byte {at}"));
    println!("== open_read {:.1} ms, the walk from {start}", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    drop(Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh)?);
    println!("   open_read again, the project file's index kept, {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    let timeline = store.timeline()?;
    let tracks: Vec<_> = timeline.tracks().collect();
    println!("   timeline {:.1} ms, {} tracks", t.elapsed().as_secs_f64() * 1e3, tracks.len());
    let mut slowest: Vec<(f64, String)> = Vec::new();
    let t = Instant::now();
    for id in &tracks {
        let one = Instant::now();
        let track = timeline.track(*id)?;
        std::hint::black_box(track.current());
        slowest.push((one.elapsed().as_secs_f64() * 1e3, format!("{id:?}")));
    }
    slowest.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("   every track and its current results {:.1} ms; slowest:", t.elapsed().as_secs_f64() * 1e3);
    for (ms, id) in slowest.iter().take(5) {
        println!("     {ms:.1} ms {id}");
    }
    let t = Instant::now();
    let again = store.timeline()?;
    for id in &tracks {
        std::hint::black_box(again.track(*id)?.current());
    }
    println!("   every track again, its runs kept open, {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    for id in ProjectFile::read_state(path)?.runs.keys() {
        std::hint::black_box(store.run_record(*id)?);
    }
    println!("   every run's record {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    let mut opens: Vec<(f64, String)> = Vec::new();
    let t = Instant::now();
    for id in ProjectFile::read_state(path)?.runs.keys() {
        let one = Instant::now();
        let held = store.read_run(*id);
        opens.push((
            one.elapsed().as_secs_f64() * 1e3,
            format!("{} {}", eventfull_store::layout::run_name(id), held.is_ok()),
        ));
    }
    opens.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("   every run read from the file {:.1} ms; slowest:", t.elapsed().as_secs_f64() * 1e3);
    for (ms, id) in opens.iter().take(5) {
        println!("     {ms:.1} ms {id}");
    }
    Ok(())
}
