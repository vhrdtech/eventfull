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
    /// `x` design points across at the ruler's size, rounded to a whole point.
    pub fn u(&self, x: f32) -> f32 {
        (x * self.k).round()
    }

    /// The screen point `along` and `across`.
    pub fn pt(&self, along: f64, across: f32) -> Pos2 {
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
        let px = ((start + anchor) * ppp).round() + ((along - anchor) * ppp).round() + middle;
        self.pt(px / ppp - start, across)
    }

    /// `across` moved to the middle of the pixel it lies in at `ppp` pixels a point, or to the nearest edge between two
    /// for a line an even number of pixels wide: a hairline along the axis takes whole pixels there.
    pub fn sharp_across(&self, across: f32, ppp: f32) -> f32 {
        let start = match self.o {
            Orientation::Horizontal => self.rect.top(),
            Orientation::Vertical => self.rect.left(),
        };
        let px = (start + across) * ppp;
        let odd = PixelGrid { ppp, anchor: 0.0 }.line_px(1.0) % 2.0 == 1.0;
        let sharp = if odd { px.floor() + 0.5 } else { px.round() };
        sharp / ppp - start
    }

    /// The frame moved along by less than a pixel, so `anchor` points along lies on a whole pixel at `ppp` pixels a
    /// point. With an anchor that moves with a pan ([TimeAxis::pan_anchor](eventfull_view::TimeAxis::pan_anchor)),
    /// what is drawn through it moves by whole pixels as the view pans: the same picture, moved.
    pub fn on_pixels(&self, ppp: f32, anchor: f64) -> Self {
        let start = f64::from(match self.o {
            Orientation::Horizontal => self.rect.left(),
            Orientation::Vertical => self.rect.top(),
        });
        let ppp = f64::from(ppp);
        if !(ppp > 0.0 && anchor.is_finite()) {
            return *self;
        }
        let at = (start + anchor) * ppp;
        #[expect(clippy::cast_possible_truncation, reason = "less than a pixel")]
        let by = ((at.round() - at) / ppp) as f32;
        let by = match self.o {
            Orientation::Horizontal => egui::vec2(by, 0.0),
            Orientation::Vertical => egui::vec2(0.0, by),
        };
        Self { rect: self.rect.translate(by), ..*self }
    }

    /// The screen rect from `along0` to `along1` and from `across0` to `across1`.
    pub fn rect(&self, along0: f64, along1: f64, across0: f32, across1: f32) -> Rect {
        Rect::from_two_pos(self.pt(along0, across0), self.pt(along1, across1))
    }

    /// The body's thickness across.
    pub fn thick(&self) -> f32 {
        match self.o {
            Orientation::Horizontal => self.rect.height(),
            Orientation::Vertical => self.rect.width(),
        }
    }

    /// The body's length along.
    pub fn len(&self) -> f64 {
        f64::from(match self.o {
            Orientation::Horizontal => self.rect.width(),
            Orientation::Vertical => self.rect.height(),
        })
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
