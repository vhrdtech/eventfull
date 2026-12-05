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
//! hold is read by the host off the thread, which repaints when it has; the tiles waiting for it are counted.

use std::sync::Arc;
use std::task::Poll;

use eventfull_picture::FrameIndex;
use eventfull_time::{Clock, Rounding, Tick};

use super::{FrameSource, FramesError, Picture, PictureSize};
use crate::{Orientation, TimeAxis};

/// The fewest points a tile takes along, however thin the lane.
pub const TILE_ALONG_MIN: f64 = 8.0;
/// The most tiles a lane lays out, whatever the window holds.
pub const TILES_MAX: usize = 1024;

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
    /// The view's reference clock, which the source's frames must count.
    pub clock: &'a Clock,
    /// The window along the lane.
    pub axis: &'a TimeAxis,
    /// Which way time runs.
    pub orientation: Orientation,
    /// The lane's thickness across, points.
    pub thickness: f32,
    /// Pixels a point: thumbnails are asked for at the lane's height in pixels.
    pub pixels_per_point: f32,
    /// The cursor, whose tile is marked.
    pub cursor: Option<Tick>,
}

/// A picture lane laid out: its tiles in time order. Keep it between frames to reuse its room.
#[derive(Debug, Clone, Default)]
pub struct PictureLane {
    /// The tiles.
    pub tiles: Vec<PictureTile>,
    /// A picture's length along, points.
    pub tile_along: f64,
    /// Frames a tile stands for, or keys where [Self::by_keys]: a power of two.
    pub step: u64,
    /// Whether a tile stands for keys: zoomed out to a key or more a tile.
    pub by_keys: bool,
    /// Tiles whose picture the host is still decoding.
    pub waiting: usize,
    /// Tiles left out while the host reads their frames' place.
    pub reading: usize,
}

/// What both ways of tiling share.
struct Tiling<'a> {
    index: &'a dyn FrameIndex,
    source: &'a dyn FrameSource,
    input: &'a PictureLaneInput<'a>,
    /// The window's ends on the clock
    t0: Tick,
    t1: Tick,
    size: PictureSize,
}

impl Tiling<'_> {
    /// Points along the axis at `t`.
    fn along(&self, t: Tick) -> Option<f64> {
        let axis = self.input.axis;
        axis.seconds_of(self.input.clock, t).map(|s| along_of(axis, s))
    }

    /// The tile from `start` to `end` showing frame `ordinal`, `frames` of them; none where the axis cannot place it.
    fn tile(&self, ordinal: u64, frames: u64, start: Tick, end: Tick) -> Option<PictureTile> {
        let (along0, along1) = (self.along(start)?, self.along(end)?);
        Some(PictureTile {
            along0,
            along1,
            ordinal,
            frames,
            picture: self.source.picture(ordinal, self.size),
            at_cursor: self.input.cursor.is_some_and(|c| start <= c && c < end),
        })
    }

    /// Frames a tile stands for where `count` are in the window: up to the next power of two.
    fn step(&self, count: u64, tile_along: f64) -> u64 {
        power_step(count as f64 * tile_along / self.input.axis.len_px().max(1.0))
    }
}

impl PictureLane {
    /// Lays the lane out from `source` over `input`'s window in place of the last layout, from what its index holds in
    /// memory: it never waits for a read.
    ///
    /// # Errors
    ///
    /// The source counts another clock, gives no size, or the window lies past the clock's ticks.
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
        let anchor = axis.anchor();
        let t0 = anchor.tick_at(input.clock, axis.start_s(), Rounding::Floor).ok_or(FramesError::Overflow)?;
        let t1 = anchor.tick_at(input.clock, axis.end_s(), Rounding::Ceil).ok_or(FramesError::Overflow)?;
        let index = source.index();
        let height_px = match input.orientation {
            Orientation::Horizontal => thick,
            Orientation::Vertical => self.tile_along,
        } * f64::from(input.pixels_per_point);
        let size = PictureSize::Thumb { height_px: (height_px.ceil() as u32).max(1) };
        let tiling = Tiling { index, source, input, t0, t1, size };
        // the keys about the window's ends; pending only while frame 0 is read, before the second key
        let k0 = match index.poll_key_at(t0) {
            Poll::Ready(Some(k)) => k.index,
            Poll::Ready(None) | Poll::Pending => 0,
        };
        let k1 = match index.poll_key_at(t1) {
            Poll::Ready(Some(k)) => k.index,
            Poll::Ready(None) => return Ok(()),
            Poll::Pending => 0,
        };
        // a key index that grows backwards along time is the host's fault: the window then has one key
        let k1 = k1.max(k0);
        let keys_per_tile = (k1 - k0 + 1) as f64 * self.tile_along / axis.len_px().max(1.0);
        if keys_per_tile >= 1.0 || keys_reached(index, (k0, k1), keys_per_tile) {
            self.by_keys = true;
            self.step = tiling.step(k1 - k0 + 1, self.tile_along);
            self.lay_keys(&tiling, k0, k1);
        } else {
            self.lay_frames(&tiling, k0, k1);
        }
        Ok(())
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
                    let Some(tile) = tiling.tile(k.ordinal, upto.saturating_sub(k.ordinal), k.start, end) else {
                        break;
                    };
                    self.waiting += usize::from(tile.picture.is_none());
                    self.tiles.push(tile);
                }
                _ => self.reading += 1,
            }
            let Some(next) = next else { break };
            i = next;
        }
    }

    /// Tiles at every `step`-th frame of the window, the frames the index holds; keys `k0` to `k1` bound it while the
    /// frames at its ends are read.
    fn lay_frames(&mut self, tiling: &Tiling<'_>, k0: u64, k1: u64) {
        let index = tiling.index;
        let len = index.len();
        let o1 = match index.poll_ordinal_at(tiling.t1) {
            Poll::Ready(Some(o)) => Some(o),
            Poll::Ready(None) => return,
            Poll::Pending => None,
        };
        let o0 = match index.poll_ordinal_at(tiling.t0) {
            Poll::Ready(o) => Some(o.unwrap_or(0)),
            Poll::Pending => None,
        };
        let exact = o0.is_some() && o1.is_some();
        let key_ordinal = |i: u64| match index.poll_key(i) {
            Poll::Ready(k) => k.map(|k| k.ordinal),
            Poll::Pending => None,
        };
        let hi = o1
            .or_else(|| k1.checked_add(1).and_then(key_ordinal).and_then(|o| o.checked_sub(1)))
            .unwrap_or(len.saturating_sub(1));
        let lo = o0.or_else(|| key_ordinal(k0)).unwrap_or(0).min(hi);
        self.step = tiling.step(hi - lo + 1, self.tile_along);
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
                    if exact || (end > tiling.t0 && start <= tiling.t1) {
                        let Some(tile) = tiling.tile(k, last - k + 1, start, end) else {
                            break;
                        };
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

/// Points along `axis` at `s`, past its ends at the same scale, so a tile that began before the window moves with it.
pub(crate) fn along_of(axis: &TimeAxis, s: f64) -> f64 {
    let per = axis.s_per_px().max(f64::MIN_POSITIVE);
    if s < axis.start_s() {
        (s - axis.start_s()) / per
    } else if s > axis.end_s() {
        axis.len_px() + (s - axis.end_s()) / per
    } else {
        axis.along_clamped(s)
    }
}
