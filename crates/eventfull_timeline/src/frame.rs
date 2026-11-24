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

    /// A pixel-sharp point for a 1 point line at `along`.
    pub fn sharp(&self, along: f64, across: f32) -> Pos2 {
        self.pt(along.round() + 0.5, across)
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
