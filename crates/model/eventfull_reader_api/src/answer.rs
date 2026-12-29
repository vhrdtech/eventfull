//! What a reader answers: whether it knows a file, the bytes it needs, what the file holds, its rows.

use eventfull_table_api::{Block, Column, Condition, Note, Stored};
#[cfg(feature = "std")]
use eventfull_table_api::{BlockOwned, ColumnOwned, ConditionOwned, NoteOwned};
use exact_units::Ppm;
use shrink_wrap::prelude::*;

#[cfg(feature = "std")]
use crate::RecordingOwned;
use crate::{Recording, Short};

/// What the readers of a module take a file for.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Recognised<'i> {
    /// At most one per reader. A reader that is not here does not know the file.
    pub guesses: RefVec<'i, Guess<'i>>,
}

/// What one reader takes a file for.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Guess<'i> {
    /// The reader's place in the module's list.
    pub reader: u16,
    /// How sure it is.
    pub sure: Sure,
    /// Why, as a sentence for the person: `The file starts as LabSpec 6 files do.`
    pub reason: &'i str,
}

/// How sure a reader is that a file is of its format.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Sure {
    /// It is not. The reason helps where the file looks as if: a newer version.
    No,
    /// It may be: the person decides.
    Perhaps,
    /// It is.
    Sure,
}

/// What a call gives back: rows, and what the host does next.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Step<'i> {
    /// The next rows of a part. Its place counts in [`Found::parts`](Found). None before the host called `read`.
    pub block: Option<Block<'i>>,
    /// What the host does next.
    pub next: Next<'i>,
}

/// What the host does after a step.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Next<'i> {
    /// It reads these bytes and calls `give` with them.
    Give(Ask),
    /// The module has more to compute or to give: it calls `take`.
    Take {
        /// How much of the work is done, where known. It starts anew once the host called `read`.
        done: Option<Ppm<u32>>,
    },
    /// The module knows what the file holds. The host calls `read` with what it wants, or `cancel`. It comes once.
    Choose(
        /// What the file holds.
        Found<'i>,
    ),
    /// Every part and recording is whole and the job is gone.
    Done(
        /// What only the rows could show.
        Rest<'i>,
    ),
    /// The module is ready to write this recording. The host attaches the feed for its run, then calls `take`.
    Open {
        /// Its place in [`Found::recordings`](Found): the next one that the host wants.
        recording: u16,
    },
    /// The module has no room in the feed. The host calls `take` once it has taken so many frames.
    Room {
        /// The frames of this attach, counted from its start. It rises from answer to answer.
        until: u64,
        /// How much of the work is done, where known.
        done: Option<Ppm<u32>>,
    },
}

/// Bytes of the file. They lie within it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Ask {
    /// Where they start.
    pub at: u64,
    /// How many, 1 to [ASK_BYTES_MAX](crate::ASK_BYTES_MAX).
    pub len: u32,
}

/// What a file holds, said before anything of it is taken in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct Found<'i> {
    /// The tables and grids, at most [TABLES_MAX](eventfull_table_api::TABLES_MAX). A file without any part and
    /// any recording is an error, `Unfit`.
    pub parts: RefVec<'i, Part<'i>>,
    /// The recordings, at most [RECORDINGS_MAX](crate::RECORDINGS_MAX). A file with more is an error, `TooLarge`.
    pub recordings: RefVec<'i, Recording<'i>>,
    /// What the file says beside its numbers, such as its history, and what the person should look at.
    pub notes: RefVec<'i, Note<'i>>,
    /// What would be left out. At most [LEFT_OUT_MAX](crate::LEFT_OUT_MAX).
    pub left_out: RefVec<'i, LeftOut<'i>>,
}

/// What only the rows of a file could show.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct Rest<'i> {
    /// More to know.
    pub notes: RefVec<'i, Note<'i>>,
    /// More that was left out.
    pub left_out: RefVec<'i, LeftOut<'i>>,
    /// Every track that has fewer samples or items than the file states.
    pub short: RefVec<'i, Short>,
}

/// Something in the file that the reader met and does not give: a block of a kind it does not know, a picture.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct LeftOut<'i> {
    /// What it is, as a sentence for the person. At most [SENTENCE_MAX](eventfull_table_api::SENTENCE_MAX).
    pub text: &'i str,
    /// Where it is in the file, where it is at one place.
    pub at: Option<Extent>,
}

/// A stretch of the file. It lies within it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Extent {
    /// Where it starts.
    pub at: u64,
    /// How many bytes it has.
    pub len: u64,
}

/// A table or a grid of a file.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Part<'i> {
    /// Its name: from the file where it has one.
    pub name: &'i str,
    /// What it was measured under: exposure, laser line, the instrument.
    pub conditions: RefVec<'i, Condition<'i>>,
    /// What it is.
    pub shape: PartShape<'i>,
}

/// What a part of a file is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum PartShape<'i> {
    /// Rows of columns.
    Table {
        /// The columns.
        columns: RefVec<'i, Column<'i>>,
        /// How many rows, where known.
        rows: Option<u64>,
    },
    /// Numbers over axes of their own, such as a map of spectra. Its blocks have one column with a row per cell, the last
    /// axis running fastest. A grid of complex numbers has a second column with the imaginary parts.
    Grid {
        /// The axes, 1 to [AXES_MAX](crate::AXES_MAX).
        axes: RefVec<'i, Axis<'i>>,
        /// What the cells are.
        cells: Quantity<'i>,
    },
}

/// An axis of a grid.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Axis<'i> {
    /// Its name, unlike every other's of the grid.
    pub name: &'i str,
    /// Its unit, empty for none.
    pub unit: &'i str,
    /// Where its cells are.
    pub places: AxisPlaces<'i>,
}

/// The places of an axis. They rise or fall all the way.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum AxisPlaces<'i> {
    /// Place n is `first + step * n`.
    Regular {
        /// The first place.
        first: f64,
        /// From one to the next, not 0.
        step: f64,
        /// How many there are, at least one.
        count: u32,
    },
    /// Each by itself. At most [PLACES_MAX](crate::PLACES_MAX) in a message.
    Listed(RefVec<'i, f64>),
}

/// What the cells of a grid are.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Quantity<'i> {
    /// Its name: `counts`.
    pub name: &'i str,
    /// Its unit, empty for none.
    pub unit: &'i str,
    /// The type they are stored and sent in.
    pub stored: Stored,
    /// Whether they are complex numbers.
    pub complex: bool,
}
