//! How far the last frames moved the lanes' samples on screen (TL-197): while follow scrolls the data
//! ([FollowStyle::Scroll]), a series lane leaves its dots out once a frame moves them more than half their spacing
//! ([SeriesLane::hide_moving_dots](eventfull_view::series::SeriesLane::hide_moving_dots)).
//!
//! What moved them does not matter: a pan, a zoom, folds closing, another length of the axis. Each frame the times at
//! the ends of the axis's pieces are placed on the last frame's axis too; the farthest of them from its place now is
//! the frame's movement. A zoom moves times unevenly, so that farthest one counts for the whole lane.
//!
//! Movement varies with the frames' times and with what the host steps; the largest of the last [FRAMES] counts, so a
//! frame that moved nothing between two that moved far does not bring the dots back for a frame.

use eventfull_time::{AxisAnchor, FloatSecs};
use eventfull_view::{FollowStyle, Piece, TimeAxis, ViewState};

/// Frames whose movements count: the dots come back this many frames after the view stops.
pub(super) const FRAMES: usize = 8;

/// A movement under this many points is rounding of a still view, which would otherwise ask for frames for ever.
const STILL_PX: f64 = 0.01;

/// The axis of the last frame and the movements of the last [FRAMES].
#[derive(Debug, Default)]
pub(super) struct MotionWatch {
    /// What the last frame's axis counted from; none before the first frame.
    anchor: Option<AxisAnchor>,
    /// The last frame's pieces of true time, the buffer kept from frame to frame.
    pieces: Vec<Piece>,
    /// The points each of the last frames moved the samples by, in turn.
    recent: [f64; FRAMES],
    /// Where the next movement goes in [Self::recent].
    at: usize,
    /// The points the last frame moved the samples by, followed or not.
    step: f64,
    /// Seconds a point covered in the last frame, and whether that changed in it.
    scale: (f64, bool),
}

impl MotionWatch {
    /// Takes in this frame's `axis` and gives the most points a time on it moved in one of the last [FRAMES] frames:
    /// 0 while follow does not scroll the view in `style`, is off or let go.
    pub(super) fn frame(&mut self, view: &ViewState, style: FollowStyle, axis: &TimeAxis) -> f64 {
        let t = view.transport();
        let watched = style.hides_fast_dots() && t.is_following() && !t.is_detached();
        self.step = self.moved(view, axis);
        let moved = if watched { self.step } else { 0.0 };
        self.scale = (axis.s_per_px(), self.scale.0.to_bits() != axis.s_per_px().to_bits());
        self.anchor = Some(axis.anchor());
        self.pieces.clear();
        self.pieces.extend_from_slice(axis.pieces());
        if !watched {
            self.recent = [0.0; FRAMES];
            return 0.0;
        }
        if let Some(slot) = self.recent.get_mut(self.at) {
            *slot = moved;
        }
        self.at = (self.at + 1) % FRAMES;
        self.recent.iter().copied().fold(0.0, f64::max)
    }

    /// Whether the last frame moved the samples on screen, followed or not. A sweep draws them where they stand
    /// (TL-197), so under one, `swept`, only another scale moves them.
    pub(super) fn stepped(&self, swept: bool) -> bool {
        if swept { self.scale.1 } else { self.step > 0.0 }
    }

    /// The farthest a time on `axis` stands from where the last frame drew it, in points.
    fn moved(&self, view: &ViewState, axis: &TimeAxis) -> f64 {
        // a time from this frame's anchor to one from the last one's
        let shift = self.anchor.and_then(|a| a.offset_of(view.clock(), axis.anchor().tick));
        let Some(shift) = shift else { return 0.0 };
        let far = axis
            .pieces()
            .iter()
            .flat_map(|p| [(p.t0, p.along0), (p.t1, p.along1)])
            .filter_map(|(s, along)| Some((along_on(&self.pieces, s + shift)? - along).abs()))
            .fold(0.0, f64::max);
        if far < STILL_PX { 0.0 } else { far }
    }
}

/// Points along an axis of `pieces` at `s` from its anchor: inside a fold between its sides, past an end on the scale
/// of the piece there; none on an axis without pieces.
fn along_on(pieces: &[Piece], s: FloatSecs) -> Option<f64> {
    let i = pieces.iter().position(|p| s.get() <= p.t1.get()).unwrap_or(pieces.len().checked_sub(1)?);
    let p = pieces.get(i)?;
    match i.checked_sub(1).and_then(|j| pieces.get(j)) {
        Some(before) if s.get() < p.t0.get() => {
            Some(before.along1 + (s - before.t1).get() / (p.t0 - before.t1).get() * (p.along0 - before.along1))
        }
        _ => Some(p.along(s)),
    }
}
