//! One job traced on two hosts (CORE-28), each host's run on its own clock.
//!
//! Each run carries its map to the reference clock, the 1 ns [HOST] clock standing for UTC, as a tracer's runs on two
//! PCs synced by NTP do.
//!
//! [write_runs] writes a closed run per host, each with one events track of spans, the job's steps on that host:
//! [STEPS_A] on [HOST_A], [STEPS_B] on [HOST_B], given on the reference clock and written at the host ticks the
//! host's map takes there. Host A's clock is the reference's shifted, its tick 0 at [HOST_A_AT]; host B's runs [HOST_B_RATE]
//! slow from [HOST_B_AT]. Both runs are made current.

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, RunOptions, Store};
use eventfull_time::{At, Clock, ClockKey, ClockMap, MapSegment, Ratio64, Rounding, Tick};
use ww_tape::{DimensionOwned, ItemsOwned, TrackDefOwned, TrackKindOwned};

use crate::{HOST, SampleError, ns_clock, record};

/// Host A's 1 ns clock.
pub const HOST_A: ClockKey = ClockKey(0x0A0A);
/// Host B's 1 ns clock.
pub const HOST_B: ClockKey = ClockKey(0x0B0B);
/// The reference tick of host A's tick 0: its tick `t` is reference tick `t + HOST_A_AT`.
pub const HOST_A_AT: i64 = -250_000_000;
/// The reference tick of host B's tick 0.
pub const HOST_B_AT: i64 = -1_500_000_000;
/// Reference ticks per tick of host B: its crystal is 50 ppm slow, so its tick spans 1.00005 ns.
pub const HOST_B_RATE: (u64, u64) = (20_001, 20_000);
/// The bound of host B's map's error, ns: what NTP leaves.
pub const HOST_B_ERROR: u64 = 2_000;
/// The job's steps on host A, start and end on the reference clock.
pub const STEPS_A: [(i64, i64); 2] = [(100_000_000, 400_000_000), (900_000_000, 1_200_000_000)];
/// The job's steps on host B, start and end on the reference clock.
pub const STEPS_B: [(i64, i64); 1] = [(450_000_000, 850_000_000)];
/// The label of each host's track of steps.
pub const LABELS: [&str; 2] = ["pc-a.job", "pc-b.job"];

/// The nonce of [write_beats]'s run: another than the run of host B's steps has.
const BEATS_NONCE: u64 = 0x0BEA;

/// Host A's map to the reference clock: an exact offset.
pub fn map_a() -> ClockMap {
    ClockMap::offset(HOST_A, HOST, Tick(0), Tick(HOST_A_AT))
}

/// Host B's map to the reference clock: a drifting line with an error bound.
///
/// # Errors
///
/// None in practice: the constants make a valid map.
pub fn map_b() -> Result<ClockMap, SampleError> {
    let rate = Ratio64::new(HOST_B_RATE.0, HOST_B_RATE.1).ok_or(SampleError::Empty)?;
    let seg = MapSegment::new(Tick(0), None, Tick(HOST_B_AT), rate, HOST_B_ERROR).ok_or(SampleError::Empty)?;
    ClockMap::new(HOST_B, HOST, vec![seg]).map_err(|_refused| SampleError::Empty)
}

/// An events track of spans, `label`, on clock number `clock`.
fn track(label: &str, clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::MIN,
        key: ww_tape::track_key(0x7ace, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "host".into(), value: label.into() }],
        items: ItemsOwned::RawBytes,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Writes one host's closed run: its clock, the reference clock, its map, and its steps at the host ticks the map
/// takes them to, and makes it current. Answers the run and its track.
fn write_run(
    store: &Store,
    (clock, map): (&Clock, &ClockMap),
    (label, nonce): (&str, u64),
    steps: impl Iterator<Item = (i64, i64)>,
) -> Result<(RunId, TrackId), SampleError> {
    let back = map.inverse().map_err(|_one_way| SampleError::Empty)?;
    let on_host = |t: i64| {
        back.convert(At::new(HOST, Tick(t)), Rounding::NearestEven)
            .map(|m| m.at.tick)
            .map_err(|_unmapped| SampleError::Empty)
    };
    let steps = steps.map(|(start, end)| Ok((on_host(start)?, on_host(end)?)));
    write_ticks(store, (clock, map), (label, nonce), steps)
}

