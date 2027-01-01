//! A track's convention at its path: put there, read back and checked both times, as a file may hold anything.

use core::fmt;

use eventfull_core::{PathContentOwned, PathEditOwned, PathValueOwned, PutPathOwned, RemovePathOwned, TrackId};
use eventfull_module_api::misleads;
use shrink_wrap::prelude::*;
use ww_tape::{TypeRefOwned, TypedItemOwned};
use ww_version::WireVersion;

use crate::{
    About, AngleUnit, Axis, AxisDirection, Direction, FormOwned, OrientationOwned, PartAtOwned, SourceOwned, TrackOrientationsOwned,
    VERSION, WIRE_OF_CONVENTIONS, bundle,
};

/// Orientations one track may say.
pub const ORIENTATIONS_MAX: usize = 64;
/// Bytes of the name of an orientation, and of its frame.
pub const NAME_BYTES_MAX: usize = 128;
/// Bytes of the path of a field.
pub const FIELD_BYTES_MAX: usize = 256;
/// Names in the path of a field.
pub const FIELD_SEGMENTS_MAX: usize = 16;
/// How far the length of a mounting may be from 1: what rounding leaves.
const MOUNTING_TOLERANCE: f64 = 1e-6;

/// The folder of the conventions, whose paths are named by their tracks.
const FOLDER: &str = "settings/orientation";
/// The name of [TrackOrientations](crate::TrackOrientations) in its bundle.
const TYPE: &str = "TrackOrientations";

/// The folder in a project that holds the conventions. An application that limits the types under `settings`
/// allows [TrackOrientationsOwned::type_ref]'s here.
pub fn folder() -> &'static str {
    FOLDER
}

/// The path of the convention of `track`: its id in 16 hex digits. An id is the same in every run.
pub fn path_of(track: TrackId) -> String {
    format!("{FOLDER}/{:016x}", track.0)
}

/// Why a convention is refused, at the edit that puts it or as it is read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConventionError {
    /// The value at the path is of another type.
    OtherType,
    /// The value does not read.
    Malformed(ShrinkWrapError),
    /// It has a part this version does not know, or a newer version wrote it. It is not drawn and not changed.
    Newer,
    /// There is no orientation in it, or more than [ORIENTATIONS_MAX].
    Count,
    /// A name is too long, holds characters that mislead, or names two orientations.
    Name,
    /// The mounting is no quaternion of length 1.
    Mounting,
    /// Two angles in a row turn about the same axis.
    Axes,
    /// There are more or fewer numbers than the form has.
    Parts,
    /// The path of a field is empty, too long or too deep.
    Field,
    /// The series has no such channel.
    Channel,
    /// It names its own track as another one.
    Itself,
    /// A track it names is not there.
    NoTrack,
}

impl fmt::Display for ConventionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OtherType => "something else is kept where the track's convention goes",
            Self::Malformed(_) => "the track's convention does not read",
            Self::Newer => "made by a newer version",
            Self::Count => "it holds no orientation, or too many",
            Self::Name => "a name of it is too long, used twice or not safe to show",
            Self::Mounting => "its mounting is no turn: a quaternion of length 1",
            Self::Axes => "two angles in a row turn about the same axis",
            Self::Parts => "its numbers are not as many as its form has",
            Self::Field => "a field's path is empty, too long or too deep",
            Self::Channel => "the track has no such channel",
            Self::Itself => "it names its own track as another one",
            Self::NoTrack => "a track its numbers come from is not in the project",
        })
    }
}

impl std::error::Error for ConventionError {}

impl From<ShrinkWrapError> for ConventionError {
    fn from(cause: ShrinkWrapError) -> Self {
        Self::Malformed(cause)
    }
}

fn ensure(right: bool, why: ConventionError) -> Result<(), ConventionError> {
    if right { Ok(()) } else { Err(why) }
}

impl SourceOwned {
    /// Channel `channel` of the track itself.
    pub fn channel(channel: u32) -> Self {
        Self { track: None, at: PartAtOwned::Channel(channel) }
    }

    /// The field at `path` of the track's own items.
    pub fn field(path: &str) -> Self {
        Self { track: None, at: PartAtOwned::Field(path.to_owned()) }
    }

