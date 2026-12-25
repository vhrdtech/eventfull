//! A sweep on screen (TL-197, [Sweep]): what the window paints along time is painted as a plain window, then cut at
//! the write point into two parts, each moved to its place and clipped to its stretch.
//!
//! The parts move by whole pixels relative to the axis's pan anchor, so the picture the lanes drew on pixels stays on
//! them, and a time stays on the same pixel from frame to frame while the write point runs on.

use egui::layers::ShapeIdx;
use egui::{Painter, Pos2, Rect, Shape, Vec2, vec2};
use eventfull_view::arrange::Arrangement;
use eventfull_view::{Orientation, Sweep};

/// One part of a sweep on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SweptPart {
    /// How far its picture moves, in points: whole pixels.
    pub offset: Vec2,
    /// Its stretch along time, across the whole window: what it is clipped to.
    pub stretch: Rect,
}

/// A sweep's two parts on screen: the newest data, then the page before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swept {
    pub parts: [SweptPart; 2],
}

/// What [Swept::paint] copied: the shapes from `start` to `end` hold the first part, those from `copies` on the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Copied {
    start: usize,
    end: usize,
    copies: usize,
}

impl Copied {
    /// The shape that holds part `k` of the shape painted at `idx` in the range; `idx` itself outside it.
    pub fn index(&self, idx: ShapeIdx, k: usize) -> ShapeIdx {
        if k == 0 || !(self.start..self.end).contains(&idx.0) {
            idx
        } else {
            ShapeIdx(self.copies + idx.0 - self.start)
        }
    }
}

impl Swept {
    /// `sweep`'s parts over the lanes of `a` from `origin`, at `ppp` pixels a point, the axis's pan anchor at `anchor`
    /// points along.
    pub fn new(origin: Pos2, a: &Arrangement, sweep: &Sweep, ppp: f32, anchor: f64) -> Self {
        let o = a.orientation;
        let start = f64::from(match o {
            Orientation::Horizontal => origin.x + a.body.x0,
            Orientation::Vertical => origin.y + a.body.y0,
        });
        let ppp = f64::from(ppp.max(f32::MIN_POSITIVE));
        let at = (start + anchor) * ppp;
        let moved = |shift: f64| ((at + shift * ppp).round() - at.round()) / ppp;
        let [newest, before] = sweep.parts();
        let (off0, off1) = (moved(newest.shift_px), moved(before.shift_px));
        // each part shows the along its offset brings into its stretch: the newest up to the window's end, the page
        // before from the gap's end
        let stretches = [(0.0, sweep.len_px + off0), (sweep.gap_px + off1, sweep.len_px)];
        #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
        let part = |off: f64, (from, to): (f64, f64)| {
            let (a0, a1) = ((start + from) as f32, (start + to.max(from)) as f32);
            let off = off as f32;
            match o {
                Orientation::Horizontal => SweptPart {
                    offset: vec2(off, 0.0),
                    stretch: Rect::from_x_y_ranges(a0..=a1, Rect::EVERYTHING.y_range()),
                },
                Orientation::Vertical => SweptPart {
                    offset: vec2(0.0, off),
                    stretch: Rect::from_x_y_ranges(Rect::EVERYTHING.x_range(), a0..=a1),
                },
            }
        };
        Self { parts: [part(off0, stretches[0]), part(off1, stretches[1])] }
    }

    /// Runs `paint`, which paints along time with `painter` as in a plain window, then moves what it painted to the
    /// first part and adds a copy moved to the second.
    pub fn paint<R>(&self, painter: &Painter, paint: impl FnOnce() -> R) -> (R, Copied) {
        let layer = painter.layer_id();
        let next = |p: &Painter| p.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
        let start = next(painter);
        let out = paint();
        let end = next(painter);
        let [first, second] = self.parts;
        let copies = painter.ctx().graphics_mut(|g| {
            let list = g.entry(layer);
            let mut copies = Vec::with_capacity(end - start);
            for i in start..end {
                list.mutate_shape(ShapeIdx(i), |c| {
                    copies.push(moved(c.clip_rect, c.shape.clone(), second));
                    let shape = core::mem::replace(&mut c.shape, Shape::Noop);
                    (c.clip_rect, c.shape) = moved(c.clip_rect, shape, first);
                });
            }
            let at = list.next_idx().0;
            for (clip, shape) in copies {
                list.add(clip, shape);
            }
            at
        });
        (out, Copied { start, end, copies })
    }

    /// Where on screen each of `picks`, laid out along a plain window, is: in the part whose stretch holds its centre
    /// once moved; none in the gap.
    pub fn picks<T>(&self, picks: Vec<(Rect, T)>) -> Vec<(Rect, T)> {
        picks
            .into_iter()
            .filter_map(|(r, t)| {
                let p = self.parts.iter().find(|p| p.stretch.contains(r.center() + p.offset))?;
                Some((r.translate(p.offset).intersect(p.stretch), t))
            })
            .collect()
    }
}

/// `shape` clipped to `clip`, moved into `part` and clipped to its stretch; nothing outside it.
fn moved(clip: Rect, mut shape: Shape, part: SweptPart) -> (Rect, Shape) {
    let clip = clip.translate(part.offset).intersect(part.stretch);
    if clip.is_positive() {
        shape.translate(part.offset);
        (clip, shape)
    } else {
        (clip, Shape::Noop)
    }
}
