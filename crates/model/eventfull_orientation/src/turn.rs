//! A turn as a unit quaternion, and the ways it is made: about an axis, from angles, from a matrix, between two others.

use core::f64::consts::{FRAC_PI_2, PI};

use shrink_wrap::prelude::*;

use crate::{About, Axis, AxisDirection};

/// The cosine of half an angle from which two turns are so near that a straight line between them is as good.
const NEAR: f64 = 0.999_999;
/// How far a direction may be from an axis and still lie along it, in radians: 0.05 degrees, below which [Turn::words] says 0.
const ALONG: f64 = 0.05 * PI / 180.0;
/// The length of the nose's shadow on the ground below which it points straight up or down, and roll and yaw are one turn.
const UPRIGHT: f64 = 1e-6;

/// A turn as a quaternion, w first. It takes a direction from the axes it turns to those it turns them into.
///
/// `q` and `-q` are the same turn. Of length 1, but for one read from a file, which is checked before use.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Turn {
    pub w: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// The order angles are turned in: about three axes, no two in a row the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AngleOrder {
    pub axes: [Axis; 3],
    pub about: About,
}

impl Default for Turn {
    fn default() -> Self {
        Self::NONE
    }
}

impl Turn {
    /// No turn.
    pub const NONE: Self = Self { w: 1.0, x: 0.0, y: 0.0, z: 0.0 };

    /// The turn by `angle` radians about `axis`, counterclockwise when looked at from its tip; none about an axis of a
    /// newer version.
    pub fn about(axis: Axis, angle: f64) -> Self {
        let (s, w) = libm::sincos(angle / 2.0);
        match axis {
            Axis::X => Self { w, x: s, y: 0.0, z: 0.0 },
            Axis::Y => Self { w, x: 0.0, y: s, z: 0.0 },
            Axis::Z => Self { w, x: 0.0, y: 0.0, z: s },
            Axis::Unknown(_) => Self::NONE,
        }
    }

    /// The turn by `angles` radians in `order`.
    pub fn of_angles(order: AngleOrder, angles: [f64; 3]) -> Self {
        let [a, b, c] = order.axes;
        let [i, j, k] = angles;
        let (a, b, c) = (Self::about(a, i), Self::about(b, j), Self::about(c, k));
        match order.about {
            About::Turning => a.after(b).after(c),
            About::Fixed | About::Unknown(_) => c.after(b).after(a),
        }
    }

    /// The turn whose matrix by rows is `m`: its columns are the turned axes, of length 1 and at right angles.
    ///
    /// Each branch divides by the largest part, so no turn loses digits.
    pub(crate) fn of_matrix([r0, r1, r2]: [[f64; 3]; 3]) -> Self {
        let ([xx, xy, xz], [yx, yy, yz], [zx, zy, zz]) = (r0, r1, r2);
        let q = if xx + yy + zz > 0.0 {
            Self { w: 1.0 + xx + yy + zz, x: zy - yz, y: xz - zx, z: yx - xy }
        } else if xx >= yy && xx >= zz {
            Self { w: zy - yz, x: 1.0 + xx - yy - zz, y: xy + yx, z: xz + zx }
        } else if yy >= zz {
            Self { w: xz - zx, x: xy + yx, y: 1.0 - xx + yy - zz, z: yz + zy }
        } else {
            Self { w: yx - xy, x: xz + zx, y: yz + zy, z: 1.0 - xx - yy + zz }
        };
        q.scaled(1.0 / q.length())
    }

    /// The turn that takes the world's axis `up` to Z the short way; for Z down, half a turn about X.
    pub fn upright(up: AxisDirection) -> Self {
        match up {
            AxisDirection::PlusX => Self::about(Axis::Y, -FRAC_PI_2),
            AxisDirection::MinusX => Self::about(Axis::Y, FRAC_PI_2),
            AxisDirection::PlusY => Self::about(Axis::X, FRAC_PI_2),
            AxisDirection::MinusY => Self::about(Axis::X, -FRAC_PI_2),
            AxisDirection::PlusZ | AxisDirection::Unknown(_) => Self::NONE,
            AxisDirection::MinusZ => Self { w: 0.0, x: 1.0, y: 0.0, z: 0.0 },
        }
    }

    /// Its length: 1 for a turn.
    pub fn length(self) -> f64 {
        libm::hypot(libm::hypot(self.w, self.x), libm::hypot(self.y, self.z))
    }

    /// Whether each part is a finite number.
    pub fn is_finite(self) -> bool {
        self.parts().iter().all(|p| p.is_finite())
    }

    /// Its parts, w first.
    pub fn parts(self) -> [f64; 4] {
        [self.w, self.x, self.y, self.z]
    }

    pub(crate) fn scaled(self, by: f64) -> Self {
        Self { w: self.w * by, x: self.x * by, y: self.y * by, z: self.z * by }
    }

    /// The turn back.
    #[must_use]
    pub fn back(self) -> Self {
        Self { w: self.w, x: -self.x, y: -self.y, z: -self.z }
    }

