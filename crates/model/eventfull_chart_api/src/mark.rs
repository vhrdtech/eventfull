//! Marks. Every place is a pair of numbers on the scales of the pane, never a point of the screen.
//!
//! On a [Plane::Xy](crate::Plane::Xy) the first number is across and the second up, on a Smith chart they are the two
//! parts of a reflection, on a polar plane an angle and a radius, in a triangle the shares of its first two corners.

use eventfull_table_api::Region;
use shrink_wrap::prelude::*;

#[cfg(feature = "std")]
use crate::AxisOwned;
use crate::{Axis, Data};

/// The marks of a layer.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Mark<'i> {
    /// A line through the rows.
    Line(Series<'i>),
    /// A symbol at each row.
    Points(Series<'i>),
    /// A bar for each bin. Only with axes at a right angle, as all marks that say so.
    Bars(Bars),
    /// A line from 0 up to each row. Only with axes at a right angle.
    Sticks(Series<'i>),
    /// A line and the area between it and 0.
    Area(Series<'i>),
    /// The area between two lines. Only with axes at a right angle.
    Band(Band),
    /// A stretch of the pane. Only with axes at a right angle.
    Region(RegionMark),
    /// A line right through the pane. Only with axes at a right angle.
    Rule(Rule),
    /// Rectangles beside each other, each in the colour of its value. Only with axes at a right angle.
    Cells(Cells<'i>),
    /// Lines of equal value over a grid.
    Contours(Contours<'i>),
    /// Circles, whose radius is in the numbers of the plane.
    Circles(Circles),
    /// A closed line and what is in it.
    Outline(Series<'i>),
    /// Arrows from one place to another.
    Arrows(Arrows),
    /// Texts at places. They make room for each other.
    Names(Names<'i>),
    /// Rectangles anywhere.
    Boxes(Boxes),
}

/// Rows of a line or of points.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Series<'i> {
    /// The first number of each place.
    pub x: Data,
    /// The second one. NaN: nothing was recorded.
    pub y: Data,
    /// Stretches of rows that are left out of the line, in order and apart.
    pub gaps: RefVec<'i, Gap>,
    /// How far the first number may be off.
    pub x_error: Option<Error>,
    /// How far the second number may be off.
    pub y_error: Option<Error>,
}

/// Rows that a line leaves out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Gap {
    /// The first row.
    pub from: u32,
    /// The row after the last, above `from`.
    pub to: u32,
    /// Why they are left out.
    pub why: GapWhy,
}

/// Why rows are left out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum GapWhy {
    /// Nothing was recorded.
    NotRecorded,
    /// The numbers are not trusted.
    NotTrusted,
    /// Somebody left them out.
    LeftOut,
}

/// How far numbers may be off. No error is below 0.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Error {
    /// All alike.
    Same(f64),
    /// Each row its own.
    Each(Data),
    /// Each row its own, down and up apart.
    Between {
        /// How far down.
        under: Data,
        /// How far up.
        over: Data,
    },
    /// The square root of the number: counts.
    Count,
}

/// Bars on bins.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Bars {
    /// The edges of the bins, rising, one more than there are bars.
    pub edges: Data,
    /// How high each bar is. NaN: there is none.
    pub heights: Data,
    /// Where each bar starts. `None`: at 0. Bars on bars start where those below end.
    pub base: Option<Data>,
    /// Which way they grow.
    pub grow: Grow,
}

/// Which way bars grow.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Grow {
    /// Up, the bins across.
    Up,
    /// To the right, the bins up.
    Right,
}

/// The area between two lines.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Band {
    /// The first number of both lines.
    pub x: Data,
    /// The lower line. NaN: nothing here.
    pub low: Data,
    /// The upper line. NaN: nothing here.
    pub high: Data,
}

/// A stretch of the pane; at least one of the two.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct RegionMark {
    /// From where to where across. `None`: all of it.
    pub x: Option<Region>,
    /// From where to where up. `None`: all of it.
    pub y: Option<Region>,
}

/// A line right through the pane.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Rule {
    /// Upright, at a number of the axis across.
    X(f64),
    /// Flat, at a number of the axis up.
    Y(f64),
}

/// A grid of coloured rectangles.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Cells<'i> {
    /// The edges across, rising, one more than there are columns.
    pub x_edges: Data,
    /// The edges up, rising, one more than there are rows.
    pub y_edges: Data,
    /// The value of each cell, the lowest row first, each row from left to right. NaN: there is none.
    pub values: Data,
    /// The scale of the colours: title, unit, scale, range and direction. The app picks the colours.
    pub heat: Axis<'i>,
    /// Whether each cell shows its number where it has room.
    pub written: bool,
}

/// Lines of equal value over a grid, whose edges and values are as in [Cells].
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Contours<'i> {
    /// The edges across.
    pub x_edges: Data,
    /// The edges up.
    pub y_edges: Data,
    /// The values.
    pub values: Data,
    /// The value of each line, rising, at most [LEVELS_MAX](crate::LEVELS_MAX).
    pub levels: RefVec<'i, f64>,
}

/// Circles.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Circles {
    /// The first number of each middle.
    pub x: Data,
    /// The second one.
    pub y: Data,
    /// Each radius, not below 0.
    pub radius: Data,
}

/// Arrows.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Arrows {
    /// The first number of each start.
    pub from_x: Data,
    /// The second one.
    pub from_y: Data,
    /// The first number of each tip.
    pub to_x: Data,
    /// The second one.
    pub to_y: Data,
}

/// Texts at places.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Names<'i> {
    /// The first number of each place.
    pub x: Data,
    /// The second one.
    pub y: Data,
    /// The texts, one for each place.
    pub texts: RefVec<'i, &'i str>,
}

/// Rectangles between two corners each, in any order.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Boxes {
    /// The first number of one corner.
    pub from_x: Data,
    /// The second one.
    pub from_y: Data,
    /// The first number of the corner across from it.
    pub to_x: Data,
    /// The second one.
    pub to_y: Data,
}
