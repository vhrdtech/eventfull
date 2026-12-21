//! Tracks of the lane kinds [SampleStore::new](crate::store::SampleStore::new) lacks, for the page of jumps along
//! every kind (TL-297): a state, spans with gaps and overlaps, and a series with a stretch missing.

use eventfull_core::TrackId;
use eventfull_store::describe::track_def_id;
use eventfull_store::{RunWriter, SeriesChain};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, Ends, EventsDef, ItemsOwned, TrackDefOwned, TrackKindOwned, TrackRepeat};

use crate::store::{numbered, triangle};
use crate::{SampleError, def};

/// Nanoseconds in a millisecond.
const MS: i64 = 1_000_000;
/// The state track's changes: when each begins, in milliseconds, and its name.
pub const MODES: [(i64, &str); 6] = [
    (0, "idle"),
    (180, "ramp"),
    (420, "run"),
    (1_100, "fault"),
    (1_180, "idle"),
    (1_600, "run"),
];
/// The spans, start and end in milliseconds: the third lies within the second.
pub const SPANS_MS: [(i64, i64); 6] = [(100, 220), (400, 900), (520, 610), (1_000, 1_050), (1_300, 1_550), (1_700, 1_950)];
/// Samples of the broken series before its gap, at 1 kHz: up to 0.6 s.
pub const BEFORE_GAP: usize = 600;
/// The tick its samples go on at: 1.2 s.
pub const AFTER_GAP: Tick = Tick(1_200 * MS);

/// Writes `machine.mode`, `job.steps` and `tank.level` into `w`'s run on its 1 ns clock `number`; answers their ids.
pub(crate) fn write(w: &mut RunWriter, number: u32) -> Result<Vec<TrackId>, SampleError> {
    let mode = numbered(
        TrackDefOwned {
            repeat: TrackRepeat::STATE,
            items: ItemsOwned::RawBytes,
            kind: TrackKindOwned::Events(EventsDef::INSTANTS),
            ..def("machine.mode", number)
        },
        30,
    );
    let mut m = w.add_events_track(&mode)?;
    for (at, name) in MODES {
        m.push(Tick(at * MS), Tick(at * MS), 0, name.as_bytes())?;
    }
    drop(m);
    let steps = numbered(
        TrackDefOwned {
            items: ItemsOwned::RawBytes,
            kind: TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: false }),
            ..def("job.steps", number)
        },
        31,
    );
    let mut s = w.add_events_track(&steps)?;
    for (start, end) in SPANS_MS {
        s.push(Tick(start * MS), Tick(end * MS), 0, b"step")?;
    }
    drop(s);
    let period = Ratio64::new(1_000_000, 1).ok_or(SampleError::Empty)?;
    let level = numbered(crate::series::def("tank.level", number, (1, Element::I16), period, Magnitude::pow10(-3))?, 32);
    let mut l = w.add_series_track(&level, Tick(0), None, SeriesChain::Own)?;
    let samples: Vec<i16> = (0..2 * BEFORE_GAP).map(triangle).collect();
    let (before, after) = samples.split_at(BEFORE_GAP);
    l.push_samples(before)?;
    l.gap(AFTER_GAP)?;
    l.push_samples(after)?;
    drop(l);
    Ok(vec![track_def_id(&mode), track_def_id(&steps), track_def_id(&level)])
}