    /// `first`, then this turn.
    #[must_use]
    pub fn after(self, first: Self) -> Self {
        let (a, b) = (self, first);
        Self {
            w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
            x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        }
    }

    /// `[x, y, z]` turned.
    pub fn turned(self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let v = Self { w: 0.0, x, y, z };
        let r = self.after(v).after(self.back());
        [r.x, r.y, r.z]
    }

    /// Its roll, pitch and yaw in radians, as [AngleOrder::ROLL_PITCH_YAW] takes them: pitch within a quarter turn, the others
    /// within a half turn. Straight up or down, where roll and yaw turn about one line, all of it is yaw.
    pub fn roll_pitch_yaw(self) -> [f64; 3] {
        let [nose_x, nose_y, nose_z] = self.turned([1.0, 0.0, 0.0]);
        let [left_x, left_y, left_z] = self.turned([0.0, 1.0, 0.0]);
        let [_, _, top_z] = self.turned([0.0, 0.0, 1.0]);
        let level = libm::hypot(nose_x, nose_y);
        let pitch = libm::atan2(-nose_z, level);
        if level < UPRIGHT {
            return [0.0, pitch, libm::atan2(-left_x, left_y)];
        }
        [libm::atan2(left_z, top_z), pitch, libm::atan2(nose_y, nose_x)]
    }

    /// The angle from this turn to `other` in radians, the shorter way round: 0 to a half turn.
    pub fn angle_to(self, other: Self) -> f64 {
        let d = other.after(self.back());
        let across = libm::hypot(d.x, libm::hypot(d.y, d.z));
        2.0 * libm::atan2(across, d.w.abs())
    }

    /// The turn at `share` of the way from this one, 0, to `to`, 1, at an even speed and the shorter way round: a
    /// quaternion that changes its sign between two samples is the same turn.
    #[must_use]
    pub fn between(self, to: Self, share: f64) -> Self {
        let dot = self.w * to.w + self.x * to.x + self.y * to.y + self.z * to.z;
        let (dot, sign) = if dot < 0.0 { (-dot, -1.0) } else { (dot, 1.0) };
        let (from, on) = if dot > NEAR {
            (1.0 - share, share)
        } else {
            let half = libm::acos(dot.min(1.0));
            let s = libm::sin(half);
            (libm::sin((1.0 - share) * half) / s, libm::sin(share * half) / s)
        };
        let (a, b) = (self.scaled(from), to.scaled(on * sign));
        let q = Self { w: a.w + b.w, x: a.x + b.x, y: a.y + b.y, z: a.z + b.z };
        q.scaled(1.0 / q.length())
    }

    /// The 24 ways a sensor can sit at right angles: from its axes to the thing's, no turn first.
    pub fn right_angled() -> [Self; 24] {
        let mut out = [Self::NONE; 24];
        // the thing's top on each of six sides, then a quarter turn at a time about it
        let sides = [
            Self::NONE,
            Self::about(Axis::X, PI),
            Self::about(Axis::X, FRAC_PI_2),
            Self::about(Axis::X, -FRAC_PI_2),
            Self::about(Axis::Y, FRAC_PI_2),
            Self::about(Axis::Y, -FRAC_PI_2),
        ];
        let turns = sides
            .into_iter()
            .flat_map(|side| (0..4_u8).map(move |k| Self::about(Axis::Z, f64::from(k) * FRAC_PI_2).after(side)));
        for (slot, turn) in out.iter_mut().zip(turns) {
            *slot = turn;
        }
        out
    }
}

impl AxisDirection {
    /// The way along an axis that the direction `v`, of length 1, points; none between the axes.
    pub fn along([x, y, z]: [f64; 3]) -> Option<Self> {
        let is_none = |v: f64| v.abs() < ALONG;
        match (is_none(x), is_none(y), is_none(z)) {
            (false, true, true) => Some(if x > 0.0 { Self::PlusX } else { Self::MinusX }),
            (true, false, true) => Some(if y > 0.0 { Self::PlusY } else { Self::MinusY }),
            (true, true, false) => Some(if z > 0.0 { Self::PlusZ } else { Self::MinusZ }),
            _ => None,
        }
    }
}

impl AngleOrder {
    /// Roll, pitch and yaw about the world's axes, X first, as ROS and URDF have it. The same as yaw, pitch and roll
    /// about the axes turned.
    pub const ROLL_PITCH_YAW: Self = Self { axes: [Axis::X, Axis::Y, Axis::Z], about: About::Fixed };

    /// The axes of each of the 12 orders: the six of three axes first.
    pub const AXES: [[Axis; 3]; 12] = {
        use Axis::{X, Y, Z};
        [
            [X, Y, Z],
            [X, Z, Y],
            [Y, X, Z],
            [Y, Z, X],
            [Z, X, Y],
            [Z, Y, X],
            [X, Y, X],
            [X, Z, X],
            [Y, X, Y],
            [Y, Z, Y],
            [Z, X, Z],
            [Z, Y, Z],
        ]
    };
}