    /// The same number of another track.
    #[must_use]
    pub fn of(self, track: TrackId) -> Self {
        Self { track: Some(track), ..self }
    }
}

impl FormOwned {
    /// Where its numbers are read: a quaternion's with w first, angles in their order, a matrix by rows.
    pub fn sources(&self) -> Vec<&SourceOwned> {
        match self {
            Self::Quaternion { w, x, y, z } => vec![w, x, y, z],
            Self::Angles { values, .. } | Self::Matrix { values } => values.iter().collect(),
            Self::Unknown(_) => Vec::new(),
        }
    }

    fn is_newer(&self) -> bool {
        let axis = |a: &Axis| matches!(a, Axis::Unknown(_));
        let own = match self {
            Self::Angles { first, second, third, about, unit, .. } => {
                [first, second, third].into_iter().any(axis)
                    || matches!(about, About::Unknown(_))
                    || matches!(unit, Some(AngleUnit::Unknown(_)))
            }
            Self::Unknown(_) => true,
            Self::Quaternion { .. } | Self::Matrix { .. } => false,
        };
        own || self.sources().iter().any(|s| matches!(s.at, PartAtOwned::Unknown(_)))
    }
}

impl OrientationOwned {
    /// The orientation that `form` says, with the usual rest: body to world, Z up, the sensor's axes the thing's.
    pub fn of(form: FormOwned) -> Self {
        Self {
            name: String::new(),
            frame: String::new(),
            form,
            direction: Direction::BodyToWorld,
            up: AxisDirection::PlusZ,
            mounting: None,
        }
    }

    /// Whether a part of it is known only to a newer version: it is told so and never drawn by a guess.
    pub fn is_newer(&self) -> bool {
        self.form.is_newer() || matches!(self.direction, Direction::Unknown(_)) || matches!(self.up, AxisDirection::Unknown(_))
    }

    /// What is wrong with it, a part of a newer version aside.
    fn check(&self) -> Result<(), ConventionError> {
        for name in [&self.name, &self.frame] {
            ensure(name.len() <= NAME_BYTES_MAX && !name.chars().any(misleads), ConventionError::Name)?;
        }
        if let Some(m) = self.mounting {
            ensure(m.is_finite() && (m.length() - 1.0).abs() <= MOUNTING_TOLERANCE, ConventionError::Mounting)?;
        }
        if let FormOwned::Angles { first, second, third, .. } = &self.form {
            ensure(first != second && second != third, ConventionError::Axes)?;
        }
        let sources = self.form.sources();
        ensure(self.form.parts().is_none_or(|n| n == sources.len()), ConventionError::Parts)?;
        for source in sources {
            if let PartAtOwned::Field(path) = &source.at {
                let names = path.split('.');
                let is_path = path.len() <= FIELD_BYTES_MAX
                    && names.clone().count() <= FIELD_SEGMENTS_MAX
                    && names.clone().all(|n| !n.is_empty())
                    && !path.chars().any(misleads);
                ensure(is_path, ConventionError::Field)?;
            }
        }
        Ok(())
    }
}

impl TrackOrientationsOwned {
    /// The convention of a track that says the one orientation `of`.
    pub fn one(of: OrientationOwned) -> Self {
        Self { orientations: vec![of] }
    }

    /// Whether every part of it is known here and within the limits.
    ///
    /// # Errors
    ///
    /// The first thing wrong with it.
    pub fn check(&self) -> Result<(), ConventionError> {
        self.check_known()?;
        ensure(!self.orientations.iter().any(OrientationOwned::is_newer), ConventionError::Newer)
    }

    /// [Self::check], parts of a newer version left alone.
    fn check_known(&self) -> Result<(), ConventionError> {
        ensure((1..=ORIENTATIONS_MAX).contains(&self.orientations.len()), ConventionError::Count)?;
        for (k, of) in self.orientations.iter().enumerate() {
            of.check()?;
            ensure(self.orientations.iter().take(k).all(|o| o.name != of.name), ConventionError::Name)?;
        }
        Ok(())
    }

