//! A picture lane's layout: frames at zoom as tiles along the axis, from memory only.
//!
//! A tile is a picture at the lane's thickness, the frame's aspect kept. Zoomed in, every frame has its own tile at its
//! own time. Zoomed out, a tile stands for a power of two of frames, the first of each run of them, so a pan keeps the
//! same frames on the same tiles and only a zoom past a rung changes which are shown. Zoomed out to a key or more a
//! tile, a tile stands for a power of two of keys instead ([`KeyRef`](eventfull_picture::KeyRef)): it shows its key's frame, and its cell runs to
//! the next tile's key, all placed from the keys, so no frame between keys is read. A tile's cell runs from its first
//! frame's start to its last frame's end; the picture is drawn from the cell's start, cut where the cell ends.
//!
//! The layout asks the index only what it answers from memory (its `poll_` calls and its keys). A frame it does not
//! hold is read by the host off the thread, which repaints when it has; the tiles waiting for it are counted. An index of a
//! long recording numbers its keys while it is read: until those about the window are, a lane zoomed in is tiled by
//! frames, and one zoomed out has no tiles.
//!
//! Frames on another clock than the axis' (a video's media clock beside a host's sensors) are placed through a map from
//! their clock to the axis' ([LaneMap], a route of the store's clock graph), piece by piece as a series lane is: each
//! piece of the map over the window is tiled on its own, so a one-way map that shows a stretch twice tiles it twice.

use std::sync::Arc;
use std::task::Poll;

use eventfull_picture::FrameIndex;
use eventfull_time::{Affine, Clock, FloatSecs, Rounding, Tick, TickSpan};

use super::{FrameSource, FramesError, Picture, PictureSize};
use crate::{LaneMap, Orientation, TimeAxis};

/// The fewest points a tile takes along, however thin the lane.
pub const TILE_ALONG_MIN: f64 = 8.0;
/// The most tiles a lane lays out, whatever the window holds.
pub const TILES_MAX: usize = 1024;
/// The most frames a tile stands for while the index has not numbered the keys about the window: past it the tiles would
/// ask for hundreds of groups that tiles by keys never need.
const STEP_UNNUMBERED_MAX: u64 = 8;

/// One tile of a picture lane.
#[derive(Debug, Clone)]
pub struct PictureTile {
    /// Where its cell starts along the axis, points: its first frame's start, before 0 when it began before the window.
    pub along0: f64,
    /// Where its cell ends: its last frame's end.
    pub along1: f64,
    /// Its first frame's ordinal, the frame it shows.
    pub ordinal: u64,
    /// Frames it stands for, from `ordinal`.
    pub frames: u64,
    /// The picture, none while the host decodes it.
    pub picture: Option<Arc<Picture>>,
    /// Whether the cursor is in its cell.
    pub at_cursor: bool,
}

impl PictureTile {
    /// Where its picture ends along: the cell's end or a picture's length from its start, whichever is first.
    pub fn picture_end(&self, tile_along: f64) -> f64 {
        self.along1.min(self.along0 + tile_along)
    }
}

/// What a picture lane is laid out from.
#[derive(Debug, Clone, Copy)]
pub struct PictureLaneInput<'a> {
    /// The clock the source's frames count: the axis' clock, or the source of [Self::map].
    pub clock: &'a Clock,
    /// The map from the frames' clock to the axis' clock, when they differ: a route of the store's clock graph.
    pub map: Option<LaneMap<'a>>,
    /// The window along the lane.
    pub axis: &'a TimeAxis,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The lane's thickness across, points.
    pub thickness: f32,
    /// Pixels a point: thumbnails are asked for at the lane's height in pixels.
    pub pixels_per_point: f32,
    /// The cursor on the axis' clock, whose tile is marked.
    pub cursor: Option<Tick>,
}

