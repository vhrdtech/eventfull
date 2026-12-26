//! Why a drawing is refused, and which mark is to blame.

use core::fmt;

/// What is wrong with a drawing, and where. It holds no text of the drawing, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Refused {
    /// Where.
    pub at: Place,
    /// What.
    pub why: Why,
}

/// A part of a drawing. Its numbers count from 0; the text of an error counts from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Place {
    /// All of it.
    Drawing,
    /// A column that is sent.
    Column(usize),
    /// A pane.
    Pane(usize),
    /// An axis of a pane.
    Axis {
        /// The pane.
        pane: usize,
        /// Which axis of it.
        axis: AxisAt,
    },
    /// A layer.
    Layer {
        /// The pane.
        pane: usize,
        /// The layer in it.
        layer: usize,
    },
    /// One mark of a layer.
    Mark {
        /// The pane.
        pane: usize,
        /// The layer in it.
        layer: usize,
        /// The row of the mark.
        row: usize,
    },
    /// A note.
    Note(usize),
}

/// Which axis of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AxisAt {
    /// The one across.
    X,
    /// The one up, or the radius.
    Y,
    /// The one at the right.
    Right,
}

/// What a refusal is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum What {
    /// The bytes of the drawing.
    DrawingByte,
    /// The bytes of a block.
    BlockByte,
    /// The bytes of the columns.
    ColumnByte,
    /// Columns.
    Column,
    /// Panes.
    Pane,
    /// Axes.
    Axis,
    /// Layers.
    Layer,
    /// Marks.
    Mark,
    /// Circles.
    Circle,
    /// Grids of cells.
    Grid,
    /// Percent of the limits of marks, circles and lines of equal value together.
    Together,
    /// Values.
    Value,
    /// Rows.
    Row,
    /// Texts.
    Text,
    /// Units.
    Unit,
    /// Notes.
    Note,
    /// Folded stretches.
    Fold,
    /// Gaps.
    Gap,
    /// Lines of equal value.
    Level,
    /// Cells times lines of equal value.
    LevelCell,
    /// Rows of series in no order along x.
    Scattered,
    /// Lines of a card.
    Field,
    /// The scale of an axis.
    Scale,
    /// The range of an axis.
    Range,
    /// How a second axis follows from the first.
    Relation,
    /// The place of a mark.
    Spot,
    /// Edges of bins or cells.
    Edge,
    /// Radii.
    Radius,
    /// Errors of values.
    Error,
    /// Colours by a value.
    Shade,
    /// Ids of marks.
    Id,
    /// Looks.
    Look,
    /// The share of a pane in the room.
    Share,
    /// What is added to a layer.
    Lift,
    /// The plane of a pane.
    Plane,
    /// What a click does.
    Click,
    /// Offered tables.
    Table,
    /// Offered tracks.
    Track,
    /// Ticks.
    Tick,
    /// Properties of devices.
    Property,
}

/// Why a drawing is refused.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Why {
    /// The bytes are no such message of this version.
    Bytes(shrink_wrap::Error),
    /// There are more than allowed.
    TooMany {
        /// Of what.
        what: What,
        /// How many, or more than this.
        has: u64,
        /// The most allowed.
        max: u64,
    },
    /// There is none, or fewer than needed.
    TooFew(What),
    /// There are not as many as belong together.
    Unequal {
        /// Of what.
        what: What,
        /// How many there are.
        has: u64,
        /// How many there must be.
        want: u64,
    },
    /// A text is blank, too long, or has a character that misleads.
    Text(What),
    /// It is of a kind that is newer than this version.
    Newer(What),
    /// It names something that is not there or was not offered.
    NoPlace(What),
    /// A number is not finite, not whole where it must be, or outside its bounds.
    Number(What),
    /// It does not rise, or overlaps the one before.
    Order(What),
    /// It does not go with the rest: a bar on a Smith chart, a name on a scale of numbers.
    Unfit(What),
    /// The person did not allow it.
    NotAllowed(What),
    /// A block came that was not due, or fewer than were said.
    OutOfTurn,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.why)
    }
}

