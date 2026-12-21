//! `refresh-cost [SCRATCH]`: what a live view pays per refresh and per frame as its run grows (CORE-199).
//!
//! A run grows round by round: [EVENTS] items of an events track, [PUTS] puts of a state track and [SAMPLES] samples
//! of an i16 series with summaries, all in the project file, sealed and flushed each round. A reader held across the
//! rounds refreshes after each one, then reads what the lanes read in a frame: the series timeline and [COLUMNS]
//! columns over the whole track, the last [SHOWN] items of the events track and of the state track's lane, and
//! the state at the end. Printed at growing lengths: the medians of the refresh and of the frame over the rounds since
//! the line before, and what the reader's caches took per refresh ([eventfull_store::ReaderWork]). Flat columns: the
//! cost follows what a round added, not the length of the run.

use std::time::{Duration, Instant};

use eventfull_core::TrackId;
use eventfull_store::{CloseAs, ReaderWork, RunOptions, RunReader, SeriesChain, SeriesColumns};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use ww_tape::{Codec, Element, SampleShape};

use crate::timing::{median, ms};

/// Items of the events track a round adds.
const EVENTS: i64 = 1000;
/// Puts of the state track a round adds.
const PUTS: i64 = 20;
/// Samples of the series a round adds.
const SAMPLES: usize = 8192;
/// Rounds in all.
const ROUNDS: i64 = 2000;
/// The rounds after which a line is printed.
const LINES: [i64; 6] = [20, 100, 250, 500, 1000, 2000];
/// Items a lane shows of each events track.
const SHOWN: u64 = 200;
/// Columns a zoomed-out series lane draws over the whole track.
const COLUMNS: usize = 1600;
/// Ticks between two items of the events track; a put every `EVENTS / PUTS` items.
const STEP: i64 = 1000;

/// The tracks of the run.
struct Ids {
    events: TrackId,
    state: TrackId,
    series: TrackId,
}

/// A frame's reads of `r` after `rounds` rounds: what the lanes over the three tracks read, the series' columns into
/// `columns`. The time of each lane: the series, the events track, the state track.
fn frame(r: &RunReader, ids: &Ids, rounds: i64, columns: &mut SeriesColumns) -> Result<[Duration; 3], Box<dyn std::error::Error>> {
    let c = &r.events;
    let samples = u64::try_from(rounds)? * SAMPLES as u64;
    let t = Instant::now();
    c.series_timeline(ids.series)?;
    c.series_columns_into(ids.series, 0..samples, COLUMNS, columns)?;
    let mut times = [t.elapsed(); 3];
    for (id, time) in [(ids.events, 1), (ids.state, 2)] {
        let t = Instant::now();
        let lane = c.event_reads(id)?;
        let n = lane.len();
        for o in n.saturating_sub(SHOWN)..n {
            lane.get(o)?.ok_or("an item the lane counts")?;
        }
        if id == ids.state {
            c.state_at(id, Tick(rounds * EVENTS * STEP))?.ok_or("a state track")?;
        }
        *times.get_mut(time).expect("a time per lane") = t.elapsed();
    }
    Ok(times)
}

/// One printed line: the rounds so far, the medians of `refreshes` and of each lane's `frames`, what the caches took
/// per refresh.
fn line(rounds: i64, refreshes: &[Duration], frames: &[[Duration; 3]], work: ReaderWork) {
    let per = |n: u64| n as f64 / refreshes.len().max(1) as f64;
    let lane = |k: usize| ms(median(frames.iter().map(|f| *f.get(k).expect("a time per lane"))));
    println!(
        "{rounds:>6} rounds {:>9} items {:>8} puts {:>9} samples | refresh {:>6.3} ms | frame: series {:>6.3} events \
         {:>6.3} state {:>6.3} ms | per refresh: series {:>4.1} listed {:>4.1} grid {:>4.1} state {:>5.1}",
        rounds * EVENTS,
        rounds * PUTS,
        rounds * i64::try_from(SAMPLES).expect("a round's samples fit an i64"),
        ms(median(refreshes.iter().copied())),
        lane(0),
        lane(1),
        lane(2),
        per(work.series_taken),
        per(work.listed),
        per(work.grid_listed),
        per(work.state_ordered),
    );
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let mut o = RunOptions::deterministic();
    o.sync = ww_tape::SyncPolicy::None;
    let mut w = crate::run_file::create(dir.path(), &crate::series_ingest::record(3), o)?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let events_def = crate::store_live::events_def(1);
    let state_def = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        items: ww_tape::ItemsOwned::RawBytes,
        ..crate::relations::def(2, "mode", vec![])
    };
    let series_def = ww_tape::TrackDefOwned {
        number: ww_tape::TrackNum::new(3),
        ..crate::series_ingest::def(SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16)), true)
    };
    let ids = Ids {
        events: eventfull_store::describe::track_def_id(&events_def),
        state: eventfull_store::describe::track_def_id(&state_def),
        series: eventfull_store::describe::track_def_id(&series_def),
    };
    let mut events = w.add_events_track(&events_def)?;
    let mut state = w.add_events_track(&state_def)?;
    let mut series = w.add_series_track(&series_def, Tick(0), Some(Codec::RAW), SeriesChain::Shared)?;
    let samples = crate::series_ingest::noise_i16(SAMPLES);
    let mut r = None;
    let mut columns = SeriesColumns::default();
    let (mut refreshes, mut frames) = (Vec::new(), Vec::new());
    let mut since = ReaderWork::default();
    println!(
        "== refresh-cost: a round adds {EVENTS} items, {PUTS} puts and {SAMPLES} samples; a held reader refreshes, then \
         reads a frame"
    );
    for round in 0..ROUNDS {
        for k in round * EVENTS..(round + 1) * EVENTS {
            events.push(Tick(k * STEP), Tick(k * STEP), 0, &k.to_le_bytes())?;
            if k % (EVENTS / PUTS) == 0 {
                state.push(Tick(k * STEP), Tick(k * STEP), 0, &(k / 7).to_le_bytes())?;
            }
        }
        series.push_samples(&samples)?;
        events.seal()?;
        state.seal()?;
        series.seal()?;
        w.seal_all()?;
        w.project().flush()?;
        if r.is_none() {
            // the first round opens the reader the others refresh
            let opened = crate::run_file::open(dir.path(), w.id())?;
            since = opened.events.work();
            r = Some(opened);
        }
        let held = r.as_mut().expect("the first round opened the reader");
        let t = Instant::now();
        held.events.refresh()?;
        refreshes.push(t.elapsed());
        frames.push(frame(held, &ids, round + 1, &mut columns)?);
        let rounds = round + 1;
        if LINES.contains(&rounds) {
            let now = held.events.work();
            line(rounds, &refreshes, &frames, now.since(&since));
            (since, refreshes, frames) = (now, Vec::new(), Vec::new());
        }
    }
    drop((events, state, series));
    w.close(CloseAs::Closed)?;
    Ok(())
}