    /// Whether each other track it names is one: `is_there` tells whether a track is known. `own` is the track it is of, whose
    /// numbers name no track.
    ///
    /// # Errors
    ///
    /// [ConventionError::Itself] or [ConventionError::NoTrack].
    pub fn check_tracks(&self, own: TrackId, is_there: impl Fn(TrackId) -> bool) -> Result<(), ConventionError> {
        for id in self.orientations.iter().flat_map(|o| o.form.sources()).filter_map(|s| s.track) {
            ensure(id != own, ConventionError::Itself)?;
            ensure(is_there(id), ConventionError::NoTrack)?;
        }
        Ok(())
    }

    /// Whether each channel it names is there: `channels` gives how many the track itself has, `None`, or another one,
    /// and none for a track that is no series or not known.
    ///
    /// # Errors
    ///
    /// [ConventionError::Channel].
    pub fn check_channels(&self, channels: impl Fn(Option<TrackId>) -> Option<u32>) -> Result<(), ConventionError> {
        let sources = self.orientations.iter().flat_map(|o| o.form.sources());
        let is_there = |s: &SourceOwned| match s.at {
            PartAtOwned::Channel(c) => channels(s.track).is_none_or(|n| c < n),
            _ => true,
        };
        for source in sources {
            ensure(is_there(source), ConventionError::Channel)?;
        }
        Ok(())
    }

    /// The type a value of it names at a path.
    pub fn type_ref() -> TypeRefOwned {
        TypeRefOwned {
            bundle: bundle::SOURCE_API_HASH.to_vec(),
            krate: ww_api::full_version!().make_owned(),
            path: TYPE.to_owned(),
            wire: Some(WIRE_OF_CONVENTIONS),
        }
    }

    /// The convention that `value`, found at a track's path, holds. An orientation in it may be
    /// [of a newer version](OrientationOwned::is_newer).
    ///
    /// # Errors
    ///
    /// It is of another type or of a newer version as a whole, does not read, or breaks a limit.
    pub fn read(value: &PathValueOwned) -> Result<Self, ConventionError> {
        let PathContentOwned::Typed(item) = &value.content else {
            return Err(ConventionError::OtherType);
        };
        if item.ty.krate.crate_id != env!("CARGO_PKG_NAME") || item.ty.path != TYPE {
            return Err(ConventionError::OtherType);
        }
        ensure(item.ty.wire.is_some_and(reads), ConventionError::Newer)?;
        let read = Self::from_ww_bytes_owned(&item.value)?;
        read.check_known()?;
        Ok(read)
    }

    /// The edit that puts this convention for `track`, whose path holds `now`.
    ///
    /// # Errors
    ///
    /// It fails its [check](Self::check), names `track` as another one, or what is there now is not this version's to replace: a newer version's
    /// convention stays as it is.
    pub fn put(&self, track: TrackId, now: Option<&PathValueOwned>) -> Result<PathEditOwned, ConventionError> {
        self.check()?;
        self.check_tracks(track, |_| true)?;
        ensure_replaceable(now)?;
        let value = self.to_ww_bytes_owned()?;
        Ok(PathEditOwned::Put(PutPathOwned {
            path: path_of(track),
            value: PathValueOwned {
                content: PathContentOwned::Typed(TypedItemOwned { ty: Self::type_ref(), value }),
                runs: Vec::new(),
                blobs: Vec::new(),
            },
            moved_from: None,
        }))
    }

    /// The edit that takes the convention of `track` away, whose path holds `now`; none where nothing is there.
    ///
    /// # Errors
    ///
    /// As [Self::put].
    pub fn remove(track: TrackId, now: Option<&PathValueOwned>) -> Result<Option<PathEditOwned>, ConventionError> {
        ensure_replaceable(now)?;
        Ok(now.map(|_| PathEditOwned::Remove(RemovePathOwned { path: path_of(track) })))
    }
}

/// Whether a value stated on `wire` is read here whole.
fn reads(wire: WireVersion) -> bool {
    wire.same_line(&VERSION) && wire <= VERSION
}

/// Refused where `now` is of a newer version or another type. One that does not read may be replaced: the project keeps
/// it as a version of the path.
fn ensure_replaceable(now: Option<&PathValueOwned>) -> Result<(), ConventionError> {
    match now.map(TrackOrientationsOwned::read) {
        Some(Err(why @ (ConventionError::OtherType | ConventionError::Newer))) => Err(why),
        Some(Ok(now)) if now.orientations.iter().any(OrientationOwned::is_newer) => Err(ConventionError::Newer),
        _ => Ok(()),
    }
}
