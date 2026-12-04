//! A run's path read from the store: its x, y and heading series joined by tick.

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, PieceSources, Store, StoreError};
use eventfull_time::{ClockKey, Tick};
use ww_tape::{Element, TrackKindOwned};

use super::path::{XyPath, XyPathBuilder, XyPathError};
use crate::series::read::{RawBufs, visit_raw};

/// One value of a series track: the track, and the channel of its samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct XyChannel {
    /// The series track.
    pub track: TrackId,
    /// The channel, 0 for a track of one.
    pub channel: u16,
}

impl XyChannel {
    /// Channel 0 of `track`.
    pub fn of(track: TrackId) -> Self {
        Self { track, channel: 0 }
    }
}

/// The series a path is read from: x and y in world units, and a heading in radians from +x towards +y.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct XyTracks {
    /// World x.
    pub x: XyChannel,
    /// World y.
    pub y: XyChannel,
    /// The heading, if any.
    pub heading: Option<XyChannel>,
}

/// Why a path could not be read.
#[derive(Debug)]
pub enum XyError {
    /// The store failed a read.
    Store(StoreError),
    /// The run holds no series track of this id.
    NotSeries(TrackId),
    /// The track's samples have fewer channels.
    NoChannel(XyChannel),
    /// The track's samples are not real numbers: bits or complex values.
    Element(TrackId, Element),
    /// The track counts another clock than the view's.
    OtherClock {
        /// The track.
        track: TrackId,
        /// The clock it counts, None when the run does not define it.
        clock: Option<ClockKey>,
    },
    /// The samples' ticks do not ascend.
    Path(XyPathError),
}

impl core::fmt::Display for XyError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::NotSeries(t) => write!(f, "track {:016x} is no series track of the run", t.0),
            Self::NoChannel(c) => write!(f, "track {:016x} has no channel {}", c.track.0, c.channel),
            Self::Element(t, e) => write!(f, "track {:016x} holds {e:?} samples, not real numbers", t.0),
            Self::OtherClock { track, clock: Some(c) } => write!(f, "track {:016x} counts clock {}, not the view's", track.0, c.0),
            Self::OtherClock { track, clock: None } => write!(f, "track {:016x} counts a clock the run does not define", track.0),
            Self::Path(e) => write!(f, "path: {e}"),
        }
    }
}

impl core::error::Error for XyError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Path(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for XyError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<XyPathError> for XyError {
    fn from(e: XyPathError) -> Self {
        Self::Path(e)
    }
}

/// One channel's samples: their ticks and values, and where each stretch of the track starts among them.
#[derive(Debug, Default)]
struct Column {
    ticks: Vec<i64>,
    values: Vec<f64>,
    /// The first sample of each stretch.
    starts: Vec<usize>,
}

impl Column {
    /// The value at tick `t`, held from the last sample at or before it, from `at` on; moves `at` there.
    fn held(&self, t: i64, at: &mut usize) -> Option<f64> {
        while self.ticks.get(*at + 1).is_some_and(|n| *n <= t) {
            *at += 1;
        }
        (*self.ticks.get(*at)? <= t).then(|| self.values.get(*at).copied()).flatten()
    }
}

/// The path of run `run` from the series `tracks` names, its ticks on clock `clock`.
///
/// Each sample of x makes a point: y and the heading are held from their last samples at or before its tick, so series
/// at other rates join; an x sample before the first y sample makes none. The path is cut where x's stretches end: at
/// a gap or a restart of its series. Reading takes every sample once, about 20 bytes a sample of the path kept.
pub fn read_path(store: &Store, run: RunId, tracks: &XyTracks, clock: ClockKey) -> Result<XyPath, XyError> {
    let reader = store.read_run(run)?;
    let mut bufs = RawBufs::default();
    let mut column = |c: XyChannel| read_column(reader.chain_of(c.track), c, clock, &mut bufs);
    let x = column(tracks.x)?;
    let y = column(tracks.y)?;
    let heading = tracks.heading.map(&mut column).transpose()?;
    let mut b = XyPathBuilder::new(heading.is_some());
    let (mut at_y, mut at_h) = (0, 0);
    let mut next_start = x.starts.iter().peekable();
    for (i, (&t, &vx)) in x.ticks.iter().zip(&x.values).enumerate() {
        if next_start.next_if(|s| **s == i).is_some() {
            b.cut();
        }
        let Some(vy) = y.held(t, &mut at_y) else { continue };
        let h = heading.as_ref().and_then(|h| h.held(t, &mut at_h));
        b.push(Tick(t), vx, vy, h)?;
    }
    Ok(b.finish())
}

/// The runs of `store` that hold the series `tracks` names, closed or being written, in order of id: the current run
/// and the others a view draws as ghosts (TL-150).
pub fn runs_with(store: &Store, tracks: &XyTracks) -> Result<Vec<RunId>, XyError> {
    let snap = store.snapshot()?;
    let mut out = Vec::new();
    for run in snap.closed.iter().chain(snap.runs.keys()) {
        let d = store.described(*run)?;
        let has = |c: XyChannel| d.track_by_id(c.track).is_some();
        if has(tracks.x) && has(tracks.y) && tracks.heading.is_none_or(has) {
            out.push(*run);
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// Channel `c` of its track in `chain`, every sample, its ticks on `clock`.
fn read_column<P: PieceSources>(chain: &ChainReader<P>, c: XyChannel, clock: ClockKey, bufs: &mut RawBufs) -> Result<Column, XyError> {
    let d = chain.described();
    let def = d.track_by_id(c.track).ok_or(XyError::NotSeries(c.track))?;
    let (TrackKindOwned::Series(grid), ww_tape::ItemsOwned::Numbers { element, .. }) = (&def.kind, &def.items) else {
        return Err(XyError::NotSeries(c.track));
    };
    let element = element.element().ok_or(XyError::NotSeries(c.track))?;
    if element == Element::Bool || element.scalar() != element {
        return Err(XyError::Element(c.track, element));
    }
    let channels = grid.channels.0 as usize;
    let channel = usize::from(c.channel);
    if channel >= channels {
        return Err(XyError::NoChannel(c));
    }
    let counts = d.clocks.get(&def.clock.get()).map(eventfull_time::Clock::key);
    if counts != Some(clock) {
        return Err(XyError::OtherClock { track: c.track, clock: counts });
    }
    let (timeline, _) = chain.series_timeline(c.track)?;
    let period = timeline.period();
    let mut col = Column::default();
    for s in timeline.stretches() {
        col.starts.push(col.ticks.len());
        let scale = s.grid.scale.to_f64();
        let range = s.first_item.get()..s.end_item.get();
        visit_raw(chain, (c.track, element), range, bufs, &mut |first, values| {
            for (k, sample) in values.chunks(channels).enumerate() {
                let (Some(v), Some(t)) = (sample.get(channel), s.grid.tick(period, ww_tape::ItemNum::new(first + k as u64))) else {
                    continue;
                };
                col.ticks.push(t);
                col.values.push(v * scale);
            }
        })?;
    }
    Ok(col)
}
