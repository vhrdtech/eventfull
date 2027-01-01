//! Orientations as icons (TL-389): the numbers of a series or of an item's fields as a turned model.
//!
//! What the numbers mean is the track's convention, kept with the project ([eventfull_orientation]). [OrientationIcon] reads
//! them by it, from the lane's track and from others at the same time, and hands the turn to [IconPainter::model]. Numbers
//! that say no orientation draw a dash, never the thing at rest.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_field::{Field, FieldError, Reading, numbers_of};
use eventfull_orientation::{Fault, FormOwned, NamedPart, OrientationOwned, PartAtOwned, Pose, SourceOwned};
use ww_self::signature::Resolve;
use ww_tape::TrackDefOwned;

use super::{IconKey, IconPainter, IconRect, IconRenderer, IconSource, IconStroke, IconStyle, IconTrack, IconValue};
use crate::series::radians_per;

/// A number of a track that may be a part of an orientation.
#[derive(Debug, Clone, PartialEq)]
pub struct OrientationPart {
    /// Its name and where it is read.
    pub part: NamedPart,
    /// The radians in one of it; none where its unit is no angle's.
    pub radians: Option<f64>,
}

impl OrientationPart {
    fn new(name: String, source: SourceOwned, radians: Option<f64>) -> Self {
        Self {
            part: NamedPart { name, source, is_angle: radians.is_some() },
            radians,
        }
    }

    /// The same number as another track reads it, `track` its own.
    #[must_use]
    pub fn of(mut self, track: TrackId) -> Self {
        self.part.source = self.part.source.of(track);
        self
    }
}

/// The numbers of a track that may be parts of an orientation, named.
///
/// A series' channels by its look, an events track's fields by their paths. Empty where its items hold none, or their type is not at hand.
///
/// `bundles` are those of the track's run, and `resolve` is as [numbers_of] takes it.
pub fn orientation_parts(
    def: &TrackDefOwned,
    track: &IconTrack,
    (bundles, resolve): (&BTreeMap<Vec<u8>, Arc<[u8]>>, Resolve<'_, '_>),
) -> Vec<OrientationPart> {
    if let IconSource::Series { channels, .. } = track.source {
        let radians = track.radians_per();
        let channels = u32::try_from(channels).unwrap_or(u32::MAX).min(CHANNELS_MAX);
        let names = track.names.iter().map(String::as_str).chain(std::iter::repeat(""));
        let named = |(c, name): (u32, &str)| OrientationPart::new(name.to_owned(), SourceOwned::channel(c), radians);
        return (0..channels).zip(names).map(named).collect();
    }
    let fields = numbers_of(def, bundles, resolve).unwrap_or_default();
    let numbers = fields.into_iter().filter(|n| !n.is_bool);
    let part = numbers.map(|n| {
        let source = SourceOwned::field(&n.path);
        OrientationPart::new(n.path, source, n.unit.and_then(|u| radians_per(&u.symbol)))
    });
    part.collect()
}

/// The channels of one series offered as parts.
const CHANNELS_MAX: u32 = 256;

/// The numbers at some paths of a track's items, read by the definition of one run.
pub struct FieldReads {
    fields: Vec<Result<Field, FieldError>>,
}

impl FieldReads {
    /// Reads `paths` of the items of `def`; the rest as [Field::new] takes it. A path its type does not have reads as no
    /// number.
    pub fn new(def: &TrackDefOwned, bundles: &BTreeMap<Vec<u8>, Arc<[u8]>>, paths: &[String], resolve: Resolve<'_, '_>) -> Self {
        Self {
            fields: paths.iter().map(|p| Field::new(def, bundles, p, resolve)).collect(),
        }
    }

    /// Adds the number at each path in the item `payload` to `out`, in order; not a number where it holds none.
    pub fn read(&self, payload: &[u8], out: &mut Vec<f64>) {
        out.extend(self.fields.iter().map(|field| match field.as_ref().map(|f| f.read(payload)) {
            Ok(Reading::Number(n)) => n,
            Ok(Reading::Absent | Reading::Unread) | Err(_) => f64::NAN,
        }));
    }
}

/// Where a part of the orientation stands in an icon's value.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Part {
    /// The renderer's input it is of; none for the lane's own track.
    input: Option<usize>,
    /// Its place among that track's values.
    at: usize,
    /// Radians in one, for an angle whose convention states no unit.
    radians: f64,
}

/// Draws the orientation a track's numbers say (TL-389).
#[derive(Debug, Clone, PartialEq)]
pub struct OrientationIcon {
    of: OrientationOwned,
    parts: Vec<Part>,
    inputs: Vec<IconKey>,
    /// The fields read of the lane's own track, then of each input.
    fields: Vec<Vec<String>>,
}

