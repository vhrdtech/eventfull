//! What a module can write.

use shrink_wrap::prelude::*;

/// The formats of a module. Their bytes are the `about` of the contract in the module's shape, so a host knows them
/// without a start. [Formats::read] checks them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Formats<'i> {
    /// The formats, in the order they are offered. At most [FORMATS_MAX](crate::FORMATS_MAX).
    pub formats: RefVec<'i, FormatInfo<'i>>,
}

/// A file format a module writes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct FormatInfo<'i> {
    /// Unique in the module: `mf4`. Commands and stored settings name the format `tech.vhrd.mf4/mf4`.
    pub id: &'i str,
    /// Its name in a window.
    pub label: &'i str,
    /// One sentence: what it is good for.
    pub about: &'i str,
    /// Its file extensions without the dot, the usual one first.
    pub extensions: RefVec<'i, &'i str>,
    /// Its media type: `text/csv`.
    pub media_type: &'i str,
    /// The kinds of tracks it takes, each once.
    pub takes: RefVec<'i, Takes>,
    /// How the host shows it before the export.
    pub preview: Preview,
    /// The ids of the settings groups it reads, in the order they are shown.
    pub settings: RefVec<'i, &'i str>,
}

/// A kind of track a format takes. The answer to `check` has the last word.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Takes {
    /// The kind of track.
    pub shape: ShapeKind,
    /// The most tracks of this kind in one export.
    pub tracks_max: u16,
}

/// The kinds of tracks, see [`Shape`](crate::Shape).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum ShapeKind {
    /// Rows of typed cells.
    Table,
    /// Channels sampled at one rate.
    Samples,
    /// Frames of CAN buses.
    CanFrames,
    /// Changes of digital signals.
    Levels,
    /// Values over time and one more axis.
    Grid,
    /// Channels sampled at one rate, taken as the blocks they were recorded in over the feed.
    SampleBlocks,
    /// Signals of a bank, taken as the blocks they were recorded in over the feed.
    SignalBlocks,
}

/// How a format is shown before the export.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = unib32)]
pub enum Preview {
    /// The file is text: its first lines are the preview.
    Text,
    /// The file is a table: the host shows the first rows it would send.
    Rows,
    /// The file is sound: the host draws the samples it would send, beside what [`Verdict::about`](crate::Verdict) says.
    Sound,
    /// The file is arrays of numbers: what [`Verdict::about`](crate::Verdict) says of them, then the first values.
    Arrays,
    /// The format has none; the host says so.
    None,
}
