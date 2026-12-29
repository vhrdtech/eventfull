//! `history [SCRATCH] [TABLE]`: costs that grow with a project's history (CORE-212, CORE-213, CORE-215).
//!
//! The first table, `removed`, opens a project of one file in which one run is shown, after [RUNS] runs more were
//! recorded, put and hidden, then again once a compact removed their bytes: the state read, and an open to write and
//! close. The second, `shown`, shows [PUTS] runs side by side on one track, each put over the one before, as a recording
//! cut into chunks leaves them: the layers of the track alone, the coverage of its timeline as the store keeps it, and
//! an open to write and close. The third, `followed`, opens a project to read ([Store::open_read]) whose [FOLLOWED]
//! runs name the types' bundle of the release that wrote them, [RELEASE_RUNS] runs a release, and takes its track
//! catalogue from nothing and again. The fourth, `asked`, asks for each track's coverage on a timeline of its own
//! (CORE-215).

use std::path::Path;
use std::time::{Duration, Instant};

use eventfull_core::{Actor, ActorId, CallOwned, ProjectId, ProjectModel, PutOwned, RunId, TrackId, TracksOwned};
use eventfull_store::{Aborted, Catalogue, CloseAs, Follow, ProjectFile, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, ClockSpan, Rate, Tick, TickSpan};
use exact_units::Magnitude;

use crate::series_ingest::record;
use crate::timing::ms;

/// Runs removed from the project.
const RUNS: [u64; 5] = [0, 1, 200, 400, 1600];
/// Puts of the track.
const PUTS: [u64; 5] = [100, 200, 400, 800, 1600];
/// Runs of the project opened to read.
const FOLLOWED: [u64; 4] = [200, 400, 800, 1600];
/// Runs and tracks of the project whose every track is asked for.
const ASKED_RUNS: [u64; 2] = [250, 1000];
const ASKED_TRACKS: u32 = 18;
/// Runs written by one release of the program, each naming the release's bundle of [BUNDLE_BYTES].
const RELEASE_RUNS: u64 = 25;
const BUNDLE_BYTES: usize = 48 << 10;
/// Runs of each case, the median printed.
const REPS: usize = 5;

/// The median of [REPS] runs of `f`.
fn median(mut f: impl FnMut() -> Result<(), Box<dyn std::error::Error>>) -> Result<Duration, Box<dyn std::error::Error>> {
    let timed = (0..REPS).map(|_| {
        let t = Instant::now();
        f().map(|()| t.elapsed())
    });
    let times: Vec<Duration> = timed.collect::<Result<_, _>>()?;
    Ok(crate::timing::median(times.into_iter()))
}

/// Items of each run.
const ITEMS: i64 = 100;

/// A closed run of seed `seed` with an item at each of [ITEMS] ticks from `from`, and its track.
fn write_run(store: &Store, seed: u64, from: i64) -> Result<(RunId, TrackId), Box<dyn std::error::Error>> {
    write_run_with(store, seed, from, RunOptions::deterministic())
}

/// [write_run] with `options`.
fn write_run_with(store: &Store, seed: u64, from: i64, options: RunOptions) -> Result<(RunId, TrackId), Box<dyn std::error::Error>> {
    let mut def = crate::store_overlap::track();
    // a file holds the bundles its tracks name
    if let (ww_tape::ItemsOwned::WireWeaver { bundle, .. }, Some((hash, _))) = (&mut def.items, options.bundles.first()) {
        bundle.clone_from(hash);
    }
    let mut w = store.begin_run(&record(seed), options)?;
    w.add_clock(&clock()?)?;
    let mut h = w.add_events_track(&def)?;
    for i in from..from + ITEMS {
        h.push(Tick(i), Tick(i), 0, &[0; 8])?;
    }
    let track = h.id();
    drop(h);
    let run = w.id();
    w.close(CloseAs::Closed)?;
    Ok((run, track))
}

fn clock() -> Result<Clock, Box<dyn std::error::Error>> {
    let rate = Rate::new(Magnitude::pow10(9));
    Ok(Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)
}

/// The [ITEMS] ticks from `from` on the runs' clock.
fn span(from: i64) -> Result<ClockSpan, Box<dyn std::error::Error>> {
    let span = TickSpan::new(Tick(from), Tick(from + ITEMS)).ok_or("a span")?;
    Ok(ClockSpan { clock: ClockKey(1), span })
}

