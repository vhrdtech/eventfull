//! A layer: marks of one kind, how they look, and what they tell and do.

use shrink_wrap::prelude::*;

use crate::{Axis, Click, Data, Field, Mark};
#[cfg(feature = "std")]
use crate::{AxisOwned, ClickOwned, FieldOwned, MarkOwned};

/// Marks of one kind with one look.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Layer<'i> {
    /// Its name, for the pane and the card. Empty: none.
    pub name: &'i str,
    /// The marks.
    pub mark: Mark<'i>,
    /// How they look.
    pub look: Look,
    /// Which axis up they belong to.
    pub side: Side,
    /// What is added to every number up, to put curves over each other.
    pub lift: f64,
    /// A colour for each mark by a third number. Only for points, circles and boxes.
    pub shades: Option<Shades<'i>>,
    /// Which thing each mark is: whole numbers not below 0. Marks of any layer with the same number are the same thing,
    /// so the app shows them together and finds them again in the next drawing.
    pub ids: Option<Data>,
    /// What the card at a mark says, one entry a line.
    pub card: RefVec<'i, Field<'i>>,
    /// What a click on a mark does.
    pub click: Option<Click<'i>>,
}

/// Which axis up a layer belongs to.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Side {
    /// The one at the left.
    Left,
    /// The one at the right.
    Right,
}

/// A colour for each mark, by a number.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Shades<'i> {
    /// One for each mark. NaN: it has none, and is grey.
    pub values: Data,
    /// The scale of the colours: title, unit, scale, range and direction. The app picks the colours.
    pub heat: Axis<'i>,
}

/// How marks look: by what they mean. The theme of the app turns that into colours.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Look {
    /// What they mean.
    pub role: Role,
    /// The dashes of a line.
    pub dash: Dash,
    /// The shape of a point.
    pub symbol: Symbol,
    /// The width of a line, in points: over 0, at most [WIDTH_MAX](crate::WIDTH_MAX).
    pub width: f32,
    /// The size of a point, in points: over 0, at most [SIZE_MAX](crate::SIZE_MAX).
    pub size: f32,
    /// Whether the layer's name stands at it.
    pub named: bool,
}

/// What marks mean.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Role {
    /// One of several series, by number.
    Series(u8),
    /// A line around or between things.
    Outline,
    /// Something in the background.
    Quiet,
    /// Something at work.
    Busy,
    /// Something to look at.
    Warning,
    /// Something wrong.
    Fault,
}

/// The dashes of a line.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Dash {
    /// None.
    Solid,
    /// Dashes.
    Dashed,
    /// Dots.
    Dotted,
    /// A dash and a dot.
    DashDot,
}

/// The shape of a point.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Symbol {
    /// A full circle.
    Dot,
    /// A circle.
    Ring,
    /// A square.
    Square,
    /// A triangle.
    Triangle,
    /// A diamond.
    Diamond,
    /// A cross with upright lines.
    Plus,
    /// A cross with slanted lines.
    Cross,
}

impl Look {
    /// The look of `role`: a line of 1.5 points, dots of 5 points, the name at it.
    pub const fn role(role: Role) -> Self {
        Self {
            role,
            dash: Dash::Solid,
            symbol: Symbol::Dot,
            width: 1.5,
            size: 5.0,
            named: true,
        }
    }
}
