//! Tracks of the lane kinds [SampleStore::new](crate::store::SampleStore::new) lacks, for the page of jumps along
//! every kind (TL-297): a state, spans with gaps and overlaps, and a series with a stretch missing.

use eventfull_core::TrackId;
use eventfull_store::describe::track_def_id;
use eventfull_store::{RunWriter, SeriesChain};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, Ends, EventsDef, ItemsOwned, TrackDefOwned, TrackKindOwned, TrackRepeat};

use crate::store::{Extras, SampleStore, numbered, triangle};
use crate::{SampleError, def};

/// The tick `t` milliseconds after the clock's origin.
const fn ms(t: i64) -> Tick {
    Tick(t * 1_000_000)
}

/// The state track's changes: when each begins, and its name.
pub const MODES: [(Tick, &str); 6] = [
    (ms(0), "idle"),
    (ms(180), "ramp"),
    (ms(420), "run"),
    (ms(1_100), "fault"),
    (ms(1_180), "idle"),
    (ms(1_600), "run"),
];
/// The spans, each one's start and end: the third lies within the second.
pub const SPANS: [(Tick, Tick); 6] = [
    (ms(100), ms(220)),
    (ms(400), ms(900)),
    (ms(520), ms(610)),
    (ms(1_000), ms(1_050)),
    (ms(1_300), ms(1_550)),
    (ms(1_700), ms(1_950)),
];
/// Samples of the broken series before its gap, at 1 kHz: up to 0.6 s.
pub const BEFORE_GAP: usize = 600;
/// The tick its samples go on at: 1.2 s.
pub const AFTER_GAP: Tick = ms(1_200);

impl SampleStore {
    /// A lane of every kind (TL-297): [Self::with_media_clock], [Self::with_device_clock] and [Self::with_spectrogram]
    /// in one, and `machine.mode`, `job.steps` and `tank.level` of this module last in [Self::more].
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn with_every_kind(seed: u64) -> Result<Self, SampleError> {
        let extras = Extras {
            media_clock: true,
            device_clock: true,
            spectrogram: true,
            kinds: true,
            ..Extras::default()
        };
        Self::build(seed, extras, None)
    }
}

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
        m.push(at, at, 0, name.as_bytes())?;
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
    for (start, end) in SPANS {
        s.push(start, end, 0, b"step")?;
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