/// The state read, an open to write and close of the store at `path`, each in milliseconds, and the file's KiB.
fn opens(path: &Path) -> Result<(f64, f64, u64), Box<dyn std::error::Error>> {
    let read = ms(median(|| ProjectFile::read_state(path).map(drop).map_err(Into::into))?);
    let open = ms(median(|| Ok(Store::open(path, StoreOptions::deterministic())?.close()?))?);
    Ok((read, open, std::fs::metadata(path)?.len() >> 10))
}

/// A project at `path` in which one run is shown, `n` more recorded, put and hidden before it.
fn make_removed(path: &Path, n: u64) -> Result<(), Box<dyn std::error::Error>> {
    let store = Store::open(path, StoreOptions::deterministic())?;
    for seed in 0..n {
        let (run, track) = write_run(&store, seed, 0)?;
        let put = store.put(run, &[track], None, Aborted::Refuse)?;
        store.withdraw(put, &[track])?;
        store.delete_run(run)?;
    }
    let (run, _) = write_run(&store, n, 0)?;
    store.set_current(run)?;
    Ok(store.close()?)
}

fn removed(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("| runs removed | read (ms) | open and close (ms) | file (KiB) | compacted: read (ms) | open and close (ms) | file (KiB) |");
    println!("|---:|---:|---:|---:|---:|---:|---:|");
    for n in RUNS {
        let dir = tempfile::tempdir_in(scratch)?;
        let path = crate::run_file::project_path(dir.path());
        make_removed(&path, n)?;
        let (read, open, kib) = opens(&path)?;
        let store = Store::open(&path, StoreOptions::deterministic())?;
        store.compact()?;
        store.close()?;
        let (read_c, open_c, kib_c) = opens(&path)?;
        println!("| {n} | {read:.2} | {open:.2} | {kib} | {read_c:.2} | {open_c:.2} | {kib_c} |");
    }
    Ok(())
}

/// The layers of one track under `n` puts, each over the one before, in milliseconds: the model alone.
fn layers(n: u64) -> Result<f64, Box<dyn std::error::Error>> {
    let mut m = ProjectModel::new(ProjectId([1; 16]));
    let actor = Actor { id: ActorId(1), session: 0 };
    let track = TrackId(5);
    let apply = |m: &mut ProjectModel, call| m.apply(Tick(0), actor, &call).map_err(|e| format!("{e:?}"));
    for i in 0..n {
        let run = RunId { record: [1; 16], nonce: i };
        apply(&mut m, CallOwned::Began(TracksOwned { run, tracks: vec![track] }))?;
        let range = Some(span(i.cast_signed() * ITEMS)?);
        let over = m.put_tops(track);
        apply(
            &mut m,
            CallOwned::Put(PutOwned {
                run,
                tracks: vec![track],
                range,
                over,
                from: None,
                withheld: false,
            }),
        )?;
    }
    let time = median(|| {
        std::hint::black_box(m.layers(track));
        Ok(())
    })?;
    Ok(ms(time))
}

fn shown(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("| puts shown | layers (ms) | timeline and coverage (ms) | open and close (ms) |");
    println!("|---:|---:|---:|---:|");
    for n in PUTS {
        let dir = tempfile::tempdir_in(scratch)?;
        let path = crate::run_file::project_path(dir.path());
        let store = Store::open(&path, StoreOptions::deterministic())?;
        let mut last = None;
        for seed in 0..n {
            let at = span(seed.cast_signed() * ITEMS)?;
            let (run, track) = write_run(&store, seed, at.span.start().0)?;
            store.put(run, &[track], Some(at), Aborted::Refuse)?;
            last = Some((track, at.span.end()));
        }
        let (track, end) = last.ok_or("a run")?;
        let whole = TickSpan::new(Tick(0), end).ok_or("a span")?;
        let coverage = median(|| {
            std::hint::black_box(store.timeline()?.coverage(track, whole)?);
            Ok(())
        })?;
        store.close()?;
        let (_, open, _) = opens(&path)?;
        println!("| {n} | {:.3} | {:.2} | {open:.2} |", layers(n)?, ms(coverage));
    }
    Ok(())
}

