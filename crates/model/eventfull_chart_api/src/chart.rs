//! A chart: panes with a plane each, and what lies on a chart of the app.

use shrink_wrap::prelude::*;

use crate::{AngleUnit, Axis, AxisOf, ColumnInfo, Layer, Scale};
#[cfg(feature = "std")]
use crate::{AxisOfOwned, AxisOwned, LayerOwned};

/// All that a module sends for one picture, but for the numbers: those follow as [Block](crate::Block)s.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Drawing<'i> {
    /// The columns that follow, in this order.
    pub columns: RefVec<'i, ColumnInfo>,
    /// What is drawn from them.
    pub drawn: Drawn<'i>,
}

/// A chart of its own, or layers on one that the app draws.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Drawn<'i> {
    /// A chart.
    Chart(Chart<'i>),
    /// Layers over a chart of the app.
    Overlay(Overlay<'i>),
}

/// Panes beside each other or one under the other.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Chart<'i> {
    /// The panes, at least one.
    pub panes: RefVec<'i, Pane<'i>>,
    /// Which way they follow each other.
    pub flow: Flow,
    /// Whether there are fine lines between the ones with a number.
    pub fine_lines: bool,
    /// Lines of plain text under the panes.
    pub notes: RefVec<'i, &'i str>,
}

/// Which way the panes of a chart follow each other.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Flow {
    /// One under the other.
    Down,
    /// Side by side.
    Across,
}

/// A plane with layers on it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Pane<'i> {
    /// Its axes.
    pub plane: Plane<'i>,
    /// What lies on it, the lowest first.
    pub layers: RefVec<'i, Layer<'i>>,
    /// Its part of the room beside those of the other panes.
    pub share: f32,
}

/// How a pair of numbers becomes a place.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Plane<'i> {
    /// Two axes at a right angle.
    Xy(Xy<'i>),
    /// The Smith chart: a place is a reflection, its real part and its imaginary part.
    Smith(Smith),
    /// An angle and a radius.
    Polar(Polar<'i>),
    /// Mixtures of three: a place is the shares of the first two.
    Triangle(Triangle<'i>),
}

/// Two axes at a right angle.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Xy<'i> {
    /// The axis across.
    pub x: AxisOf<'i>,
    /// The axis up, at the left.
    pub y: AxisOf<'i>,
    /// A second axis up, at the right, for the layers with [Side::Right](crate::Side::Right).
    pub right: Option<Axis<'i>>,
    /// Whether a step across is as long as the same step up.
    pub square: bool,
}

/// The Smith chart.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Smith {
    /// The impedance at the middle, in ohms. `None`: the lines have numbers relative to it.
    pub reference: Option<f64>,
}

/// An angle and a radius.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Polar<'i> {
    /// What the angles are in.
    pub angle: AngleUnit,
    /// Where the angle 0 is.
    pub zero: Zero,
    /// The axis from the middle outwards.
    pub radius: Axis<'i>,
}

/// Where the angle 0 is, and which way angles grow.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Zero {
    /// At the right, and on against the clock.
    Right,
    /// At the top, and on with the clock.
    Up,
}

/// Mixtures of three.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Triangle<'i> {
    /// The name of the corner at the right.
    pub right: &'i str,
    /// The name of the corner at the top.
    pub top: &'i str,
    /// The name of the corner at the left.
    pub left: &'i str,
    /// What the three shares add up to: 1 or 100.
    pub whole: f64,
}

/// Layers over the panes of a chart that the app draws.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Overlay<'i> {
    /// What goes over which pane. Each pane once at most.
    pub over: RefVec<'i, Over<'i>>,
}

/// Layers over one pane of the app.
///
/// It says which plane, units and scales it means. Where the pane has others, nothing is drawn: volts never lie on an
/// axis of amperes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Over<'i> {
    /// The pane, as the app offered it.
    pub pane: u16,
    /// What it means the pane to be.
    pub on: On<'i>,
    /// The layers, the lowest first. Those that fill an area lie under the layers of the app, the others over them.
    pub layers: RefVec<'i, Layer<'i>>,
}

/// The plane of a pane of the app, as far as places on it depend on it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum On<'i> {
    /// Two axes at a right angle.
    Xy {
        /// The axis across.
        x: Counted<'i>,
        /// The axis up, at the left.
        y: Counted<'i>,
        /// The axis at the right. A layer over a pane that has one may leave it out.
        right: Option<Counted<'i>>,
    },
    /// The Smith chart.
    Smith {
        /// The impedance of its middle, in ohms; `None`: it is normalized.
        reference: Option<f64>,
    },
    /// An angle and a radius.
    Polar {
        /// The unit of the angles.
        angle: AngleUnit,
        /// Where the angle 0 is.
        zero: Zero,
        /// The radius.
        radius: Counted<'i>,
    },
    /// Mixtures of three.
    Triangle {
        /// What the three shares add up to.
        whole: f64,
    },
}

/// What an axis counts.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Counted<'i> {
    /// Its unit. Empty: none.
    pub unit: &'i str,
    /// Its scale, with the start of a calendar.
    pub scale: Scale,
    /// What the places of [Scale::Names] are: [names_key] of the names in their order. 0 with another scale.
    pub names: u64,
}

#[cfg(feature = "std")]
impl On<'_> {
    /// The same with texts of its own.
    pub fn to_on(&self) -> OnOwned {
        let of = |of: &Counted<'_>| CountedOwned { unit: of.unit.to_owned(), scale: of.scale, names: of.names };
        match self {
            Self::Xy { x, y, right } => OnOwned::Xy { x: of(x), y: of(y), right: right.as_ref().map(of) },
            Self::Smith { reference } => OnOwned::Smith { reference: *reference },
            Self::Polar { angle, zero, radius } => OnOwned::Polar { angle: *angle, zero: *zero, radius: of(radius) },
            Self::Triangle { whole } => OnOwned::Triangle { whole: *whole },
            Self::Unknown(kind) => OnOwned::Unknown(*kind),
        }
    }
}

#[cfg(feature = "std")]
impl OnOwned {
    /// The same with borrowed texts.
    pub fn as_on(&self) -> On<'_> {
        const fn of(of: &CountedOwned) -> Counted<'_> {
            Counted { unit: of.unit.as_str(), scale: of.scale, names: of.names }
        }
        match self {
            Self::Xy { x, y, right } => On::Xy { x: of(x), y: of(y), right: right.as_ref().map(of) },
            Self::Smith { reference } => On::Smith { reference: *reference },
            Self::Polar { angle, zero, radius } => On::Polar { angle: *angle, zero: *zero, radius: of(radius) },
            Self::Triangle { whole } => On::Triangle { whole: *whole },
            Self::Unknown(kind) => On::Unknown(*kind),
        }
    }
}

/// One number for the names of an axis in their order, so that a layer for other names is refused.
///
/// It guards against a mistake: an axis that was sorted anew. It is no proof against somebody who looks for two lists
/// with the same key.
pub fn names_key<'n>(names: impl IntoIterator<Item = &'n str>) -> u64 {
    // FNV-1a, with a byte after each name that no text holds
    let bytes = names.into_iter().flat_map(|name| name.bytes().chain([0xff]));
    bytes.fold(0xcbf2_9ce4_8422_2325, |key, byte| (key ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
}
