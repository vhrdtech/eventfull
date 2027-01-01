//! A tumbling body's orientation in every form a track holds one (TL-389): a series of a quaternion's four numbers, items of
//! a struct, and a series for each of three angles.
//!
//! All tell the same turn at a tick: [turn_at].

use std::ops::Range;

use eventfull_core::{ClockSpan, RunId, TickSpan, TrackId};
use eventfull_datagen::attitude::{self, Attitude, tumble, tumble_angles};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, EventsOptions, RunOptions, SeriesChain, Store};
use eventfull_time::{Clock, ClockMap, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::SerializeShrinkWrapOwned;
use ww_tape::{DimensionOwned, Element, Ends, EventsDef, ItemsOwned, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat};

use crate::{Item, SampleError, ns_clock, record};

/// Samples a second of the series.
pub const RATE_HZ: u32 = 100;
/// The samples of each series, 10 s of them.
pub const SAMPLES: u32 = 1000;
/// The items of the struct, one every 500 ms.
pub const ITEMS: u16 = 20;
/// The ticks of the 1 ns clock between two items, and those of the whole tumble.
const ITEM_TICKS: i64 = 500_000_000;
const SPAN_TICKS: i64 = 10_000_000_000;
/// The label of the series of x, y, z and w, in that order, without names.
pub const QUATERNION_LABEL: &str = "imu.quaternion";
/// The label of the track of [Attitude] items.
pub const ITEMS_LABEL: &str = "imu.attitude";
/// The labels of the angles' series, in radians: about X, then Y, then Z, axes that stay.
pub const ANGLE_LABELS: [&str; 3] = ["body.roll", "body.pitch", "body.yaw"];

/// The share of the tumble done at `tick` of the 1 ns clock.
#[expect(clippy::cast_precision_loss, reason = "seconds of a sample")]
fn share(tick: i64) -> f64 {
    tick as f64 / SPAN_TICKS as f64
}

/// The turn at `tick` of the 1 ns clock, w first, from the body's axes to the world's.
pub fn turn_at(tick: i64) -> [f64; 4] {
    tumble(share(tick))
}

/// The ticks of the series' samples.
fn sample_ticks() -> impl Iterator<Item = i64> {
    (0..i64::from(SAMPLES)).map(|i| i * 1_000_000_000 / i64::from(RATE_HZ))
}

/// The samples of [QUATERNION_LABEL], four numbers each.
#[expect(clippy::cast_possible_truncation, reason = "stored as f32")]
pub fn quaternions() -> Vec<f32> {
    let xyzw = |[w, x, y, z]: [f64; 4]| [x, y, z, w].map(|p| p as f32);
    sample_ticks().flat_map(|t| xyzw(turn_at(t))).collect()
}

/// The samples of the angle `k` of [ANGLE_LABELS].
#[expect(clippy::cast_possible_truncation, reason = "stored as f32")]
pub fn angles(k: usize) -> Vec<f32> {
    sample_ticks().filter_map(|t| tumble_angles(share(t)).get(k).map(|a| *a as f32)).collect()
}

/// The items of [ITEMS_LABEL].
///
/// # Errors
///
/// An item does not encode.
pub fn items() -> Result<Vec<Item>, SampleError> {
    let item = |seq: u16| {
        let at = i64::from(seq) * ITEM_TICKS;
        let payload = Attitude::new(seq, turn_at(at)).to_ww_bytes_owned().map_err(SampleError::Bytes)?;
        Ok(Item { start: Tick(at), end: Tick(at), flags: 0, payload })
    };
    (0..ITEMS).map(item).collect()
}

/// The definition of the track of [items] on clock number `clock`.
pub fn items_def(clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(2),
        key: ww_tape::track_key(0x5a3e, &[ww_tape::Segment::Name(ITEMS_LABEL)]),
        dimensions: body(),
        items: ItemsOwned::ShrinkWrap(attitude::type_ref()),
        label: ITEMS_LABEL.into(),
        repeat: TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        ..crate::frames::frames_def(clock)
    }
}

/// What the tracks are of: one body.
fn body() -> Vec<DimensionOwned> {
    vec![DimensionOwned { name: "body".into(), value: "probe".into() }]
}

/// The tracks [write_attitude] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttitudeTracks {
    pub run: RunId,
    /// [QUATERNION_LABEL].
    pub quaternion: TrackId,
    /// [ITEMS_LABEL].
    pub items: TrackId,
    /// [ANGLE_LABELS].
    pub angles: [TrackId; 3],
}