/// A picture lane laid out: its tiles in time order. Keep it between frames to reuse its room.
#[derive(Debug, Clone, Default)]
pub struct PictureLane {
    /// The tiles.
    pub tiles: Vec<PictureTile>,
    /// A picture's length along, points.
    pub tile_along: f64,
    /// Frames a tile stands for, or keys where [Self::by_keys]: a power of two. Through a map of several pieces over
    /// the window, the longest piece's.
    pub step: u64,
    /// Whether a tile stands for keys: zoomed out to a key or more a tile; the longest piece's.
    pub by_keys: bool,
    /// Tiles whose picture the host is still decoding.
    pub waiting: usize,
    /// Tiles left out while the host reads their frames' place.
    pub reading: usize,
}

/// A stretch of the frames' clock the window shows, placed along the axis by one line.
#[derive(Debug, Clone, Copy)]
struct Stretch {
    /// Seconds from the axis' anchor of a tick of the frames' clock.
    aff: Affine,
    /// The stretch's ends on the frames' clock.
    t0: Tick,
    t1: Tick,
    /// The cursor on the frames' clock, where it lies in the stretch's line.
    cursor: Option<Tick>,
}

/// What both ways of tiling share.
struct Tiling<'a> {
    index: &'a dyn FrameIndex,
    source: &'a dyn FrameSource,
    axis: &'a TimeAxis,
    stretch: Stretch,
    /// Points along the axis the stretch takes.
    len_px: f64,
    size: PictureSize,
}

impl Tiling<'_> {
    /// Points along the axis at `t`.
    fn along(&self, t: Tick) -> f64 {
        along_of(self.axis, FloatSecs::of(self.stretch.aff.x(t)))
    }

    /// The tile from `start` to `end` showing frame `ordinal`, `frames` of them.
    fn tile(&self, ordinal: u64, frames: u64, start: Tick, end: Tick) -> PictureTile {
        PictureTile {
            along0: self.along(start),
            along1: self.along(end),
            ordinal,
            frames,
            picture: self.source.picture(ordinal, self.size),
            at_cursor: self.stretch.cursor.is_some_and(|c| start <= c && c < end),
        }
    }

    /// Frames a tile stands for where `count` of them run from `start` to `end`: up to the next power of two.
    ///
    /// The count is taken over the points those frames cover, not the window's: a window reaching past the frames
    /// (before the first, after the last, or over frames whose place is still read) holds fewer of them in the same
    /// points, and its step would drop a rung though the zoom did not change. Where an end is not known, the stretch's
    /// points stand in.
    fn step(&self, count: u64, (start, end): (Option<Tick>, Option<Tick>), tile_along: f64) -> u64 {
        power_step(count as f64 * tile_along / self.covered_px(start, end))
    }

    /// Points along the axis from `start` to `end`, at least 1; the stretch's where either is not known.
    fn covered_px(&self, start: Option<Tick>, end: Option<Tick>) -> f64 {
        match (start, end) {
            (Some(a), Some(b)) if b > a => (self.along(b) - self.along(a)).max(1.0),
            _ => self.len_px.max(1.0),
        }
    }
}

/// The stretches of the frames' clock `input`'s window shows, into `out`: one for frames on the axis' clock, a piece
/// each of a map's.
fn stretches(input: &PictureLaneInput<'_>, out: &mut Vec<Stretch>) -> Result<(), FramesError> {
    let axis = input.axis;
    let anchor = axis.anchor();
    let window = |clock: &Clock| {
        let t0 = anchor.tick_at(clock, axis.start(), Rounding::Floor).ok_or(FramesError::Overflow)?;
        let t1 = anchor.tick_at(clock, axis.end(), Rounding::Ceil).ok_or(FramesError::Overflow)?;
        Ok::<_, FramesError>((t0, t1))
    };
    let Some(m) = input.map else {
        let aff = anchor
            .same_clock(input.clock)
            .ok_or(FramesError::Clock { view: anchor.clock, source: input.clock.key() })?;
        let (t0, t1) = window(input.clock)?;
        out.push(Stretch { aff, t0, t1, cursor: input.cursor });
        return Ok(());
    };
    let refused = FramesError::Map { view: anchor.clock, from: m.map.from(), to: m.map.to() };
    if m.map.from() != input.clock.key() || m.map.to() != m.axis_clock.key() || anchor.clock != m.axis_clock.key() {
        return Err(refused);
    }
    let (lo, hi) = window(m.axis_clock)?;
    let Some(span) = TickSpan::new(lo, hi) else { return Ok(()) };
    for p in m.map.pieces(span) {
        let aff = anchor.affine(m.axis_clock, &p.segment).ok_or(refused)?;
        let cursor = input
            .cursor
            .and_then(|c| p.segment.inverse()?.map(c, Rounding::Floor))
            .filter(|c| p.segment.contains(*c));
        out.push(Stretch { aff, t0: p.source.start(), t1: p.source.end(), cursor });
    }
    Ok(())
}

