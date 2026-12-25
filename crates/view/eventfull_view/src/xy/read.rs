//! A run's path read from the store: its x, y and heading series joined by tick.

use eventfull_core::{RunId, TrackId};
use std::collections::VecDeque;

use eventfull_store::{ChainReader, NumberBufs, PieceSources, RunReader, Store, StoreError, zero_of};
use eventfull_time::{ClockKey, Tick};
use ww_tape::samples::Scalar;
use ww_tape::{ElementDesc, TrackKindOwned};

use super::path::{XyPath, XyPathError};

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

/// The run each series of a path is read in: one run holding them all ([Self::of]), or a run each, as the results of
/// analyses are. Their tracks count one clock.
#[derive(Clone, Copy)]
pub struct XyRuns<'a> {
    /// The run holding x.
    pub x: &'a RunReader,
    /// The run holding y.
    pub y: &'a RunReader,
    /// The run holding the heading, if any.
    pub heading: &'a RunReader,
}

impl<'a> XyRuns<'a> {
    /// Every series in `run`.
    pub fn of(run: &'a RunReader) -> Self {
        Self { x: run, y: run, heading: run }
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
    Element(TrackId, ElementDesc),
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
            Self::Element(t, e) => {
                write!(f, "track {:016x} holds samples of {} parts of {} bits, not real numbers", t.0, e.parts.0, e.bits)
            }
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

/// The path of run `run` from the series `tracks` names, its ticks on clock `clock`: every sample the run holds now,
/// its writer's open frames among them when this process writes it.
///
/// Each sample of x makes a point: y and the heading are held from their last samples at or before its tick, so series
/// at other rates join; an x sample before the first y sample makes none. The path is cut where x's stretches end: at
/// a gap or a restart of its series. Reading takes every sample once, about 20 bytes a sample of the path kept. A path
/// that grows while it is shown is read on with [XyRead] instead.
pub fn read_path(store: &Store, run: RunId, tracks: &XyTracks, clock: ClockKey) -> Result<XyPath, XyError> {
    let reader = store.read_run(run)?;
    let names = store.clock_names();
    // the run's own key where it means the clock asked for; else a name, which no run defines
    let key = Some(names.key(clock)).filter(|key| names.name(run, *key) == clock);
    let mut read = XyRead::new(*tracks, key.unwrap_or(clock));
    let mut path = XyPath::new(tracks.heading.is_some());
    read.read_on(XyRuns::of(&reader), &mut path)?;
    read.settle(&mut path)?;
    Ok(path)
}

/// A run's path read on as it grows: each [Self::read_on] reads only the samples past those it read before, so a live
/// path costs what its new samples cost, not what the whole path does.
///
/// Its points are those [read_path] makes. An x sample joins once y and the heading have a sample at or after its tick,
/// so a series written later than x is not held at an old value; the run closed, [Self::settle] joins the rest.
#[derive(Debug)]
pub struct XyRead {
    tracks: XyTracks,
    clock: ClockKey,
    x: Followed,
    y: Followed,
    heading: Option<Followed>,
    bufs: NumberBufs,
}

/// What one [XyRead::read_on] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XyReadOn {
    /// The samples read from the store, every channel together.
    pub samples: usize,
    /// The points added to the path.
    pub points: usize,
    /// The x samples read that wait for y or the heading to reach their tick.
    pub waiting: usize,
    /// The samples past the most a step reads that the path still needs, every channel together; 0 once it has all there
    /// are.
    pub left: u64,
}

impl XyRead {
    /// A read of the series `tracks` names, their ticks on clock `clock`, its key as the runs read define it, from their
    /// first samples. Its path starts as
    /// `XyPath::new(tracks.heading.is_some())`.
    pub fn new(tracks: XyTracks, clock: ClockKey) -> Self {
        Self {
            tracks,
            clock,
            x: Followed::default(),
            y: Followed::default(),
            heading: tracks.heading.map(|_| Followed::default()),
            bufs: NumberBufs::default(),
        }
    }

    /// The next item of x to read: the samples before it are read.
    pub fn next_item(&self) -> u64 {
        self.x.next
    }

    /// Reads on in `runs`, from the items past those read before, and adds the points they make to `path`.
    ///
    /// A run being written is followed in place: [Store::refresh_held] reads its chains on and takes its writer's open
    /// frames, then this reads the samples they hold. A sample read from an open frame stays as it is once sealed.
    pub fn read_on(&mut self, runs: XyRuns<'_>, path: &mut XyPath) -> Result<XyReadOn, XyError> {
        self.read_step(runs, path, u64::MAX)
    }

    /// As [Self::read_on], at most `items_max` items of each series: a long path is read over several frames, until
    /// [XyReadOn::left] is 0. A series that is ahead of the others by that much waits for them.
    pub fn read_step(&mut self, runs: XyRuns<'_>, path: &mut XyPath, items_max: u64) -> Result<XyReadOn, XyError> {
        let (clock, bufs) = (self.clock, &mut self.bufs);
        // a series ahead waits for the others with a full queue, which the join empties as they come
        let room = |f: &Followed| items_max.saturating_sub(f.queue.len() as u64);
        let y_room = room(&self.y);
        let mut read = read_followed(runs.y.chain_of(self.tracks.y.track), (self.tracks.y, clock), (&mut self.y, y_room), bufs)?;
        if let (Some(c), Some(h)) = (self.tracks.heading, &mut self.heading) {
            let h_room = room(h);
            read += read_followed(runs.heading.chain_of(c.track), (c, clock), (h, h_room), bufs)?;
        }
        // nothing more comes for x to wait for: it waits for the run's end
        let x_room = if read.left == 0 { items_max } else { room(&self.x) };
        let x = read_followed(runs.x.chain_of(self.tracks.x.track), (self.tracks.x, clock), (&mut self.x, x_room), bufs)?;
        read += x;
        let points = self.join(path, Join::Final)?;
        let waiting = self.x.queue.len();
        // y and the heading past the last x make no point
        let left = if x.left == 0 && waiting == 0 { 0 } else { read.left };
        Ok(XyReadOn { samples: read.samples, points, waiting, left })
    }

