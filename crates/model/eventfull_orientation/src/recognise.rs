//! The conventions that names and units say by themselves.

use crate::{About, Axis, FormOwned, OrientationOwned, SourceOwned};

/// Names of a quaternion's parts, w first: each row is one way to say them.
const QUATERNIONS: [[&str; 4]; 2] = [["w", "x", "y", "z"], ["real", "i", "j", "k"]];
/// Names of the angles about X, Y and Z.
const ANGLES: [&str; 3] = ["roll", "pitch", "yaw"];

/// A number of a track with its name.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedPart {
    /// Its whole name, names joined by dots: `imu.attitude.w`.
    pub name: String,
    /// Where it is read.
    pub source: SourceOwned,
    /// Whether its unit is one of an angle.
    pub is_angle: bool,
}

impl NamedPart {
    /// The name's last part, and what stands before it.
    fn split(&self) -> (&str, &str) {
        self.name.rsplit_once('.').unwrap_or(("", &self.name))
    }
}

/// The orientations that `parts` name.
///
/// Numbers called w, x, y, z or i, j, k, real side by side, or roll, pitch and yaw in a unit of angle. Each is named by
/// what stands before its parts, and takes the usual rest: body to world, Z up.
///
/// Upper and lower case are alike. Numbers without such names are never one, however many there are.
pub fn recognise(parts: &[NamedPart]) -> Vec<OrientationOwned> {
    let mut groups: Vec<&str> = Vec::new();
    for part in parts {
        let (group, _) = part.split();
        if !groups.contains(&group) {
            groups.push(group);
        }
    }
    let mut found = Vec::new();
    for group in groups {
        let one = |name: &str| {
            let mut of = parts.iter().filter(|p| p.split().0 == group && p.split().1.eq_ignore_ascii_case(name));
            // two of one name say nothing of which is meant
            of.next().filter(|_| of.next().is_none())
        };
        let quaternion = QUATERNIONS.iter().find_map(|[w, x, y, z]| {
            let source = |name| one(name).map(|p| p.source.clone());
            Some(FormOwned::Quaternion { w: source(w)?, x: source(x)?, y: source(y)?, z: source(z)? })
        });
        let angles = || {
            let values: Option<Vec<_>> = ANGLES.iter().map(|n| one(n).filter(|p| p.is_angle).map(|p| p.source.clone())).collect();
            Some(FormOwned::Angles {
                first: Axis::X,
                second: Axis::Y,
                third: Axis::Z,
                about: About::Fixed,
                unit: None,
                values: values?,
            })
        };
        if let Some(form) = quaternion.or_else(angles) {
            found.push(OrientationOwned { name: group.to_owned(), ..OrientationOwned::of(form) });
        }
    }
    if let [only] = found.as_mut_slice() {
        only.name.clear();
    }
    found
}
