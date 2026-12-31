//! The turn that numbers say by a convention, with what is wrong with them.

use core::f64::consts::PI;

use crate::{AngleOrder, AngleUnit, Direction, FormOwned, OrientationOwned, Turn};

/// How far a length may be from 1 before a person is told.
pub const LENGTH_TOLERANCE: f64 = 0.01;
/// The volume three unit axes span below which they lie in a plane and say no turn.
const FLAT: f64 = 1e-6;

/// An orientation: how the thing stands in a world whose Z is up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// From the thing's axes, X its nose, Y its left side and Z its top, to the world's.
    pub turn: Turn,
    /// What a person is told of the numbers it is drawn from.
    pub off: Option<Off>,
}

/// Numbers that are no turn as they stand, and near enough to draw one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Off {
    /// A length that should be 1: of a quaternion, or of the axis of a matrix that is the most off.
    Length(f64),
    /// The axes of a matrix are not at right angles: by this many radians at most.
    Skewed(f64),
}

/// Why numbers say no orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fault {
    /// A number is missing, infinite or not a number.
    NotFinite,
    /// The quaternion has length 0, or the axes of the matrix lie in a plane.
    Zero,
    /// The matrix mirrors its axes: its determinant is negative.
    Mirrored,
    /// The convention has a part only a newer version knows.
    Newer,
    /// There are more or fewer numbers than the form has.
    Count,
}

impl core::fmt::Display for Off {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Length(l) => write!(f, "length {l:.2}, not a rotation"),
            Self::Skewed(by) => write!(f, "axes {:.0}\u{b0} off a right angle, not a rotation", by.to_degrees()),
        }
    }
}

impl core::fmt::Display for Fault {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NotFinite => "no value",
            Self::Zero => "no value: its length is 0",
            Self::Mirrored => "mirrored axes, not a rotation",
            Self::Newer => "made by a newer version",
            Self::Count => "its numbers are not as many as its form has",
        })
    }
}

impl core::error::Error for Fault {}

impl AngleUnit {
    /// Radians in one of it; none for a unit of a newer version.
    pub fn radians(self) -> Option<f64> {
        match self {
            Self::Radians => Some(1.0),
            Self::Degrees => Some(PI / 180.0),
            Self::Turns => Some(2.0 * PI),
            Self::Unknown(_) => None,
        }
    }
}

impl FormOwned {
    /// How many numbers it is made of; none for a form of a newer version.
    pub fn parts(&self) -> Option<usize> {
        match self {
            Self::Quaternion { .. } => Some(4),
            Self::Angles { .. } => Some(3),
            Self::Matrix { .. } => Some(9),
            Self::Unknown(_) => None,
        }
    }

    /// The turn `values` say, in the order of [Self::sources], and what is off; angles in `radians_per` where the form
    /// states no unit.
    fn turn(&self, values: &[f64], radians_per: f64) -> Result<(Turn, Option<Off>), Fault> {
        if values.iter().any(|v| !v.is_finite()) {
            return Err(Fault::NotFinite);
        }
        match (self, values) {
            (Self::Quaternion { .. }, &[w, x, y, z]) => quaternion(Turn { w, x, y, z }),
            (Self::Angles { first, second, third, about, unit, .. }, &[a, b, c]) => {
                let per = match unit {
                    Some(unit) => unit.radians().ok_or(Fault::Newer)?,
                    None => radians_per,
                };
                let order = AngleOrder { axes: [*first, *second, *third], about: *about };
                let turn = Turn::of_angles(order, [a, b, c].map(|v| v * per));
                // an angle times its unit may pass the largest number
                if turn.is_finite() {
                    Ok((turn, None))
                } else {
                    Err(Fault::NotFinite)
                }
            }
            (Self::Matrix { .. }, &[a, b, c, d, e, f, g, h, i]) => matrix([[a, b, c], [d, e, f], [g, h, i]]),
            (Self::Unknown(_), _) => Err(Fault::Newer),
            _ => Err(Fault::Count),
        }
    }
}

/// `q` at length 1, and its length where it is off.
fn quaternion(q: Turn) -> Result<(Turn, Option<Off>), Fault> {
    let length = q.length();
    // a length so small or so large that no direction is left in it
    let turn = q.scaled(1.0 / length);
    if length == 0.0 || !turn.is_finite() || (turn.length() - 1.0).abs() > LENGTH_TOLERANCE {
        return Err(Fault::Zero);
    }
    Ok((turn, off_length(length)))
}

fn off_length(length: f64) -> Option<Off> {
    ((length - 1.0).abs() > LENGTH_TOLERANCE).then_some(Off::Length(length))
}

/// The turn of the matrix by rows `m`, and what is off.
fn matrix([r0, r1, r2]: [[f64; 3]; 3]) -> Result<(Turn, Option<Off>), Fault> {
    let ([a, b, c], [d, e, f], [g, h, i]) = (r0, r1, r2);
    let columns = [[a, d, g], [b, e, h], [c, f, i]];
    let lengths = columns.map(|[x, y, z]| libm::hypot(x, libm::hypot(y, z)));
    let [lx, ly, lz] = lengths;
    let unit = |[x, y, z]: [f64; 3], l: f64| [x / l, y / l, z / l];
    let [cx, cy, cz] = columns;
    let (x, y, z) = (unit(cx, lx), unit(cy, ly), unit(cz, lz));
    let volume = dot(cross(x, y), z);
    if volume.is_nan() || volume.abs() < FLAT {
        return Err(Fault::Zero);
    }
    if volume < 0.0 {
        return Err(Fault::Mirrored);
    }
    let worst = lengths.into_iter().fold(1.0, |w: f64, l| if (l - 1.0).abs() > (w - 1.0).abs() { l } else { w });
    let skew = [dot(x, y), dot(y, z), dot(z, x)]
        .into_iter()
        .fold(0.0, |s: f64, d| s.max(libm::asin(d.clamp(-1.0, 1.0)).abs()));
    let off = off_length(worst).or_else(|| (skew > LENGTH_TOLERANCE).then_some(Off::Skewed(skew)));
    // the nose is kept, the top put at right angles to it, the side follows
    let top = cross(x, y);
    let top = unit(top, libm::sqrt(dot(top, top)));
    let side = cross(top, x);
    let ([xx, xy, xz], [yx, yy, yz], [zx, zy, zz]) = (x, side, top);
    Ok((Turn::of_matrix([[xx, yx, zx], [xy, yy, zy], [xz, yz, zz]]), off))
}

fn cross([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> [f64; 3] {
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn dot([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> f64 {
    ax * bx + ay * by + az * bz
}

impl OrientationOwned {
    /// How the thing stands when the numbers are `values`, in the order of [FormOwned::sources]. Angles of a form without
    /// a unit are in the one the track states, `radians_per` radians each.
    ///
    /// # Errors
    ///
    /// The numbers say no orientation, or the convention is not known here: nothing is drawn, least of all no turn.
    pub fn pose(&self, values: &[f64], radians_per: f64) -> Result<Pose, Fault> {
        if self.is_newer() {
            return Err(Fault::Newer);
        }
        let (told, off) = self.form.turn(values, radians_per)?;
        let sensor = match self.direction {
            Direction::BodyToWorld => told,
            Direction::WorldToBody => told.back(),
            Direction::Unknown(_) => return Err(Fault::Newer),
        };
        let thing = self.mounting.map_or(sensor, |m| sensor.after(m.back()));
        Ok(Pose { turn: Turn::upright(self.up).after(thing), off })
    }
}