    /// Joins the x samples that wait, y and the heading held from their last samples: the run is closed, no sample
    /// comes any more. The points added.
    pub fn settle(&mut self, path: &mut XyPath) -> Result<usize, XyError> {
        self.join(path, Join::All)
    }

    /// Adds the points of the x samples read that `join` takes, in order.
    fn join(&mut self, path: &mut XyPath, join: Join) -> Result<usize, XyError> {
        let mut points = 0;
        while let Some(&(t, vx, starts)) = self.x.queue.front() {
            self.y.held_at(t);
            if let Some(h) = &mut self.heading {
                h.held_at(t);
            }
            let reached = |f: &Followed| f.last.is_some_and(|l| l >= t);
            if join == Join::Final && !(reached(&self.y) && self.heading.as_ref().is_none_or(reached)) {
                break;
            }
            self.x.queue.pop_front();
            if starts {
                path.cut();
            }
            let Some(vy) = self.y.held_at(t) else { continue };
            let h = self.heading.as_mut().and_then(|h| h.held_at(t));
            path.push(Tick(t), vx, vy, h)?;
            points += 1;
        }
        Ok(points)
    }
}

/// Which x samples a join takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Join {
    /// Those whose y and heading are final: each has a sample at or after their tick.
    Final,
    /// All.
    All,
}

/// One channel read on: the next item, and its samples read that no point has taken yet.
#[derive(Debug, Default)]
struct Followed {
    /// The next item to read.
    next: u64,
    /// The first item of the stretch the last sample read is in.
    stretch: Option<u64>,
    /// The tick of the last sample read.
    last: Option<i64>,
    /// The samples read, not yet taken: tick, value, and whether a stretch starts there.
    queue: VecDeque<(i64, f64, bool)>,
    /// The last sample taken: tick and value.
    held: Option<(i64, f64)>,
}

impl Followed {
    /// The value at tick `t`, held from the last sample at or before it; takes the samples up to it.
    fn held_at(&mut self, t: i64) -> Option<f64> {
        while let Some(&(at, v, _)) = self.queue.front()
            && at <= t
        {
            self.held = Some((at, v));
            self.queue.pop_front();
        }
        self.held.map(|(_, v)| v)
    }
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

/// What was read of a channel.
#[derive(Debug, Clone, Copy, Default)]
struct Read {
    /// The samples read.
    samples: usize,
    /// The samples there are past those.
    left: u64,
}

impl core::ops::AddAssign for Read {
    fn add_assign(&mut self, o: Self) {
        self.samples += o.samples;
        self.left += o.left;
    }
}

/// Channel `c` of its track in `chain` read on from `f`'s next item, its ticks on `clock`, into `f`'s queue: at most
/// `room` items.
fn read_followed<P: PieceSources>(
    chain: &ChainReader<P>,
    (c, clock): (XyChannel, ClockKey),
    (f, mut room): (&mut Followed, u64),
    bufs: &mut NumberBufs,
) -> Result<Read, XyError> {
    let d = chain.described();
    let def = d.track_by_id(c.track).ok_or(XyError::NotSeries(c.track))?;
    let (TrackKindOwned::Series(grid), ww_tape::ItemsOwned::Numbers { element, .. }) = (&def.kind, &def.items) else {
        return Err(XyError::NotSeries(c.track));
    };
    if element.scalar() == Scalar::Bool || element.parts.0 != 1 {
        return Err(XyError::Element(c.track, *element));
    }
    let zero = zero_of(element);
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
    let mut read = Read::default();
    let stretches = timeline.stretches();
    let from = stretches.partition_point(|s| s.end_item.get() <= f.next);
    for s in stretches.get(from..).unwrap_or_default() {
        let scale = s.grid.scale.to_f64();
        let first = s.first_item.get().max(f.next);
        let range = first..s.end_item.get().min(first.saturating_add(room));
        read.left += s.end_item.get() - range.end;
        if range.is_empty() {
            continue;
        }
        room -= range.end - range.start;
        chain.visit_numbers(c.track, range.clone(), bufs, &mut |first, values| {
            for (k, sample) in values.chunks(channels).enumerate() {
                read.samples += 1;
                let (Some(v), Some(t)) = (sample.get(channel), s.grid.tick(period, ww_tape::ItemNum::new(first + k as u64))) else {
                    continue;
                };
                let starts = f.stretch != Some(s.first_item.get());
                f.stretch = Some(s.first_item.get());
                f.last = Some(t);
                f.queue.push_back((t, (v - zero) * scale, starts));
            }
        })?;
        f.next = range.end;
    }
    Ok(read)
}