/// The options of a run of release `release`: its bundle, bytes made of its number.
fn options_of(release: u64) -> RunOptions {
    let words = (0..BUNDLE_BYTES as u64 / 8).map(|i| (i + 1).wrapping_mul(release + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let bytes: Vec<u8> = words.flat_map(u64::to_le_bytes).collect();
    let hash = ww_self::signature::api_hash(&bytes).to_vec();
    let mut options = RunOptions::deterministic();
    options.bundles.push((hash, bytes));
    options
}

/// A project at `path` of `n` runs side by side, [RELEASE_RUNS] of each release.
fn make_followed(path: &Path, n: u64) -> Result<(), Box<dyn std::error::Error>> {
    let store = Store::open(path, StoreOptions::deterministic())?;
    for seed in 0..n {
        let at = span(seed.cast_signed() * ITEMS)?;
        let (run, track) = write_run_with(&store, seed, at.span.start().0, options_of(seed / RELEASE_RUNS))?;
        store.put(run, &[track], Some(at), Aborted::Refuse)?;
    }
    Ok(store.close()?)
}

fn followed(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("| runs | open to read (ms) | catalogue from nothing (ms) | catalogue without news (ms) | walk from (KiB) | file (KiB) |");
    println!("|---:|---:|---:|---:|---:|---:|");
    for n in FOLLOWED {
        let dir = tempfile::tempdir_in(scratch)?;
        let path = crate::run_file::project_path(dir.path());
        make_followed(&path, n)?;
        let open = || Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh);
        // the first open reads the file's index, which the process keeps
        let first = Instant::now();
        let start = open()?.follow_start().map_or(0, |at| at >> 10);
        let first = ms(first.elapsed());
        let again = ms(median(|| Ok(open().map(drop)?))?);
        let mut fresh = Vec::with_capacity(REPS);
        let mut same = Vec::with_capacity(REPS);
        for _ in 0..REPS {
            let store = open()?;
            let mut catalogue = Catalogue::new();
            let t = Instant::now();
            catalogue.refresh(&store, &[])?;
            fresh.push(t.elapsed());
            let t = Instant::now();
            catalogue.refresh(&store, &[])?;
            same.push(t.elapsed());
        }
        let [fresh, same] = [fresh, same].map(|t| ms(crate::timing::median(t.into_iter())));
        let kib = std::fs::metadata(&path)?.len() >> 10;
        println!("| {n} | {first:.1}, again {again:.1} | {fresh:.1} | {same:.3} | {start} | {kib} |");
    }
    Ok(())
}

/// Each track's coverage asked of a timeline of its own, as a view of [ASKED_TRACKS] lanes asks them, the first time and
/// again, over [ASKED_RUNS] runs side by side.
fn asked(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("| runs | tracks | a timeline (ms) | every track's coverage, first (ms) | again (ms) |");
    println!("|---:|---:|---:|---:|---:|");
    for n in ASKED_RUNS {
        let dir = tempfile::tempdir_in(scratch)?;
        let path = crate::run_file::project_path(dir.path());
        let store = Store::open(&path, StoreOptions::deterministic())?;
        let mut tracks = Vec::new();
        for seed in 0..n {
            let at = span(seed.cast_signed() * ITEMS)?;
            let mut w = store.begin_run(&record(seed), RunOptions::deterministic())?;
            w.add_clock(&clock()?)?;
            let run = w.id();
            tracks.clear();
            for t in 0..ASKED_TRACKS {
                let mut def = crate::store_overlap::track();
                def.key = ww_tape::track_key(t.into(), &[]);
                def.number = ww_tape::TrackNum::new(t + 1);
                let mut h = w.add_events_track(&def)?;
                h.push(at.span.start(), at.span.start(), 0, &[0; 8])?;
                tracks.push(h.id());
            }
            w.close(CloseAs::Closed)?;
            store.put(run, &tracks, Some(at), Aborted::Refuse)?;
        }
        store.close()?;
        let whole = TickSpan::new(Tick(0), span(n.cast_signed() * ITEMS)?.span.start()).ok_or("a span")?;
        let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh)?;
        let ask = || -> Result<f64, Box<dyn std::error::Error>> {
            let t = Instant::now();
            for track in &tracks {
                std::hint::black_box(store.timeline()?.coverage(*track, whole)?);
            }
            Ok(ms(t.elapsed()))
        };
        let (first, again) = (ask()?, ask()?);
        let one = ms(median(|| Ok(store.timeline().map(drop)?))?);
        println!("| {n} | {ASKED_TRACKS} | {one:.2} | {first:.1} | {again:.2} |");
    }
    Ok(())
}

/// The tables, or the one named `only`.
pub(crate) fn run(scratch: &str, only: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    type Table = fn(&str) -> Result<(), Box<dyn std::error::Error>>;
    let tables: [(&str, Table); 4] = [("removed", removed), ("shown", shown), ("followed", followed), ("asked", asked)];
    if only.is_some_and(|o| tables.iter().all(|(name, _)| *name != o)) {
        return Err("history: a table is removed, shown, followed or asked".into());
    }
    for (_, table) in tables.iter().filter(|(name, _)| only.is_none_or(|o| o == *name)) {
        table(scratch)?;
        println!();
    }
    Ok(())
}
