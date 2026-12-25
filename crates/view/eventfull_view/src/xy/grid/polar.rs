//! Rings of round radii and spokes about the origin.

use core::f64::consts::{PI, TAU};

use super::{Axis, BOTTOM_PX, GridAnchor, GridInput, GridLabel, GridLayout, GridWeight, LABEL_GAP_PX, LINES_MAX, TOP_PX, digits_for};
use crate::heatmap::round_step;
use crate::series::DisplayUnit;

/// The least distance between two rings, in points.
const RING_PX: f64 = 56.0;
/// How far a ring's chords may leave its circle, in points.
const CHORD_PX: f64 = 0.1;
/// Spokes in a turn, 30 degrees apart.
const SPOKES: u32 = 12;
/// How far from the view's edge a spoke's angle stands along it, in points.
const ANGLE_PX: f64 = 16.0;
/// The room an angle takes: one nearer to another than this is left out.
const ANGLE_ROOM_PX: [f64; 2] = [34.0, 14.0];

impl GridLayout {
    /// Rings a round radius apart and spokes 30 degrees apart about the origin, the radii on the origin's row, or on the
    /// nearest row the view shows.
    pub(super) fn polar(&mut self, input: &GridInput<'_>) {
        let half = input.size_px.map(|s| s / 2.0);
        let origin = input.transform.to_screen([0.0, 0.0]);
        self.spokes(input, origin);
        let step = round_step(RING_PX / input.transform.px_per_unit());
        let step_px = step * input.transform.px_per_unit();
        let outside = Axis::BOTH.map(|a| (a.of(origin).abs() - a.of(half)).max(0.0));
        let nearest = outside[0].hypot(outside[1]);
        let farthest = (origin[0].abs() + half[0]).hypot(origin[1].abs() + half[1]);
        let first = (nearest / step_px).ceil().max(1.0);
        let count = ((farthest / step_px).floor() - first + 1.0).clamp(0.0, LINES_MAX) as u32;
        let unit = DisplayUnit::from(input.units[0]);
        let digits = digits_for(input, Axis::X, step, unit);
        let row = origin[1].clamp(TOP_PX - half[1], half[1] - BOTTOM_PX);
        let seen = seen_from(origin, half);
        for k in 0..count {
            let i = first + f64::from(k);
            let r = i * step_px;
            self.rings.push(arc(origin, r, seen));
            let along = r.mul_add(r, -(row - origin[1]).powi(2));
            if along < 0.0 {
                continue;
            }
            let along = along.sqrt();
            let shown = |x: &f64| *x > -half[0] && *x < half[0] - RING_PX;
            if let Some(x) = [origin[0] + along, origin[0] - along].into_iter().find(shown) {
                let at = [x + LABEL_GAP_PX, row - LABEL_GAP_PX].map(|v| v as f32);
                let text = digits.tick_shown(i * step, unit).to_string();
                self.labels.push(GridLabel { at, anchor: GridAnchor::LeftBottom, text });
            }
        }
    }

    /// The spokes from `origin`, each with its angle by the view's edge while the origin is in view and the
    /// angle has room.
    fn spokes(&mut self, input: &GridInput<'_>, origin: [f64; 2]) {
        let half = input.size_px.map(|s| s / 2.0);
        let inside = origin[0].abs() < half[0] && origin[1].abs() < half[1];
        let reach = 2.0 * (origin[0].abs() + origin[1].abs() + half[0] + half[1]);
        for k in 0..SPOKES {
            let d = input.transform.direction(f64::from(k) * TAU / f64::from(SPOKES));
            let to = [origin[0] + d[0] * reach, origin[1] + d[1] * reach];
            let weight = if k % 3 == 0 { GridWeight::Axis } else { GridWeight::Minor };
            let Some(edge) = self.cut(input, (origin, to), weight) else {
                continue;
            };
            let at = Axis::BOTH.map(|a| a.of(edge) - a.of(d) * ANGLE_PX);
            // the horizontal spokes hold the radii
            let free = k % (SPOKES / 2) != 0 && at[1] > TOP_PX - half[1];
            let clear = self
                .labels
                .iter()
                .all(|l| l.at.iter().zip(at).zip(ANGLE_ROOM_PX).any(|((l, at), room)| (f64::from(*l) - at).abs() >= room));
            if inside && free && clear {
                let text = format!("{}°", k * 360 / SPOKES);
                self.labels.push(GridLabel { at: at.map(|v| v as f32), anchor: GridAnchor::Center, text });
            }
        }
    }
}

/// The angles from `origin` under which a view `half` points either way is seen: where they start and how far they go.
fn seen_from(origin: [f64; 2], half: [f64; 2]) -> (f64, f64) {
    if origin[0].abs() <= half[0] && origin[1].abs() <= half[1] {
        return (0.0, TAU);
    }
    let middle = (-origin[1]).atan2(-origin[0]);
    let off = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(sx, sy)| {
        let a = (sy * half[1] - origin[1]).atan2(sx * half[0] - origin[0]) - middle;
        (a + PI).rem_euclid(TAU) - PI
    });
    let (lo, hi) = off.into_iter().fold((0.0_f64, 0.0_f64), |(lo, hi), a| (lo.min(a), hi.max(a)));
    (middle + lo, hi - lo)
}

/// The arc of radius `r` about `origin` over `(from, span)`, in chords that stay within [CHORD_PX] of it.
pub(super) fn arc(origin: [f64; 2], r: f64, (from, span): (f64, f64)) -> Vec<[f32; 2]> {
    const CHORDS_MAX: f64 = 4096.0;
    let n = (span / (8.0 * CHORD_PX / r).sqrt()).ceil().clamp(2.0, CHORDS_MAX);
    (0..=n as u32)
        .map(|k| {
            let (sin, cos) = (from + span * f64::from(k) / n).sin_cos();
            [(origin[0] + r * cos) as f32, (origin[1] + r * sin) as f32]
        })
        .collect()
}