/// As [write_run], the steps in ticks of the run's own clock.
fn write_ticks(
    store: &Store,
    (clock, map): (&Clock, &ClockMap),
    (label, nonce): (&str, u64),
    steps: impl Iterator<Item = Result<(Tick, Tick), SampleError>>,
) -> Result<(RunId, TrackId), SampleError> {
    let options = RunOptions { nonce, ..RunOptions::deterministic() };
    let mut w = store.begin_run(&record(), options)?;
    let number = w.add_clock(clock)?;
    w.add_clock(&ns_clock()?)?;
    w.add_map(map)?;
    let def = track(label, number);
    let mut h = w.add_events_track(&def)?;
    for step in steps {
        let (start, end) = step?;
        h.push(start, end, 0, label.as_bytes())?;
    }
    drop(h);
    let run = w.close(CloseAs::Closed)?.id;
    store.set_current(run)?;
    Ok((run, track_def_id(&def)))
}

/// Writes host A's run, then host B's, into `store`; answers each one's track of steps.
///
/// # Errors
///
/// The store refused a run.
pub fn write_runs(store: &Store) -> Result<[TrackId; 2], SampleError> {
    let a = crate::clock(HOST_A, exact_units::Magnitude::pow10(9), "pc-a")?;
    let b = crate::clock(HOST_B, exact_units::Magnitude::pow10(9), "pc-b")?;
    let (_, ta) = write_run(store, (&a, &map_a()), (LABELS[0], HOST_A.0), STEPS_A.into_iter())?;
    let (_, tb) = write_run(store, (&b, &map_b()?), (LABELS[1], HOST_B.0), STEPS_B.into_iter())?;
    Ok([ta, tb])
}

/// Writes a third run, on host B's clock, into `store`: a track of `count` instants, the first at `from` of the
/// reference clock and each next one `every` ticks of it later.
///
/// # Errors
///
/// The store refused the run.
pub fn write_beats(store: &Store, (from, every): (i64, i64), count: usize) -> Result<TrackId, SampleError> {
    let b = crate::clock(HOST_B, exact_units::Magnitude::pow10(9), "pc-b")?;
    let beats = core::iter::successors(Some(from), |t| t.checked_add(every)).map(|t| (t, t)).take(count);
    let (_, track) = write_run(store, (&b, &map_b()?), ("pc-b.beats", BEATS_NONCE), beats)?;
    Ok(track)
}

/// The clock of [write_edges]'s run.
pub const EDGES: ClockKey = ClockKey(0x0ED6);

/// Writes a run on a clock that divides a tick of the reference clock into `parts`; answers the run and its track.
///
/// `parts` is 1000 for 1 ps and 1,000,000 for 1 fs; tick 0 is the reference's. The track has an instant at each of
/// `ticks`, in order, so that its lane has items between two ticks of a view on the reference clock.
///
/// # Errors
///
/// The store refused the run, or `parts` is 0.
pub fn write_edges(store: &Store, parts: u32, ticks: &[i64]) -> Result<(RunId, TrackId), SampleError> {
    let rate = Ratio64::new(1, u64::from(parts)).ok_or(SampleError::Empty)?;
    let per_second = exact_units::Magnitude::checked_ratio(1_000_000_000 * u64::from(parts), 1).map_err(|_refused| SampleError::Empty)?;
    let clock = crate::clock(EDGES, per_second, "scope")?;
    let segment = MapSegment::new(Tick(0), None, Tick(0), rate, 0).ok_or(SampleError::Empty)?;
    let map = ClockMap::new(EDGES, HOST, vec![segment]).map_err(|_refused| SampleError::Empty)?;
    let at = ticks.iter().map(|t| Ok((Tick(*t), Tick(*t))));
    write_ticks(store, (&clock, &map), ("scope.edges", EDGES.0), at)
}