impl PictureLane {
    /// Lays the lane out from `source` over `input`'s window in place of the last layout, from what its index holds in
    /// memory: it never waits for a read.
    ///
    /// # Errors
    ///
    /// The source counts another clock than the input's, which is neither the axis' nor the map's source; the map does
    /// not end on the axis' clock; the source gives no size; or the window lies past the clock's ticks.
    pub fn layout(&mut self, source: &dyn FrameSource, input: &PictureLaneInput<'_>) -> Result<(), FramesError> {
        self.tiles.clear();
        self.waiting = 0;
        self.reading = 0;
        self.step = 1;
        self.by_keys = false;
        let key = input.clock.key();
        if source.clock() != key {
            return Err(FramesError::Clock { view: key, source: source.clock() });
        }
        let mut found = Vec::new();
        stretches(input, &mut found)?;
        let [w, h] = source.size();
        if w == 0 || h == 0 {
            return Err(FramesError::NoSize);
        }
        let aspect = f64::from(w) / f64::from(h);
        let thick = f64::from(input.thickness.max(1.0));
        self.tile_along = match input.orientation {
            Orientation::Horizontal => thick * aspect,
            Orientation::Vertical => thick / aspect,
        }
        .max(TILE_ALONG_MIN);
        let axis = input.axis;
        let height_px = match input.orientation {
            Orientation::Horizontal => thick,
            Orientation::Vertical => self.tile_along,
        } * f64::from(input.pixels_per_point);
        let size = PictureSize::Thumb { height_px: (height_px.ceil() as u32).max(1) };
        let single = input.map.is_none();
        let mut longest = (f64::NEG_INFINITY, 1, false);
        for stretch in found {
            let mut tiling = Tiling {
                index: source.index(),
                source,
                axis,
                stretch,
                len_px: axis.len_px(),
                size,
            };
            if !single {
                tiling.len_px = (tiling.along(stretch.t1) - tiling.along(stretch.t0)).clamp(0.0, axis.len_px());
            }
            self.step = 1;
            self.by_keys = false;
            self.lay_stretch(&tiling);
            if tiling.len_px > longest.0 {
                longest = (tiling.len_px, self.step, self.by_keys);
            }
        }
        (_, self.step, self.by_keys) = longest;
        if !single {
            self.tiles.sort_by(|a, b| a.along0.total_cmp(&b.along0));
        }
        Ok(())
    }

    /// Tiles over `tiling`'s stretch, by keys or by frames as its zoom asks.
    fn lay_stretch(&mut self, tiling: &Tiling<'_>) {
        let index = tiling.index;
        let Stretch { t0, t1, .. } = tiling.stretch;
        // the keys about the stretch's ends. Once the key at its end is numbered, the one at its start is pending only
        // while frame 0 is read: it is key 0
        let (k0, k1) = match (index.poll_key_at(t0), index.poll_key_at(t1)) {
            (Poll::Ready(Some(k0)), Poll::Ready(Some(k1))) => (k0.index, k1.index),
            (Poll::Ready(None) | Poll::Pending, Poll::Ready(Some(k1))) => (0, k1.index),
            (_, Poll::Ready(None) | Poll::Pending) => return self.lay_frames(tiling, None),
        };
        // a key index that grows backwards along time is the host's fault: the window then has one key
        let k1 = k1.max(k0);
        let covered = keys_covered(index, (k0, k1));
        let keys_per_tile = (k1 - k0 + 1) as f64 * self.tile_along / tiling.covered_px(covered.0, covered.1);
        if keys_per_tile >= 1.0 || keys_reached(index, (k0, k1), keys_per_tile) {
            self.by_keys = true;
            self.step = tiling.step(k1 - k0 + 1, covered, self.tile_along);
            self.lay_keys(tiling, k0, k1);
        } else {
            self.lay_frames(tiling, Some((k0, k1)));
        }
    }