/// Writes a closed run of the tumble to `store`, on its 1 ns clock from tick 0, and puts it on the timeline.
///
/// # Errors
///
/// The store refused the run.
pub fn write_attitude(store: &Store) -> Result<AttitudeTracks, SampleError> {
    write_attitude_on(store, &ns_clock()?, None)
}

/// The items [write_attitude_late] writes after all others.
pub const LATE_ITEMS: Range<u16> = 4..8;

/// [write_attitude] with [LATE_ITEMS] of the struct past the reorder window: they lie in the run's backfill run.
///
/// # Errors
///
/// The store refused the run.
pub fn write_attitude_late(store: &Store) -> Result<AttitudeTracks, SampleError> {
    write(store, &ns_clock()?, None, LATE_ITEMS)
}

/// Writes a closed run of the tumble to `store` as [write_attitude] does, on `clock` from its tick 0, with `map`, the
/// clock's place on [HOST](crate::HOST), where it has one.
///
/// # Errors
///
/// The store refused the run, or an item starts between two ticks of `clock`.
pub fn write_attitude_on(store: &Store, clock: &Clock, map: Option<&ClockMap>) -> Result<AttitudeTracks, SampleError> {
    write(store, clock, map, 0..0)
}

fn write(store: &Store, clock: &Clock, map: Option<&ClockMap>, late: Range<u16>) -> Result<AttitudeTracks, SampleError> {
    let key = clock.key();
    let (n, d) = clock.ticks_per_second().ok_or(SampleError::Empty)?.parts();
    let per_second = d.checked_mul(u64::from(RATE_HZ)).ok_or(SampleError::Empty)?;
    let period = Ratio64::new(n, per_second).ok_or(SampleError::Empty)?;
    let mut options = RunOptions::deterministic();
    options.bundles.push((attitude::HASH.to_vec(), attitude::bundle()));
    let mut made_by = record();
    "attitude".clone_into(&mut made_by.producer.id);
    let mut run = store.begin_run(&made_by, options)?;
    let clock = run.add_clock(clock)?;
    if let Some(map) = map {
        run.add_clock(&ns_clock()?)?;
        run.add_map(map)?;
    }
    let at = |ns: Tick| {
        let ticks = i128::from(ns.0) * i128::from(n);
        let per_tick = i128::from(d) * 1_000_000_000;
        let whole = (ticks % per_tick == 0).then(|| i64::try_from(ticks / per_tick).ok()).flatten();
        whole.map(Tick).ok_or(SampleError::Empty)
    };

    let mut series = |number: u32, label: &str, channels: usize, samples: &[f32]| -> Result<TrackId, SampleError> {
        let mut def = crate::series::def(label, clock, (channels, Element::F32), period, Magnitude::ONE)?;
        def.number = TrackNum::new(number);
        def.dimensions = body();
        run.add_series_track(&def, Tick(0), None, SeriesChain::Own)?.push_samples(samples)?;
        Ok(track_def_id(&def))
    };
    let quaternion = series(1, QUATERNION_LABEL, 4, &quaternions())?;
    let mut turned = [TrackId(0); 3];
    for (k, (id, label)) in turned.iter_mut().zip(ANGLE_LABELS).enumerate() {
        *id = series(k as u32 + 3, label, 1, &angles(k))?;
    }
    let def = items_def(clock);
    // an item is final as it comes, so one that starts before it is late
    let window = (!late.is_empty()).then_some(0);
    let mut track = run.add_events_track_with(&def, EventsOptions { window, ..EventsOptions::default() })?;
    let (late, own): (Vec<_>, Vec<_>) = (0u16..).zip(items()?).partition(|(seq, _)| late.contains(seq));
    for (_, item) in own.into_iter().chain(late) {
        track.push(at(item.start)?, at(item.end)?, item.flags, &item.payload)?;
    }
    drop(track);
    let run = run.close(CloseAs::Closed)?.id;
    let tracks = AttitudeTracks { run, quaternion, items: track_def_id(&def), angles: turned };
    let [roll, pitch, yaw] = tracks.angles;
    let span = TickSpan::new(Tick(0), at(Tick(SPAN_TICKS))?).ok_or(SampleError::Empty)?;
    let all = [quaternion, tracks.items, roll, pitch, yaw];
    store.put(run, &all, Some(ClockSpan { clock: key, span }), Aborted::Refuse)?;
    Ok(tracks)
}
