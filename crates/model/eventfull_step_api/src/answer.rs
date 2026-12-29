//! What a step answers: which tables come out, their rows, and what it found.

use eventfull_table_api::{Band, Block, Column, ColumnAt, Condition, Mark, Measure, Note, Place};
#[cfg(feature = "std")]
use eventfull_table_api::{BandOwned, BlockOwned, ColumnOwned, ConditionOwned, MarkOwned, NoteOwned};
use exact_units::Ppm;
use shrink_wrap::prelude::*;

/// What a step would give, said before it starts.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Plan<'i> {
    /// The tables that come out. None at all where only bands, marks or notes do.
    pub tables: RefVec<'i, Output<'i>>,
    /// What the person should know before: a setting that hardly fits, rows it will not use. Their places count in
    /// [tables](Self::tables).
    pub notes: RefVec<'i, Note<'i>>,
}

/// A table that comes out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Output<'i> {
    /// Its name: `Baseline`, `Bands`.
    pub name: &'i str,
    /// Which rows it has.
    pub rows: Rows,
    /// Its columns.
    pub columns: RefVec<'i, OutputColumn<'i>>,
    /// Conditions that hold for it beside those of the table the step works on.
    pub conditions: RefVec<'i, Condition<'i>>,
}

/// The rows of a table that comes out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Rows {
    /// Row for row those of a table that went in, so its columns stand beside that table's own.
    Of {
        /// The table's place in the request.
        table: u16,
    },
    /// Rows of its own.
    Own {
        /// How many, where known.
        rows: Option<u64>,
    },
}

/// A column that comes out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct OutputColumn<'i> {
    /// What it is.
    pub column: Column<'i>,
    /// What it is to a column that went in.
    pub relation: Relation,
}

/// What a column that comes out is to one that went in. The app draws and keeps it by this.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Relation {
    /// Nothing: a result of its own.
    New,
    /// The result in its place: a smoothed curve. In a table with rows of its own the whole table is in the place of the
    /// other: a curve that was cut or resampled.
    Replaces(ColumnAt),
    /// A part of it that the step takes away: a baseline, ripple. The unit and the rows are those of the other column.
    TakenFrom(ColumnAt),
    /// It lies over it in the plot, in the same unit: a fitted curve. In a table with rows of its own that table has an
    /// independent column of numbers to draw it along.
    Over(ColumnAt),
}

/// What a call gives back: rows, and what the host does next.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Step<'i> {
    /// The next rows of a table that comes out. The table's place counts in the plan.
    pub block: Option<Block<'i>>,
    /// What the host does next.
    pub next: Next<'i>,
}

/// What the host does after a step.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Next<'i> {
    /// It sends the next block, or calls `finish` after the last one.
    Block,
    /// The module has more to compute or to give: it calls `take`.
    Take {
        /// How much of the work is done, where known.
        done: Option<Ppm<u32>>,
    },
    /// Every table is whole and the job is gone.
    Done(
        /// What the step found.
        Findings<'i>,
    ),
}

/// What a step found beside its tables.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct Findings<'i> {
    /// Bands. At most [BANDS_MAX](crate::BANDS_MAX).
    pub bands: RefVec<'i, Band<'i>>,
    /// How the errors of two bands of one fit go together. At most [BAND_PAIRS_MAX](crate::BAND_PAIRS_MAX), each pair of
    /// bands once. Nothing is known of a pair that is not here, which is not the same as a correlation of 0.
    pub band_pairs: RefVec<'i, BandPair>,
    /// Points and regions. At most [MARKS_MAX](crate::MARKS_MAX).
    pub marks: RefVec<'i, Mark<'i>>,
    /// Single numbers with a name. At most [FIGURES_MAX](crate::FIGURES_MAX).
    pub figures: RefVec<'i, Figure<'i>>,
    /// What was looked for and did not show, each with the greatest it can be. At most [LIMITS_MAX](crate::LIMITS_MAX).
    pub limits: RefVec<'i, Limit<'i>>,
    /// What the person should know now. Their places count in the plan's tables and in [bands](Self::bands).
    pub notes: RefVec<'i, Note<'i>>,
}

/// How the errors of two bands of one fit go together.
///
/// An app that makes a figure of both bands later, such as a ratio of their areas, needs it for the error of that figure:
/// a correlation times the errors of both numbers is their covariance.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct BandPair {
    /// The place of one band in [bands](Findings::bands), the smaller of the two.
    pub one: u16,
    /// The place of the other band.
    pub other: u16,
    /// The correlation of their areas, -1 to 1. `None`: it is not known, as where one has no error.
    pub area_correlation: Option<f64>,
    /// The correlation of their heights, as that of their areas.
    pub height_correlation: Option<f64>,
}

/// A single number with a name: the ratio of two areas, the period of a ripple, the share of a shape in a band.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Figure<'i> {
    /// Its name: `Area D/G`.
    pub name: &'i str,
    /// Its unit, empty for none.
    pub unit: &'i str,
    /// What it is about. The places count in the plan's tables and in the bands beside it.
    pub place: Place,
    /// The number.
    pub number: Measure,
}

/// The greatest a number can be that was looked for and did not show: the height of a band at a known place.
///
/// It is no [Figure] of 0: the number is not known, only that it is not above this.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Limit<'i> {
    /// The name of the number: `Height at 1590 1/cm`.
    pub name: &'i str,
    /// Its unit, empty for none.
    pub unit: &'i str,
    /// What it is about. The places count in the plan's tables and in the bands beside it.
    pub place: Place,
    /// The number is at most this.
    pub at_most: f64,
    /// The chance that this is so, more than 0 and less than all: 950000 ppm for 95 %.
    pub confidence: Ppm<u32>,
}
