//! A convention in words: `wxyz, body to world, Z up`, and a turn: `roll 10.0°, pitch 0.0°, yaw 30.0°`.

use crate::{About, AngleUnit, Axis, AxisDirection, Direction, FormOwned, OrientationOwned, PartAtOwned, SourceOwned, Turn};

/// The letters of a quaternion's parts, in the order of [FormOwned::sources].
const LETTERS: [char; 4] = ['w', 'x', 'y', 'z'];

impl Axis {
    /// `X`.
    pub fn name(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Unknown(_) => "?",
        }
    }
}

impl AxisDirection {
    /// The six, Z up first.
    pub const ALL: [Self; 6] = [Self::PlusZ, Self::MinusZ, Self::PlusY, Self::MinusY, Self::PlusX, Self::MinusX];

    /// `Z up`, or `Z down` where the axis points down.
    pub fn up_name(self) -> &'static str {
        match self {
            Self::PlusX => "X up",
            Self::MinusX => "X down",
            Self::PlusY => "Y up",
            Self::MinusY => "Y down",
            Self::PlusZ => "Z up",
            Self::MinusZ => "Z down",
            Self::Unknown(_) => "made by a newer version",
        }
    }
}

impl Direction {
    /// `body to world`.
    pub fn name(self) -> &'static str {
        match self {
            Self::BodyToWorld => "body to world",
            Self::WorldToBody => "world to body",
            Self::Unknown(_) => "made by a newer version",
        }
    }
}

impl AngleUnit {
    /// `degrees`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Radians => "radians",
            Self::Degrees => "degrees",
            Self::Turns => "turns",
            Self::Unknown(_) => "made by a newer version",
        }
    }
}

/// The place of `source` among numbers side by side, and what they are side by side in: channels of one track, or
/// elements of one array.
fn place(source: &SourceOwned) -> Option<(String, u32)> {
    let within = source.track.map(|t| t.0);
    match &source.at {
        PartAtOwned::Channel(c) => Some((format!("{within:?}"), *c)),
        PartAtOwned::Field(path) => {
            let (list, k) = path.rsplit_once('.').unwrap_or(("", path));
            Some((format!("{within:?} {list}"), k.parse().ok()?))
        }
        PartAtOwned::Unknown(_) => None,
    }
}

/// The places of `sources`, where all are side by side.
fn places(sources: &[&SourceOwned]) -> Option<Vec<u32>> {
    let all: Vec<(String, u32)> = sources.iter().map(|s| place(s)).collect::<Option<_>>()?;
    let (list, _) = all.first()?;
    all.iter().all(|(l, _)| l == list).then(|| all.iter().map(|(_, k)| *k).collect())
}

impl FormOwned {
    /// What the numbers are and their order: `wxyz`, `quaternion by names`, `angles XYZ about fixed axes`, `matrix by rows`.
    pub fn words(&self) -> String {
        let sources = self.sources();
        match self {
            Self::Quaternion { .. } => {
                let Some(places) = places(&sources) else {
                    return "quaternion by names".to_owned();
                };
                let mut order: Vec<(u32, char)> = places.into_iter().zip(LETTERS).collect();
                order.sort_unstable();
                order.into_iter().map(|(_, letter)| letter).collect()
            }
            Self::Angles { first, second, third, about, unit, .. } => {
                let about = match about {
                    About::Fixed => "fixed axes",
                    About::Turning => "turning axes",
                    About::Unknown(_) => return "made by a newer version".to_owned(),
                };
                let unit = unit.map_or(String::new(), |u| format!(" in {}", u.name()));
                format!("angles {}{}{} about {about}{unit}", first.name(), second.name(), third.name())
            }
            Self::Matrix { .. } => {
                let places = places(&sources).unwrap_or_default();
                let from = places.iter().min().copied().unwrap_or_default();
                let is = |order: [u32; 9]| places.iter().map(|p| p - from).eq(order);
                if is([0, 1, 2, 3, 4, 5, 6, 7, 8]) {
                    "matrix by rows".to_owned()
                } else if is([0, 3, 6, 1, 4, 7, 2, 5, 8]) {
                    "matrix by columns".to_owned()
                } else {
                    "matrix".to_owned()
                }
            }
            Self::Unknown(_) => "made by a newer version".to_owned(),
        }
    }
}

/// How a mounting is told: where the thing's nose and top point along the sensor's axes, `sensor turned: nose -Y, top Z`.
fn mounting_words(mounting: Turn) -> String {
    let along = |of: [f64; 3]| {
        Some(match AxisDirection::along(mounting.back().turned(of))? {
            AxisDirection::PlusX => "X",
            AxisDirection::MinusX => "-X",
            AxisDirection::PlusY => "Y",
            AxisDirection::MinusY => "-Y",
            AxisDirection::PlusZ => "Z",
            AxisDirection::MinusZ => "-Z",
            AxisDirection::Unknown(_) => return None,
        })
    };
    match (along([1.0, 0.0, 0.0]), along([0.0, 0.0, 1.0])) {
        (Some(nose), Some(top)) if nose == "X" && top == "Z" => "sensor straight".to_owned(),
        (Some(nose), Some(top)) => format!("sensor's {nose} to the nose, its {top} to the top"),
        _ => format!("sensor turned by {:.1}\u{b0}", Turn::NONE.angle_to(mounting).to_degrees()),
    }
}

/// `radians` in degrees to a tenth, with a true minus sign and no zero or half turn that has one.
fn degrees(radians: f64) -> String {
    let text = format!("{:.1}", radians.to_degrees().abs());
    let is_minus = radians < 0.0 && text != "0.0" && text != "180.0";
    format!("{}{text}\u{b0}", if is_minus { "\u{2212}" } else { "" })
}

impl Turn {
    /// Its angles in words, to a tenth of a degree: `roll 10.0°, pitch −5.0°, yaw 30.0°` ([Self::roll_pitch_yaw]).
    pub fn words(self) -> String {
        let [roll, pitch, yaw] = self.roll_pitch_yaw().map(degrees);
        format!("roll {roll}, pitch {pitch}, yaw {yaw}")
    }
}

impl OrientationOwned {
    /// The whole convention: `wxyz, body to world, Z up`, with the frame and the mounting where they are given.
    pub fn words(&self) -> String {
        if self.is_newer() {
            return "made by a newer version".to_owned();
        }
        let mut words = format!("{}, {}, {}", self.form.words(), self.direction.name(), self.up.up_name());
        if !self.frame.is_empty() {
            words = format!("{words}, in {}", self.frame);
        }
        if let Some(mounting) = self.mounting {
            words = format!("{words}, {}", mounting_words(mounting));
        }
        words
    }
}
