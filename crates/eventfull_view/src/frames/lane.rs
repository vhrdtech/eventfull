//! A picture lane's layout: frames at zoom as tiles along the axis.
//!
//! A tile is a picture at the lane's thickness, the frame's aspect kept. Zoomed in, every frame has its own tile at its
//! own time. Zoomed out, a tile stands for a power of two of frames, the first of each run of them, so a pan keeps the
//! same frames on the same tiles and only a zoom past a rung changes which are shown. A tile's cell runs from its first
//! frame's start to its last frame's end; the picture is drawn from the cell's start, cut where the cell ends.

use std::sync::Arc;

use eventfull_time::{Clock, Rounding, Tick};

use super::{FrameRef, FrameSource, FramesError, Picture, PictureSize};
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
    /// Its first frame, the one it shows.
    pub frame: FrameRef,
    /// Frames it stands for, from `frame`.
    pub frames: u64,
    /// The picture, none while the host decodes it.
    pub picture: Option<Arc<Picture>>,
    /// Whether the cursor's frame is one it stands for.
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
    /// Frames a tile stands for: a power of two.
    pub step: u64,
    /// Tiles whose picture the host is still decoding.
    pub waiting: usize,
}

impl PictureLane {
    /// Lays the lane out from `source` over `input`'s window in place of the last layout.
    ///
    /// # Errors
    ///
    /// The source counts another clock, gives no size, or the window lies past the clock's ticks.
    pub fn layout(&mut self, source: &dyn FrameSource, input: &PictureLaneInput<'_>) -> Result<(), FramesError> {
        self.tiles.clear();
        self.waiting = 0;
        self.step = 1;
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
        let Some(o1) = source.ordinal_at(t1) else { return Ok(()) };
        let o0 = source.ordinal_at(t0).unwrap_or(0).min(o1);
        let len = source.len();
        // frames in the window over the tiles that fit along it, up to the next power of two
        let per_tile = (o1 - o0 + 1) as f64 * self.tile_along / axis.len_px().max(1.0);
        self.step = if per_tile <= 1.0 {
            1
        } else {
            (per_tile.ceil() as u64).next_power_of_two()
        };
        let height_px = match input.orientation {
            Orientation::Horizontal => thick,
            Orientation::Vertical => self.tile_along,
        } * f64::from(input.pixels_per_point);
        let size = PictureSize::Thumb { height_px: (height_px.ceil() as u32).max(1) };
        let at_cursor = input.cursor.and_then(|t| source.frame_at(t)).map(|f| f.ordinal);
        let along = |t: Tick| axis.seconds_of(input.clock, t).map(|s| along_of(axis, s));
        let mut k = o0 - o0 % self.step;
        while k <= o1 && self.tiles.len() < TILES_MAX {
            let last = k.saturating_add(self.step).min(len) - 1;
            let (Some(frame), Some(end)) = (source.frame(k), source.frame(last)) else {
                break;
            };
            let (Some(along0), Some(along1)) = (along(frame.span.start()), along(end.span.end())) else {
                break;
            };
            let picture = source.picture(k, size);
            self.waiting += usize::from(picture.is_none());
            self.tiles.push(PictureTile {
                along0,
                along1,
                frame,
                frames: last - k + 1,
                picture,
                at_cursor: at_cursor.is_some_and(|c| (k..=last).contains(&c)),
            });
            k = match k.checked_add(self.step) {
                Some(next) => next,
                None => break,
            };
        }
        Ok(())
    }
}

/// Points along `axis` at `s`, past its ends at the same scale, so a tile that began before the window moves with it.
fn along_of(axis: &TimeAxis, s: f64) -> f64 {
    let per = axis.s_per_px().max(f64::MIN_POSITIVE);
    if s < axis.start_s() {
        (s - axis.start_s()) / per
    } else if s > axis.end_s() {
        axis.len_px() + (s - axis.end_s()) / per
    } else {
        axis.along_clamped(s)
    }
}
