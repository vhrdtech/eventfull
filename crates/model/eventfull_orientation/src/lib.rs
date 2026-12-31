//! How the numbers of a track say an orientation, and the one form every such convention is turned into.
//!
//! The thing's nose points along its X axis, its left side along Y and its top along Z. The inner form is a unit
//! quaternion from the thing's axes to the world's, with the world's Z up ([Turn]).
//!
//! A project keeps the convention of a track as a typed value at a path of its own ([TrackOrientations]). It is a
//! setting a person makes: it outlives its track, and the project keeps every version. A tool that searches for a
//! convention writes it once, when the person confirms it.
#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
mod check;
#[cfg(feature = "std")]
mod pose;
#[cfg(feature = "std")]
mod recognise;
mod stored;
mod turn;
#[cfg(feature = "std")]
mod words;

#[cfg(feature = "std")]
pub use check::{ConventionError, FIELD_BYTES_MAX, FIELD_SEGMENTS_MAX, NAME_BYTES_MAX, ORIENTATIONS_MAX, folder, path_of};
#[cfg(feature = "std")]
pub use pose::{Fault, LENGTH_TOLERANCE, Off, Pose};
#[cfg(feature = "std")]
pub use recognise::{NamedPart, recognise};
pub use stored::{About, AngleUnit, Axis, AxisDirection, Direction, Form, Orientation, PartAt, Source, TrackOrientations};
#[cfg(feature = "std")]
pub use stored::{FormOwned, OrientationOwned, PartAtOwned, SourceOwned, TrackOrientationsOwned};
pub use turn::{AngleOrder, Turn};

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// The oldest wire version that reads a convention, which its value states: `w1.1` only follows `eventfull_core`'s
/// `w4.25`, and nothing of a convention changed.
pub const WIRE_OF_CONVENTIONS: ww_version::WireVersion = ww_version::WireVersion::new(1, 0);

/// The bundle of the types here, made from the source when the crate compiles.
#[cfg(feature = "std")]
pub mod bundle {
    ww_api::source_bundle!();
}