impl OrientationIcon {
    /// Draws `of`, the convention of track `own`. `unit` gives the radians in one of what a part is read in; none where its
    /// unit is no angle's, and it counts as radians.
    pub fn new(of: OrientationOwned, own: TrackId, unit: impl Fn(&SourceOwned) -> Option<f64>) -> Self {
        let mut tracks: Vec<TrackId> = Vec::new();
        let mut fields: Vec<Vec<String>> = vec![Vec::new()];
        let mut parts = Vec::new();
        for source in of.form.sources() {
            let input = source.track.filter(|t| *t != own).map(|t| {
                tracks.iter().position(|k| *k == t).unwrap_or_else(|| {
                    tracks.push(t);
                    fields.push(Vec::new());
                    tracks.len() - 1
                })
            });
            let at = match &source.at {
                PartAtOwned::Channel(c) => usize::try_from(*c).unwrap_or(usize::MAX),
                PartAtOwned::Field(path) => fields.get_mut(input.map_or(0, |k| k + 1)).map_or(usize::MAX, |of_track| {
                    of_track.push(path.clone());
                    of_track.len() - 1
                }),
                PartAtOwned::Unknown(_) => usize::MAX,
            };
            parts.push(Part { input, at, radians: unit(source).unwrap_or(1.0) });
        }
        Self {
            of,
            parts,
            inputs: tracks.into_iter().map(IconKey::Track).collect(),
            fields,
        }
    }

    /// The convention it draws by.
    pub fn orientation(&self) -> &OrientationOwned {
        &self.of
    }

    /// How the thing stands at `value`. Between two samples, where the value has the next one, the shorter way round to it.
    ///
    /// # Errors
    ///
    /// The numbers say no orientation.
    pub fn pose(&self, value: &IconValue<'_>) -> Result<Pose, Fault> {
        let held = self.pose_by(|p| match p.input {
            None => value.values.get(p.at).copied(),
            Some(k) => value.inputs.get(k)?.values.get(p.at).copied(),
        })?;
        // a part of another track has its own next sample, at another tick
        let next = value.next.filter(|_| self.inputs.is_empty());
        let Some((next, share)) = next else { return Ok(held) };
        Ok(match self.pose_by(|p| next.get(p.at).copied()) {
            Ok(next) => Pose {
                turn: held.turn.between(next.turn, share),
                off: held.off.or(next.off),
            },
            Err(_) => held,
        })
    }

    fn pose_by(&self, number: impl Fn(&Part) -> Option<f64>) -> Result<Pose, Fault> {
        let own_unit = matches!(self.of.form, FormOwned::Angles { unit: None, .. });
        let read = |p: &Part| number(p).map_or(f64::NAN, |v| if own_unit { v * p.radians } else { v });
        self.of.pose(&self.parts.iter().map(read).collect::<Vec<_>>(), 1.0)
    }

    /// The name of the model drawn for `track`: its label, and the orientation's own name after a dot where it has one.
    pub fn model(&self, track: &IconTrack) -> String {
        if self.of.name.is_empty() {
            track.label.clone()
        } else {
            format!("{}.{}", track.label, self.of.name)
        }
    }
}

impl IconRenderer for OrientationIcon {
    fn name(&self) -> &'static str {
        "orientation"
    }

    fn inputs(&self) -> &[IconKey] {
        &self.inputs
    }

    fn fields(&self, input: Option<usize>) -> &[String] {
        self.fields.get(input.map_or(0, |k| k + 1)).map_or(&[], Vec::as_slice)
    }

    fn note(&self, _track: &IconTrack, value: &IconValue<'_>) -> Option<String> {
        match self.pose(value) {
            Ok(pose) => pose.off.map(|off| off.to_string()),
            Err(Fault::NotFinite) => None,
            Err(fault) => Some(fault.to_string()),
        }
    }

    fn paint(&self, track: &IconTrack, value: &IconValue<'_>, (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
        paint_pose((&self.model(track), self.pose(value)), (rect, style), p);
    }
}

/// Draws the thing called `name` as `pose` says it stands, in the square within `rect`.
///
/// Its model turned, with a mark where a length was off; a dash for no value, a question mark for numbers that say no
/// orientation.
pub fn paint_pose((name, pose): (&str, Result<Pose, Fault>), (rect, style): (IconRect, &IconStyle), p: &mut dyn IconPainter) {
    let rect = rect.square_in();
    let (side, [x, y]) = (rect.side(), rect.centre());
    let mark = (side * 0.35).clamp(8.0, 16.0);
    match pose {
        Ok(pose) => {
            p.model(name, pose.turn, rect, style);
            if pose.off.is_some() {
                p.text(rect.at(0.12, 0.2), (mark, side), "!", style.ink);
            }
        }
        Err(Fault::NotFinite | Fault::Zero) => {
            let dash = side / 4.0;
            p.line([x - dash, y], [x + dash, y], IconStroke::new(style.hairline_px, style.faint));
        }
        Err(_) => p.text([x, y], (mark * 1.5, side), "?", style.faint),
    }
}
