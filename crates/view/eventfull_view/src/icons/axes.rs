//! What stands for a model where a painter has none: its three axes, looked at from the front right and above.
//!
//! The nose, X, is a thick line with an arrowhead and a short tail. The left side, Y, ends in a ring, and the top, Z, in a
//! crossbar, so the three are told apart without their colours too, at 24 points as well.

use eventfull_orientation::Turn;

use super::{IconPainter, IconPoint, IconRect, IconStroke, IconStyle};

/// Where the eye is, seen from the thing in the world's axes: Z up, X to the right and a little nearer. Of length 1.
///
/// A painter that draws a model looks at it from there too, without perspective, up being Z (TL-390).
pub const MODEL_EYE: [f64; 3] = [0.451_052, -0.751_754, 0.481_123];
/// The world's directions that point right and up on screen, at right angles to [MODEL_EYE].
const RIGHT: [f64; 3] = [0.857_493, 0.514_496, 0.0];
const UP: [f64; 3] = [-0.247_536, 0.412_560, 0.876_665];
/// The length of an axis, as a share of half the square's side: the marks at the ends have the rest.
const AXIS_SHARE: f32 = 0.82;
/// The length of the tail behind the nose, as a share of an axis.
const TAIL_SHARE: f64 = 0.4;
/// The length on screen, as a share of an axis, under which the nose points at the eye or away from it.
const END_ON_SHARE: f32 = 0.25;
/// How far away from the eye a tip is before it is drawn fainter.
const BEHIND: f64 = -0.2;
/// The alpha of an axis that points away.
const BEHIND_ALPHA: u8 = 150;

fn dot([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> f64 {
    ax * bx + ay * by + az * bz
}

/// The three axes of a thing, turned by `turn` from its own axes to the world's, in the square within `rect`.
pub fn paint_axes<P: IconPainter + ?Sized>(painter: &mut P, turn: Turn, rect: IconRect, style: &IconStyle) {
    let c = rect.centre();
    let r = (rect.side() / 2.0 - style.hairline_px).max(1.0) * AXIS_SHARE;
    #[expect(clippy::cast_possible_truncation, reason = "a place on screen")]
    let on_screen = |v: [f64; 3]| -> IconPoint { [c[0] + dot(v, RIGHT) as f32 * r, c[1] - dot(v, UP) as f32 * r] };
    let mut axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .map(|axis| turn.turned(axis))
        .into_iter()
        .zip(style.axes)
        .enumerate()
        .map(|(k, (tip, colour))| (k, tip, colour, dot(tip, MODEL_EYE)))
        .collect::<Vec<_>>();
    // the farthest first, so what is nearer lies over it
    axes.sort_by(|a, b| a.3.total_cmp(&b.3));
    let mark = (r * 0.2).max(1.5);
    for (k, tip, colour, depth) in axes {
        let colour = if depth < BEHIND { colour.with_alpha(BEHIND_ALPHA) } else { colour };
        let at = on_screen(tip);
        let (dx, dy) = (at[0] - c[0], at[1] - c[1]);
        let length = dx.hypot(dy);
        let along = if length > 0.01 { [dx / length, dy / length] } else { [1.0, 0.0] };
        let across = [-along[1], along[0]];
        let beside = |by: f32| [at[0] + across[0] * by, at[1] + across[1] * by];
        let line = IconStroke::new(style.line_px, colour);
        match k {
            0 => {
                painter.line(on_screen(tip.map(|v| -v * TAIL_SHARE)), c, IconStroke::new(style.line_px, style.faint));
                if length < r * END_ON_SHARE {
                    // filled where it comes at the eye, hollow where it goes away
                    painter.circle(at, mark * 1.4, (depth > 0.0).then_some(colour), Some(line));
                    continue;
                }
                let head = (length * 0.5).min(mark * 2.4);
                let neck = [at[0] - along[0] * head, at[1] - along[1] * head];
                painter.line(c, neck, IconStroke::new(style.line_px * 1.6, colour));
                let side = |by: f32| [neck[0] + across[0] * by, neck[1] + across[1] * by];
                painter.polygon(&[at, side(mark), side(-mark)], colour);
            }
            1 => {
                let ring = mark * 0.75;
                let to = (length - ring).max(0.0);
                painter.line(c, [c[0] + along[0] * to, c[1] + along[1] * to], line);
                painter.circle(at, ring, None, Some(line));
            }
            _ => {
                painter.line(c, at, line);
                painter.line(beside(-mark), beside(mark), line);
            }
        }
    }
}
