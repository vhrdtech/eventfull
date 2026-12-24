//! The shape a path over the window draws on the lanes (TL-365): for a host whose tool draws over its whole window, not
//! only over a timeline.
//!
//! [`Timeline::path_shape`] takes the tool's kind and the pointer's path in window points and answers with the [Shape]
//! the timeline's own tool draws for that drag, or with the part of it on the lanes where the path leaves them.

use egui::{Pos2, Rect};
use eventfull_view::arrange::Arrangement;
use eventfull_view::shape::{PIECES_MAX, Shape, ShapeKind, clip_to_rect};
use eventfull_view::{TimeAxis, Window, WindowError};

use super::{Timeline, window};
use crate::window::Ground;

/// What a path over the window draws on a timeline's lanes (TL-365).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathOver {
    /// The whole path lies on the lanes: the shape the timeline's own tool draws for it.
    Lanes(Shape),
    /// The path leaves the lanes: the shape of the part that lies on them.
    Partly(Shape),
    /// The path crosses no lane.
    Nothing,
}

impl PathOver {
    /// The shape on the lanes, of the whole path or of a part.
    pub fn shape(&self) -> Option<&Shape> {
        match self {
            Self::Lanes(s) | Self::Partly(s) => Some(s),
            Self::Nothing => None,
        }
    }
}

/// Where the last frame drew the lanes.
#[derive(Debug)]
pub(super) struct DrawnLanes {
    /// Where the window was drawn.
    pub(super) origin: Pos2,
    /// Where its parts sat.
    pub(super) a: Arrangement,
    /// The axis along the lanes.
    pub(super) axis: TimeAxis,
    /// The window of time the axis showed.
    pub(super) window: Window,
}

impl Timeline {
    /// The shape a drag of the `kind` tool through `path`, in window points, draws on the lanes as last shown (TL-365).
    ///
    /// A rectangle's corners are the path's first and last points, as in a drag; a lasso closes from its last point to
    /// its first. The path is the pointer's, from the press on. A shape tool set on the timeline
    /// ([Self::set_select_tool]) keeps the window drawn unrolled, so the lanes run in one stretch under the path.
    ///
    /// # Errors
    ///
    /// A tick the view's clock does not reach.
    pub fn path_shape(&self, kind: ShapeKind, path: &[Pos2]) -> Result<PathOver, WindowError> {
        let Some(drawn) = &self.drawn_lanes else {
            return Ok(PathOver::Nothing);
        };
        let ground = Ground {
            origin: drawn.origin,
            a: &drawn.a,
            axis: &drawn.axis,
            window: drawn.window,
            clock: &self.request.clock,
        };
        let points = match (kind, path) {
            (ShapeKind::Rect, [first, .., last]) => vec![*first, *last],
            _ => path.to_vec(),
        };
        if points.iter().any(|p| !p.is_finite()) {
            return Ok(PathOver::Nothing);
        }
        let area = window::rect(drawn.origin, drawn.a.lanes_area());
        let whole = points.iter().all(|p| area.contains(*p));
        let runs = if whole { vec![points] } else { inside(kind, &points, area) };
        let mut pieces = Vec::new();
        for run in runs {
            pieces.extend(ground.shape(kind, &run)?.iter().flat_map(Shape::pieces).cloned());
            if pieces.len() >= PIECES_MAX {
                pieces.truncate(PIECES_MAX);
                break;
            }
        }
        let shape = Shape::new(kind, pieces).map(|s| self.on_values(&s, &drawn.a));
        Ok(match shape {
            Some(s) if whole => PathOver::Lanes(s),
            Some(s) => PathOver::Partly(s),
            None => PathOver::Nothing,
        })
    }
}

/// The parts of a `kind` tool's path through `points` inside `area`, each a path of its own.
fn inside(kind: ShapeKind, points: &[Pos2], area: Rect) -> Vec<Vec<Pos2>> {
    if let (ShapeKind::Rect, [a, b]) = (kind, points) {
        let meets = Rect::from_two_pos(*a, *b).intersects(area);
        return if meets {
            vec![vec![a.clamp(area.min, area.max), b.clamp(area.min, area.max)]]
        } else {
            Vec::new()
        };
    }
    let plane: Vec<[f64; 2]> = points.iter().map(|p| [f64::from(p.x), f64::from(p.y)]).collect();
    let corner = |p: Pos2| [f64::from(p.x), f64::from(p.y)];
    #[expect(clippy::cast_possible_truncation, reason = "points on the screen")]
    let back = |[x, y]: [f64; 2]| Pos2::new(x as f32, y as f32);
    clip_to_rect(&plane, kind.closed(), corner(area.min), corner(area.max))
        .into_iter()
        .map(|run| run.into_iter().map(back).collect())
        .collect()
}
