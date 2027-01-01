//! A signal lane's levels, buses and marks (TL-394) into the batch, with time across or down.
//!
//! A wire is filled where it is 1, as a channel of a series of bits is, and has a line along its foot where it is 0. Z is
//! a line at mid height, an unknown level a hatch, a weak level lighter. The marks come last: nothing hides them.

use egui::{Color32, Stroke};
use eventfull_signal_view::{LogicLane, LogicPiece, LogicRowArea, Look, MarkKind};
use eventfull_timeline::frame::Frame;
use eventfull_timeline::holes::Lean;
use eventfull_timeline::logic::{BAND_ALPHA, GapCause, MIXED_ALPHA, WEAK_ALPHA, hole_of, mark_colour};
use eventfull_timeline::theme::Theme;
use eventfull_view::Orientation;
use eventfull_view::colour::LaneColour;
use ve_gpu::Batch;

use crate::draw::{Slant, dashed, fill, hatch, hatch_anchor, line};

/// The least length of a stretch, in points: a short one still shows.
const PIECE_MIN_PX: f64 = 1.0;
/// The width of the line of a wire at Z, in points.
const OPEN_PX: f32 = 2.0;
/// The part of a row's thickness that the mark of a wire at Z takes, at its middle.
const OPEN_MARK_PART: f32 = 0.34;

/// What every piece of a lane draws with.
struct Pen<'a> {
    f: &'a Frame,
    theme: &'a Theme,
    /// The signal's colour
    own: Color32,
    hair: f32,
    ppp: f32,
}

/// Draws `lane` over `f`'s body in `colour`, or the first of the categories.
pub(crate) fn draw(b: &mut Batch, f: &Frame, theme: &Theme, (lane, colour): (&LogicLane, Option<LaneColour>), ppp: f32) {
    let own = colour.map_or_else(|| theme.colors.hue(0), |c| theme.colors.lane(c));
    let pen = Pen { f, theme, own, hair: theme.sizes.hairline_px, ppp };
    for row in lane.rows() {
        fill(b, f.rect(0.0, f.len(), row.across0 as f32, row.across1 as f32), 0.0, theme.colors.stripe);
    }
    for piece in lane.pieces() {
        if let Some(row) = lane.rows().get(piece.row) {
            pen.piece(b, row, piece);
        }
    }
    for mark in lane.marks() {
        let Some(row) = lane.rows().get(mark.row) else { continue };
        let (mut across0, mut across1) = (row.across0 as f32, row.across1 as f32);
        if mark.kind == MarkKind::Open {
            let cut = (across1 - across0) * (1.0 - OPEN_MARK_PART) / 2.0;
            (across0, across1) = (across0 + cut, across1 - cut);
        }
        fill(b, f.rect(mark.along0, mark.along1, across0, across1), 0.0, mark_colour(theme, mark.kind, own));
    }
}

impl Pen<'_> {
    fn piece(&self, b: &mut Batch, row: &LogicRowArea, piece: &LogicPiece) {
        let reach = (piece.along0, piece.along1.max(piece.along0 + PIECE_MIN_PX));
        let band = (row.across0 as f32, row.across1 as f32);
        let area = self.f.rect(reach.0, reach.1, band.0, band.1);
        // the side a higher level lies on: up, or to the right with time running down
        let (low, high) = match self.f.o {
            Orientation::Horizontal => (band.1 - self.hair / 2.0, band.0 + self.hair / 2.0),
            Orientation::Vertical => (band.0 + self.hair / 2.0, band.1 - self.hair / 2.0),
        };
        let along = |across: f32| [self.f.pt(reach.0, across), self.f.pt(reach.1, across)];
        let (own, hair) = (self.own, self.hair);
        let error = self.theme.colors.error;
        match piece.look {
            Look::Nothing => {}
            Look::Low => line(b, along(low), Stroke::new(hair, own)),
            Look::WeakLow => dashed(b, along(low), Stroke::new(hair, own.gamma_multiply(2.0 * WEAK_ALPHA))),
            Look::High => fill(b, area, 0.0, own),
            Look::WeakHigh => {
                fill(b, area, 0.0, own.gamma_multiply(WEAK_ALPHA / 2.0));
                dashed(b, along(high), Stroke::new(hair, own.gamma_multiply(2.0 * WEAK_ALPHA)));
            }
            Look::Open => line(b, along(f32::midpoint(band.0, band.1)), Stroke::new(OPEN_PX, self.theme.colors.warn)),
            Look::Unknown => self.unknown(b, (reach, band), 1.0),
            Look::WeakUnknown => self.unknown(b, (reach, band), WEAK_ALPHA),
            Look::Mixed => fill(b, area, 0.0, own.gamma_multiply(MIXED_ALPHA)),
            Look::Band => {
                fill(b, area, 0.0, own.gamma_multiply(BAND_ALPHA));
            }
            Look::WeakBand => fill(b, area, 0.0, own.gamma_multiply(BAND_ALPHA * WEAK_ALPHA)),
            Look::Gap(cause) => self.gap(b, cause, (reach, band)),
        }
        if row.is_bus && piece.look.is_level() && piece.look != Look::Open {
            let (colour, alpha) = match piece.look {
                Look::Unknown => (error, 1.0),
                Look::WeakUnknown => (error, WEAK_ALPHA),
                Look::WeakBand => (own, WEAK_ALPHA),
                _ => (own, 1.0),
            };
            let stroke = Stroke::new(hair, colour.gamma_multiply(alpha));
            line(b, along(low), stroke);
            line(b, along(high), stroke);
            // where the value begins; at the lane's start it came from before
            if reach.0 > 0.0 {
                line(b, [self.f.pt(reach.0, band.0), self.f.pt(reach.0, band.1)], stroke);
            }
        }
    }

    fn unknown(&self, b: &mut Batch, (reach, band): ((f64, f64), (f32, f32)), alpha: f32) {
        let area = self.f.rect(reach.0, reach.1, band.0, band.1);
        fill(b, area, 0.0, self.theme.colors.error_bg);
        let anchor = hatch_anchor(self.f, reach, band, self.ppp);
        hatch(b, area, anchor, Slant::Rising, self.theme.colors.error.gamma_multiply(alpha), self.ppp);
    }

    /// A stretch not known, as the lanes of other tracks draw a hole of the kind.
    fn gap(&self, b: &mut Batch, cause: Option<GapCause>, (reach, band): ((f64, f64), (f32, f32))) {
        let Some(kind) = hole_of(cause) else { return };
        let look = eventfull_timeline::holes::look(&self.theme.colors, kind);
        let area = self.f.rect(reach.0, reach.1, band.0, band.1);
        fill(
            b,
            area,
            0.0,
            if look.fill == Color32::TRANSPARENT {
                self.theme.colors.bg
            } else {
                look.fill
            },
        );
        if let Some((lean, colour)) = look.hatch {
            let slant = if lean == Lean::Rising { Slant::Rising } else { Slant::Falling };
            hatch(b, area, hatch_anchor(self.f, reach, band, self.ppp), slant, colour, self.ppp);
        }
        if let Some(colour) = look.edges {
            for at in [reach.0, reach.1] {
                line(b, [self.f.pt(at, band.0), self.f.pt(at, band.1)], Stroke::new(self.hair, colour));
            }
        }
    }
}