impl core::error::Error for Refused {}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let one = |n: &usize| n.saturating_add(1);
        match self {
            Self::Drawing => f.write_str("the drawing"),
            Self::Column(column) => write!(f, "column {}", one(column)),
            Self::Pane(pane) => write!(f, "pane {}", one(pane)),
            Self::Axis { pane, axis } => {
                let axis = match axis {
                    AxisAt::X => "the axis across",
                    AxisAt::Y => "the axis up",
                    AxisAt::Right => "the axis at the right",
                };
                write!(f, "{axis} of pane {}", one(pane))
            }
            Self::Layer { pane, layer } => write!(f, "layer {} of pane {}", one(layer), one(pane)),
            Self::Mark { pane, layer, row } => {
                write!(f, "mark {} in layer {} of pane {}", one(row), one(layer), one(pane))
            }
            Self::Note(note) => write!(f, "note {}", one(note)),
        }
    }
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DrawingByte => "bytes of a drawing",
            Self::BlockByte => "bytes of a block",
            Self::ColumnByte => "bytes of columns",
            Self::Column => "columns",
            Self::Pane => "panes",
            Self::Axis => "axes",
            Self::Layer => "layers",
            Self::Mark => "marks",
            Self::Circle => "circles",
            Self::Grid => "grids of cells",
            Self::Together => "percent of the marks, circles and lines of equal value together",
            Self::Value => "values",
            Self::Row => "rows",
            Self::Text => "texts",
            Self::Unit => "units",
            Self::Note => "notes",
            Self::Fold => "folded stretches",
            Self::Gap => "gaps",
            Self::Level => "lines of equal value",
            Self::LevelCell => "cells times lines of equal value",
            Self::Scattered => "rows of series in no order along x",
            Self::Field => "lines of a card",
            Self::Scale => "scales",
            Self::Range => "ranges",
            Self::Relation => "relations of a second axis",
            Self::Spot => "places",
            Self::Edge => "edges",
            Self::Radius => "radii",
            Self::Error => "errors of values",
            Self::Shade => "values of colours",
            Self::Id => "ids",
            Self::Look => "looks",
            Self::Share => "shares of the room",
            Self::Lift => "lifts",
            Self::Plane => "planes",
            Self::Click => "clicks",
            Self::Table => "tables",
            Self::Track => "tracks",
            Self::Tick => "ticks",
            Self::Property => "properties of devices",
        })
    }
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Debug: the decoder's errors have no Display in every build
            Self::Bytes(cause) => write!(f, "the bytes are not of this contract: {cause:?}"),
            Self::TooMany { what, has, max } => write!(f, "{has} {what}, at most {max} are allowed"),
            Self::TooFew(what) => write!(f, "too few {what}"),
            Self::Unequal { what, has, want } => write!(f, "{has} {what} where {want} belong together"),
            Self::Text(what) => write!(f, "one of the {what} is blank, too long or has an invisible character"),
            Self::Newer(what) => write!(f, "one of the {what} is of a kind this version does not know"),
            Self::NoPlace(what) => write!(f, "one of the {what} is named and not there"),
            Self::Number(what) => write!(f, "a number of the {what} is not finite, not whole or outside its bounds"),
            Self::Order(what) => write!(f, "the {what} are not in order"),
            Self::Unfit(what) => write!(f, "one of the {what} does not go with the rest"),
            Self::NotAllowed(what) => write!(f, "one of the {what} is not allowed by the person"),
            Self::OutOfTurn => f.write_str("a block that was not due, or one that is missing"),
        }
    }
}

/// `why` unless it is `right`.
pub(crate) fn require(right: bool, why: Why) -> Result<(), Why> {
    if right { Ok(()) } else { Err(why) }
}

/// Whether there are at most `max` of `what`.
pub(crate) fn at_most(what: What, has: u64, max: u64) -> Result<(), Why> {
    require(has <= max, Why::TooMany { what, has, max })
}