    /// Tiles at every `step`-th key from the one at or before `k0` to `k1`.
    fn lay_keys(&mut self, tiling: &Tiling<'_>, k0: u64, k1: u64) {
        let index = tiling.index;
        let len = index.len();
        let mut i = k0 - k0 % self.step;
        while i <= k1 && self.tiles.len() < TILES_MAX {
            let next = i.checked_add(self.step);
            let key = match index.poll_key(i) {
                Poll::Ready(Some(k)) => Some(k),
                Poll::Ready(None) => break,
                Poll::Pending => None,
            };
            // the next tile's key, or the last frame's end
            let end = match next.map(|n| index.poll_key(n)) {
                Some(Poll::Ready(Some(n))) => Some((n.start, n.ordinal)),
                Some(Poll::Pending) => None,
                Some(Poll::Ready(None)) | None => match len.checked_sub(1).map(|last| index.poll_frame(last)) {
                    Some(Poll::Ready(Some(f))) => Some((f.span.end(), len)),
                    _ => None,
                },
            };
            match (key, end) {
                (Some(k), Some((end, upto))) => {
                    let tile = tiling.tile(k.ordinal, upto.saturating_sub(k.ordinal), k.start, end);
                    self.waiting += usize::from(tile.picture.is_none());
                    self.tiles.push(tile);
                }
                _ => self.reading += 1,
            }
            let Some(next) = next else { break };
            i = next;
        }
    }

    /// Tiles at every `step`-th frame of the window, the frames the index holds; the keys `about` its ends bound it while
    /// the frames there are read. Without them, nothing is laid out until those frames are, nor past
    /// [STEP_UNNUMBERED_MAX].
    fn lay_frames(&mut self, tiling: &Tiling<'_>, about: Option<(u64, u64)>) {
        let index = tiling.index;
        let len = index.len();
        let Stretch { t0, t1, .. } = tiling.stretch;
        let Ends { lo, hi, exact } = match frame_ends(tiling, about) {
            Poll::Ready(Some(ends)) => ends,
            Poll::Ready(None) => return,
            Poll::Pending => {
                self.reading += 1;
                return;
            }
        };
        let start = |o: u64| match index.poll_frame(o) {
            Poll::Ready(Some(f)) => Some(f.span.start()),
            _ => None,
        };
        let end = match index.poll_frame(hi) {
            Poll::Ready(Some(f)) => Some(f.span.end()),
            _ => None,
        };
        self.step = tiling.step(hi - lo + 1, (start(lo), end), self.tile_along);
        if about.is_none() && self.step > STEP_UNNUMBERED_MAX {
            self.reading += 1;
            return;
        }
        let mut k = lo - lo % self.step;
        while k <= hi && self.tiles.len() < TILES_MAX {
            // an index that grew since `len` was asked: its frames past `len` wait for the next layout
            let Some(last) = k.saturating_add(self.step).min(len).checked_sub(1).filter(|last| *last >= k) else {
                break;
            };
            match (index.poll_frame(k), index.poll_frame(last)) {
                (Poll::Ready(Some(first)), Poll::Ready(Some(end))) => {
                    let (start, end) = (first.span.start(), end.span.end());
                    // bounds from the keys reach past the window
                    if exact || (end > t0 && start <= t1) {
                        let tile = tiling.tile(k, last - k + 1, start, end);
                        self.waiting += usize::from(tile.picture.is_none());
                        self.tiles.push(tile);
                    }
                }
                (Poll::Ready(None), _) | (_, Poll::Ready(None)) => break,
                _ => self.reading += 1,
            }
            k = match k.checked_add(self.step) {
                Some(next) => next,
                None => break,
            };
        }
    }
}

/// The frames at a stretch's ends.
struct Ends {
    lo: u64,
    hi: u64,
    /// Whether both are the frames shown there, not bounds from the keys, which reach past them.
    exact: bool,
}

