//! The hover card of a row's mark of zero past its range (TL-308).

use egui::{Painter, Pos2, Rect, vec2};
use eventfull_view::TimeAxis;
use eventfull_view::arrange::{Arrangement, Hit};

use super::Timeline;
use crate::frame::{Frame, PixelGrid};
use crate::lane::layout::LaneBody;
use crate::lane_view::ViewHit;
use crate::theme::Theme;
use crate::zero::{ZERO_OUTSIDE, row_at};

impl Timeline {
    /// The mark of zero past its row's range under `hit` in a series lane as its card: a subject naming the lane and
    /// the row, and its title.
    pub(super) fn zero_hit(
        &self,
        painter: &Painter,
        theme: &Theme,
        (a, axis): (&Arrangement, &TimeAxis),
        hit: &Hit,
    ) -> Option<(String, ViewHit)> {
        let Hit::Lane { slot, along, across } = *hit else { return None };
        let s = a.slots.get(slot)?;
        // the host's rows alone carry the marks, whichever layer is active
        let track = s.track()?;
        let Some(LaneBody::Series(lane)) = self.shown.lanes.get(&track) else {
            return None;
        };
        let at = self.request.lanes.iter().find(|l| l.track == track).map_or(0.0, |l| l.at_px);
        let (w, h) = (s.body.width(), s.body.height());
        let f = Frame {
            rect: Rect::from_min_size(Pos2::ZERO, vec2(w, h)),
            o: a.orientation,
            k: 1.0,
            pixels: PixelGrid::POINTS,
        };
        let row = row_at(painter, &f, theme, (lane, self.tape_ends(axis).as_ref()), (f64::from(along), across - at))?;
        Some((
            format!("zero {track:?} {row}"),
            ViewHit {
                span: None,
                span_moment: None,
                items: Vec::new(),
                title: ZERO_OUTSIDE.to_owned(),
                lines: Vec::new(),
            },
        ))
    }
}
