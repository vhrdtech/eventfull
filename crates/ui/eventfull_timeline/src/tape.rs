//! How the lanes end where the project does (TL-311): a torn edge across every lane, and past it the
//! theme's quiet outside in place of the lane.
//!
//! The teeth reach outwards from the project's end, so nothing recorded lies past them. An end still growing is the
//! live edge: the outside starts there, with no tear.

use egui::epaint::Mesh;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};
use eventfull_view::Orientation;
use eventfull_view::events::Label;
use eventfull_view::tape::TapeEnds;

use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// A tooth's height across the lane, in points; a lane holds a whole number of them, so the edge runs on unbroken
/// from lane to lane.
const TOOTH_PX: f32 = 12.0;

/// How far a tooth reaches out, along the axis, in points.
const TOOTH_DEPTH_PX: f64 = 3.0;

/// The torn edge's line, in points.
const TEAR_PX: f32 = 1.0;

/// Paints the time outside the project over the background `body` of a lane, time running `o`: the theme's outside
/// past each of `ends`, and a torn edge where it is not live.
pub(crate) fn paint(painter: &Painter, (body, o): (Rect, Orientation), theme: &Theme, ends: &TapeEnds) {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let len = f64::from(match o {
        Orientation::Horizontal => body.width(),
        Orientation::Vertical => body.height(),
    });
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    if let Some(at) = ends.start {
        outside(&painter, &f, theme, (at, 0.0, true));
    }
    if let Some(at) = ends.end {
        outside(&painter, &f, theme, (at, len, !ends.live));
    }
}

/// `clip` cut to the part of a lane `body`, time running `o`, inside the project.
pub(crate) fn inside(clip: Rect, (body, o): (Rect, Orientation), ends: &TapeEnds) -> Rect {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let (mut min, mut max) = (clip.min, clip.max);
    if let Some(at) = ends.start {
        min = min.max(f.pt(at, 0.0));
    }
    if let Some(at) = ends.end {
        max = max.min(f.pt(at, f.thick()));
    }
    Rect { min, max }
}

/// How a label keeps inside the project's torn ends.
#[derive(Debug, PartialEq)]
pub(crate) enum Hold {
    /// As it is laid out.
    Whole,
    /// Moved off the tear, on a backing over what it covers there: with time down, where a line is no thicker than
    /// the text.
    Moved(Label),
    /// Cut before the tear to the text given: with time across.
    Short(Label, String),
    /// No room for a character of it before the tear.
    Out,
}

/// How the label `l` of `text`, time running `o`, keeps inside `ends`. A live edge holds none back: it moves on past
/// the label.
pub(crate) fn hold(painter: &Painter, theme: &Theme, (l, text): (&Label, &str), (o, ends): (Orientation, &TapeEnds)) -> Hold {
    let start = ends.start.unwrap_or(f64::NEG_INFINITY);
    let end = ends.end.filter(|_| !ends.live).unwrap_or(f64::INFINITY);
    let (a, b) = l.reach;
    if a >= start && b <= end {
        return Hold::Whole;
    }
    match o {
        Orientation::Vertical => {
            let by = if a < start { start - a } else { end - b };
            let mut l = l.clone();
            l.along0 += by;
            l.along1 += by;
            l.reach = (a + by, b + by);
            l.backed = true;
            Hold::Moved(l)
        }
        // a label follows its glyph, so with time across it never starts before the project does
        Orientation::Horizontal if b <= end => Hold::Whole,
        Orientation::Horizontal => {
            let (shown, _) = crate::cut::fit(painter, text, &theme.label_font(), (end - a).max(0.0) as f32);
            let width = crate::events::label_width(painter, theme)(&shown);
            if a + width > end || shown.starts_with(crate::cut::ELLIPSIS) {
                return Hold::Out;
            }
            let mut l = l.clone();
            l.reach.1 = a + width;
            l.along1 = l.along1.min(l.reach.1);
            Hold::Short(l, shown)
        }
    }
}

/// Fills lane `f` from `at` to `far` along it with the theme's outside, its edge at `at` torn or straight.
fn outside(painter: &Painter, f: &Frame, theme: &Theme, (at, far, torn): (f64, f64, bool)) {
    let edge = if torn {
        tear(f, at, far)
    } else {
        vec![f.pt(at, 0.0), f.pt(at, f.thick())]
    };
    let across = |p: &Pos2| match f.o {
        Orientation::Horizontal => p.y - f.rect.top(),
        Orientation::Vertical => p.x - f.rect.left(),
    };
    painter.add(strip(edge.iter().map(|&p| (p, f.pt(far, across(&p)))), theme.colors.outside));
    if torn {
        painter.add(Shape::line(edge, Stroke::new(TEAR_PX, theme.colors.ink3)));
    }
}

