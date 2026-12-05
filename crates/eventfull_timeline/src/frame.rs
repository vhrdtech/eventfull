//! Along and across, the view model's coordinates, turned into screen points by [Orientation].

use egui::{Align2, Pos2, Rect, pos2};
use eventfull_view::Orientation;

/// Turns along and across into screen points inside `rect`.
#[derive(Clone, Copy)]
pub struct Frame {
    /// The lane body: along the axis from its start, across over the lane.
    pub rect: Rect,
    /// Which way time runs.
    pub o: Orientation,
    /// The ruler's size, [RulerLayout::scale](eventfull_view::ruler::RulerLayout::scale).
    pub k: f32,
    /// The pixel grid [Frame::sharp] puts lines on.
    pub pixels: PixelGrid,
    /// Where the body's along lies in `rect`: other than [AlongMap::SAME] for a body laid out over an older window
    /// (TL-175).
    pub along: AlongMap,
}

/// How along a body was laid out maps to along on screen: `scale · along + offset` points (TL-175).
///
/// A body the worker laid out over an older window is drawn over the window that moved or zoomed since by this map, so
/// its samples and marks stay on their ticks. Positions map; glyphs keep their size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlongMap {
    /// Points on screen a point of the layout's along takes.
    pub scale: f64,
    /// Points along on screen where the layout's along 0 lies.
    pub offset: f64,
}

impl AlongMap {
    /// A body drawn over the window it was laid out over.
    pub const SAME: Self = Self { scale: 1.0, offset: 0.0 };

    /// The points along on screen of `along` of the layout.
    pub fn to_screen(&self, along: f64) -> f64 {
        self.scale * along + self.offset
    }

    /// The along of the layout at `along` points on screen.
    pub fn to_layout(&self, along: f64) -> f64 {
        (along - self.offset) / self.scale
    }
}

impl Default for AlongMap {
    fn default() -> Self {
        Self::SAME
    }
}

/// The pixel grid sharp lines sit on: whole pixels at `ppp` pixels per point, counted from `anchor` points along.
///
/// Every line is rounded relative to the anchor, and the anchor alone to the screen. With an anchor that moves with
/// a pan ([TimeAxis::pan_anchor](eventfull_view::TimeAxis::pan_anchor)), a pan moves all lines by the same whole
/// pixels: none lags behind its neighbours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelGrid {
    /// Pixels per point.
    pub ppp: f32,
    /// Points along the axis the lines are counted from.
    pub anchor: f64,
}

impl PixelGrid {
    /// Whole points from the axis' start: lines that do not move together.
    pub const POINTS: Self = Self { ppp: 1.0, anchor: 0.0 };

    /// Whole pixels a line `w` points wide takes: `w` points rounded down, at least one, so a hairline is 1 pixel
    /// up to 1.99x and never smears over two.
    pub fn line_px(&self, w: f32) -> f32 {
        (w * self.ppp).floor().max(1.0)
    }

    /// The width in points of a line `w` points wide on this grid: [PixelGrid::line_px] pixels.
    pub fn width(&self, w: f32) -> f32 {
        self.line_px(w) / self.ppp
    }
}

impl Frame {
    /// The frame of a lane body: its rect, its orientation, at the ruler's own size, on whole points.
    pub fn body(rect: Rect, o: Orientation, along: AlongMap) -> Self {
        Self { rect, o, k: 1.0, pixels: PixelGrid::POINTS, along }
    }

    /// `x` design points across at the ruler's size, rounded to a whole point.
    pub fn u(&self, x: f32) -> f32 {
        (x * self.k).round()
    }

    /// The screen point `along` and `across`.
    pub fn pt(&self, along: f64, across: f32) -> Pos2 {
        self.screen(self.along.to_screen(along), across)
    }

    /// The screen point `along` points from the body's start on screen and `across`.
    fn screen(&self, along: f64, across: f32) -> Pos2 {
        let along = along as f32;
        match self.o {
            Orientation::Horizontal => pos2(self.rect.left() + along, self.rect.top() + across),
            Orientation::Vertical => pos2(self.rect.left() + across, self.rect.top() + along),
        }
    }

    /// A pixel-sharp point at `along` for a hairline of 1 point drawn [PixelGrid::width] wide: the middle of the
    /// pixel [PixelGrid] puts it on, or the edge between two for a line an even number of pixels wide.
    pub fn sharp(&self, along: f64, across: f32) -> Pos2 {
        let start = f64::from(match self.o {
            Orientation::Horizontal => self.rect.left(),
            Orientation::Vertical => self.rect.top(),
        });
        let (ppp, anchor) = (f64::from(self.pixels.ppp), self.pixels.anchor);
        let middle = if self.pixels.line_px(1.0) % 2.0 == 1.0 { 0.5 } else { 0.0 };
        let along = self.along.to_screen(along);
        let px = ((start + anchor) * ppp).round() + ((along - anchor) * ppp).round() + middle;
        self.screen(px / ppp - start, across)
    }

    /// The screen rect from `along0` to `along1` and from `across0` to `across1`.
    pub fn rect(&self, along0: f64, along1: f64, across0: f32, across1: f32) -> Rect {
        Rect::from_two_pos(self.pt(along0, across0), self.pt(along1, across1))
    }

    /// `points` on screen as a length of the layout's along: a glyph's size, kept while the body is drawn scaled.
    pub fn px(&self, points: f64) -> f64 {
        points / self.along.scale
    }

    /// The body's thickness across.
    pub fn thick(&self) -> f32 {
        match self.o {
            Orientation::Horizontal => self.rect.height(),
            Orientation::Vertical => self.rect.width(),
        }
    }

    /// The body's length along, in the layout's along: where its end on screen lies.
    pub fn len(&self) -> f64 {
        self.along.to_layout(self.screen_len())
    }

    /// The body's length along on screen, in points.
    pub fn screen_len(&self) -> f64 {
        f64::from(match self.o {
            Orientation::Horizontal => self.rect.width(),
            Orientation::Vertical => self.rect.height(),
        })
    }

    /// Where along the body's start lies on screen, in points.
    pub fn start(&self) -> f32 {
        match self.o {
            Orientation::Horizontal => self.rect.left(),
            Orientation::Vertical => self.rect.top(),
        }
    }

    /// Text anchored at along and across: centred horizontally; right- or left-aligned against the comb vertically.
    pub fn text_align(&self, right_of_comb: bool) -> Align2 {
        match (self.o, right_of_comb) {
            (Orientation::Horizontal, _) => Align2::CENTER_CENTER,
            (Orientation::Vertical, false) => Align2::RIGHT_CENTER,
            (Orientation::Vertical, true) => Align2::LEFT_CENTER,
        }
    }
}
