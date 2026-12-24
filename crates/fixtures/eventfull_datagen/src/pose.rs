//! A robot's pose in the plane, driving a figure-eight lap after lap: x and y in metres and the heading in radians from
//! +x towards +y, for the XY view (TL-150).
//!
//! The path is a lemniscate of Gerono, 2.4 m by 0.6 m. Variant 0 is the reference; each further variant drives a little
//! wider and slower with a wobble, as a rerun of the same course would, so runs of several variants draw as ghosts of
//! each other. Every pose is a pure function of the variant and the sample's index, through libm.

use core::f64::consts::TAU;

use eventfull_time::FloatSecs;

/// The poses' rate, samples a second.
pub const POSE_RATE_HZ: u32 = 1000;
/// The time a lap of variant 0 takes.
pub const LAP: FloatSecs = FloatSecs::of(8.0);
/// Half the figure's width and its height, metres.
const HALF_WIDTH_M: f64 = 1.2;
const HEIGHT_M: f64 = 0.6;
/// What each variant adds: to the figure's size, to its wobble in metres, and to the time a lap takes.
const VARIANT_WIDER: f64 = 0.03;
const VARIANT_WOBBLE_M: f64 = 0.012;
const VARIANT_SLOWER: f64 = 0.025;
/// Wobbles a lap.
const WOBBLE_PER_LAP: f64 = 5.0;

/// A pose: where the robot is and which way it points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Metres along x.
    pub x_m: f64,
    /// Metres along y.
    pub y_m: f64,
    /// Radians from +x towards +y: the direction of travel.
    pub heading_rad: f64,
}

/// The pose of `variant` at sample `k`, [POSE_RATE_HZ] samples a second.
///
/// ```
/// let p = eventfull_datagen::pose::figure_eight(0, 0);
/// assert_eq!((p.x_m, p.y_m), (0.0, 0.0));
/// ```
pub fn figure_eight(variant: u32, k: u64) -> Pose {
    let v = f64::from(variant);
    let t = k as f64 / f64::from(POSE_RATE_HZ);
    let th = TAU * t / (LAP.get() * (1.0 + VARIANT_SLOWER * v));
    let (a, b) = (HALF_WIDTH_M * (1.0 + VARIANT_WIDER * v), HEIGHT_M * (1.0 + VARIANT_WIDER * v));
    let w = VARIANT_WOBBLE_M * v;
    let x_m = a * libm::sin(th);
    let y_m = b * libm::sin(th) * libm::cos(th) + w * libm::sin(WOBBLE_PER_LAP * th);
    let dx = a * libm::cos(th);
    let dy = b * libm::cos(2.0 * th) + WOBBLE_PER_LAP * w * libm::cos(WOBBLE_PER_LAP * th);
    Pose { x_m, y_m, heading_rad: libm::atan2(dy, dx) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lap_closes_and_the_heading_follows_the_path() {
        let lap = (LAP.get() * f64::from(POSE_RATE_HZ)) as u64;
        let (a, b) = (figure_eight(0, 0), figure_eight(0, lap));
        assert!((a.x_m - b.x_m).abs() < 1e-9 && (a.y_m - b.y_m).abs() < 1e-9, "{a:?} {b:?}");
        for k in [10, 1234, 5000, 7777] {
            let (p, q) = (figure_eight(2, k), figure_eight(2, k + 1));
            let step = libm::atan2(q.y_m - p.y_m, q.x_m - p.x_m);
            let d = (step - p.heading_rad + TAU / 2.0).rem_euclid(TAU) - TAU / 2.0;
            assert!(d.abs() < 0.01, "sample {k}: heading {} against step {step}", p.heading_rad);
        }
    }
}