/// The points of a torn edge at `at` across lane `f`, its teeth towards `far`.
fn tear(f: &Frame, at: f64, far: f64) -> Vec<Pos2> {
    let teeth = (f.thick() / TOOTH_PX).round().max(1.0);
    let step = f.thick() / teeth;
    let tip = at + TOOTH_DEPTH_PX.copysign(far - at);
    let mut edge = vec![f.pt(at, 0.0)];
    let mut y = 0.0;
    while y < teeth {
        edge.push(f.pt(tip, (y + 0.5) * step));
        edge.push(f.pt(at, (y + 1.0) * step));
        y += 1.0;
    }
    edge
}

/// The area between the two sides of `pairs`, filled with `colour`.
fn strip(pairs: impl Iterator<Item = (Pos2, Pos2)>, colour: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    for (a, b) in pairs {
        let k = u32::try_from(mesh.vertices.len()).unwrap_or(u32::MAX);
        mesh.colored_vertex(a, colour);
        mesh.colored_vertex(b, colour);
        if k >= 2 {
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use eventfull_view::Orientation::{Horizontal, Vertical};
    use eventfull_view::events::{LabelKind, Severity};

    use super::*;

    const TEXT: &str = "bus off at node 12";

    /// How a label laid out from 100 points on keeps inside `ends`, and its width.
    fn held(o: Orientation, ends: impl Fn(f64) -> TapeEnds) -> (Hold, f64) {
        let mut out = None;
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let mut drawn = ctx.run_ui(egui::RawInput::default(), |ui| {
                if !crate::theme::install_fonts(ui.ctx()) {
                    return;
                }
                let theme = Theme::LIGHT;
                let width = crate::events::label_width(ui.painter(), &theme)(TEXT);
                let label = Label {
                    along0: 100.0,
                    along1: 100.0 + width,
                    reach: (100.0, 100.0 + width),
                    across0: 0.0,
                    across1: 16.0,
                    text: Default::default(),
                    severity: Severity::Normal,
                    kind: LabelKind::Item,
                    inside: false,
                    backed: false,
                    ordinals: 0..1,
                };
                out = Some((hold(ui.painter(), &theme, (&label, TEXT), (o, &ends(width))), width));
            });
            drawn.textures_delta.clear();
        }
        out.expect("the fonts are in from the second frame on")
    }

    fn ending(at: f64, live: bool) -> TapeEnds {
        TapeEnds { start: Some(0.0), end: Some(at), live }
    }

    #[test]
    fn a_label_is_whole_inside_the_project_and_at_a_live_edge() {
        assert_eq!(held(Horizontal, |w| ending(100.0 + w, false)).0, Hold::Whole);
        assert_eq!(held(Horizontal, |_| ending(110.0, true)).0, Hold::Whole);
    }

    #[test]
    fn a_label_is_cut_before_the_tear_or_left_out() {
        let (Hold::Short(l, shown), w) = held(Horizontal, |w| ending(100.0 + w / 2.0, false)) else {
            panic!("cut to half its room")
        };
        assert!(shown.ends_with(crate::cut::ELLIPSIS) && shown.len() > 3, "{shown}");
        assert!(l.reach.1 <= 100.0 + w / 2.0 && l.along1 <= l.reach.1, "{l:?}");
        assert_eq!(held(Horizontal, |_| ending(102.0, false)).0, Hold::Out);
    }

    #[test]
    fn with_time_down_a_label_moves_off_the_tear() {
        let (Hold::Moved(l), w) = held(Vertical, |w| ending(95.0 + w, false)) else {
            panic!("moved")
        };
        assert!((l.reach.1 - (95.0 + w)).abs() < 1e-9 && l.backed, "{l:?}");
        let before = |_| TapeEnds { start: Some(104.0), end: None, live: false };
        let (Hold::Moved(l), _) = held(Vertical, before) else {
            panic!("moved")
        };
        assert!((l.reach.0 - 104.0).abs() < 1e-9, "{l:?}");
    }
}
