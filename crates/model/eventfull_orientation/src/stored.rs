//! The saved types: how a track's numbers say one or several orientations.

use eventfull_core::TrackId;
use shrink_wrap::prelude::*;

use crate::Turn;

/// The orientations the values of one track say, as a project keeps them at `settings/orientation/TRACK`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct TrackOrientations<'i> {
    /// At least one. A struct may hold several: a base and a gripper.
    pub orientations: RefVec<'i, Orientation<'i>>,
}

/// How numbers say one orientation.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Orientation<'i> {
    /// What tells it from the others of its track, `gripper`; empty where it is the only one.
    pub name: &'i str,
    /// The frame it is given in, `odom`; empty where nobody named it.
    pub frame: &'i str,
    pub form: Form<'i>,
    pub direction: Direction,
    /// The axis of the world that points up. The heading stays open: a turn about it is not judged.
    pub up: AxisDirection,
    /// How the sensor sits on the thing: the turn from the sensor's axes to the thing's, of length 1. None: they are the
    /// same. The thing's nose is its X axis, its left side Y, its top Z.
    pub mounting: Option<Turn>,
}

/// What the numbers are.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum Form<'i> {
    /// A quaternion. Its order, `wxyz` or `xyzw`, follows from where each part lies.
    Quaternion {
        w: Source<'i>,
        x: Source<'i>,
        y: Source<'i>,
        z: Source<'i>,
    },
    /// Three angles, one about each axis named, in the order they are turned.
    Angles {
        /// No two in a row are the same.
        first: Axis,
        second: Axis,
        third: Axis,
        about: About,
        /// None: the unit the track or the field states, else radians.
        unit: Option<AngleUnit>,
        /// Three, in the order of the axes.
        values: RefVec<'i, Source<'i>>,
    },
    /// A rotation matrix: nine numbers by rows, whose columns are the axes turned.
    Matrix { values: RefVec<'i, Source<'i>> },
}

/// Where one number is read.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Source<'i> {
    /// Another track, read at the same time; none for the track itself.
    pub track: Option<TrackId>,
    pub at: PartAt<'i>,
}

/// Which number of a track's value.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum PartAt<'i> {
    /// A channel of a series, from 0.
    Channel(u32),
    /// A field of an item, its names joined by dots: `imu.attitude.w`, `q.0`.
    Field(&'i str),
}

/// Which way the numbers turn.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Direction {
    /// They take a direction in the thing's axes to the world's.
    BodyToWorld,
    /// They take a direction in the world's axes to the thing's.
    WorldToBody,
}

/// Whether the axes of angles turn along.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum About {
    /// Each angle turns about an axis that stays.
    Fixed,
    /// Each angle turns about an axis the ones before have turned.
    Turning,
}

/// The unit of angles.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum AngleUnit {
    Radians,
    Degrees,
    Turns,
}

/// An axis.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// One of the six ways along the axes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum AxisDirection {
    PlusX,
    MinusX,
    PlusY,
    MinusY,
    PlusZ,
    MinusZ,
}