/// The frames at the ends of `tiling`'s stretch, from the keys `about` them while they are read; none before the first
/// frame, pending without keys.
fn frame_ends(tiling: &Tiling<'_>, about: Option<(u64, u64)>) -> Poll<Option<Ends>> {
    let index = tiling.index;
    let o1 = match index.poll_ordinal_at(tiling.stretch.t1) {
        Poll::Ready(Some(o)) => Some(o),
        Poll::Ready(None) => return Poll::Ready(None),
        Poll::Pending => None,
    };
    let o0 = match index.poll_ordinal_at(tiling.stretch.t0) {
        Poll::Ready(o) => Some(o.unwrap_or(0)),
        Poll::Pending => None,
    };
    if let (Some(lo), Some(hi)) = (o0, o1) {
        return Poll::Ready(Some(Ends { lo: lo.min(hi), hi, exact: true }));
    }
    let Some((k0, k1)) = about else { return Poll::Pending };
    let key_ordinal = |i: u64| match index.poll_key(i) {
        Poll::Ready(k) => k.map(|k| k.ordinal),
        Poll::Pending => None,
    };
    let hi = o1
        .or_else(|| k1.checked_add(1).and_then(key_ordinal).and_then(|o| o.checked_sub(1)))
        .unwrap_or(index.len().saturating_sub(1));
    let lo = o0.or_else(|| key_ordinal(k0)).unwrap_or(0).min(hi);
    Poll::Ready(Some(Ends { lo, hi, exact: false }))
}

/// Where keys `k0` to `k1` cover the frames' clock: from key `k0`'s start to the next key's, or the last frame's end
/// after the last key; an end not known while the index reads it.
fn keys_covered(index: &dyn FrameIndex, (k0, k1): (u64, u64)) -> (Option<Tick>, Option<Tick>) {
    let start = match index.poll_key(k0) {
        Poll::Ready(Some(k)) => Some(k.start),
        _ => None,
    };
    let end = match k1.checked_add(1).map(|n| index.poll_key(n)) {
        Some(Poll::Ready(Some(n))) => Some(n.start),
        Some(Poll::Pending) => None,
        Some(Poll::Ready(None)) | None => match index.len().checked_sub(1).map(|last| index.poll_frame(last)) {
            Some(Poll::Ready(Some(f))) => Some(f.span.end()),
            _ => None,
        },
    };
    (start, end)
}

/// Whether tiles by frames would stand for a key's frames or more where a tile is `keys_per_tile` of keys `k0` to
/// `k1`: their step rounds up to a power of two. A tile at every key is then as dense, and its picture is a key's,
/// which decodes alone; a frame between keys decodes from the key before it.
fn keys_reached(index: &dyn FrameIndex, (k0, k1): (u64, u64), keys_per_tile: f64) -> bool {
    let (Poll::Ready(Some(first)), Poll::Ready(Some(last))) = (index.poll_key(k0), index.poll_key(k1)) else {
        return false;
    };
    let Some(frames) = last.ordinal.checked_sub(first.ordinal).filter(|_| k1 > k0) else {
        return false;
    };
    let frames_per_key = frames as f64 / (k1 - k0) as f64;
    power_step(keys_per_tile * frames_per_key) as f64 >= frames_per_key
}

/// The step of tiles that each stand for `per_tile` items: up to the next power of two, at least 1.
fn power_step(per_tile: f64) -> u64 {
    if per_tile <= 1.0 {
        1
    } else {
        (per_tile.ceil() as u64).next_power_of_two()
    }
}

/// Points along `axis` at `offset`, past its ends at the same scale, so a tile that began before the window moves
/// with it.
pub(crate) fn along_of(axis: &TimeAxis, offset: FloatSecs) -> f64 {
    let per = axis.s_per_px().max(f64::MIN_POSITIVE);
    if offset.get() < axis.start().get() {
        (offset - axis.start()).get() / per
    } else if offset.get() > axis.end().get() {
        axis.len_px() + (offset - axis.end()).get() / per
    } else {
        axis.along_clamped(offset)
    }
}
