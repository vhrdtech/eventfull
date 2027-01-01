//! What a host asks to export: tracks, facts and settings.

use eventfull_module_api::GroupValue;
#[cfg(feature = "std")]
use eventfull_module_api::GroupValueOwned;
use shrink_wrap::prelude::*;

#[cfg(feature = "std")]
use crate::RecordedOwned;
use crate::{Recorded, RecordedInput};

/// An export to write.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Request<'i> {
    /// The id of the format, [`FormatInfo::id`](crate::FormatInfo).
    pub format: &'i str,
    /// What the data is called.
    pub title: &'i str,
    /// The program that asks and its version, for the file's origin.
    pub program: &'i str,
    /// Where the data is from. At most [FACTS_MAX](crate::FACTS_MAX).
    pub facts: RefVec<'i, Fact<'i>>,
    /// The tracks, in the order their blocks come. At most [TRACKS_MAX](crate::TRACKS_MAX).
    pub tracks: RefVec<'i, Track<'i>>,
    /// Every settings group the format names, whole.
    pub settings: RefVec<'i, GroupValue<'i>>,
}

/// Where the data is from, or how it was made.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Fact<'i> {
    /// What it is: `Sample rate`.
    pub name: &'i str,
    /// Its value.
    pub value: Scalar<'i>,
    /// Its unit; empty without one.
    pub unit: &'i str,
}

/// One exact value.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Scalar<'i> {
    /// It was not recorded.
    NotRecorded,
    /// Yes or no.
    Bool(bool),
    /// A whole number.
    Int(i128),
    /// `mantissa * 10^exponent`.
    Decimal {
        /// The digits.
        mantissa: i128,
        /// The power of ten.
        exponent: i8,
    },
    /// `num / den`.
    Ratio {
        /// The numerator.
        num: i128,
        /// The denominator, never 0.
        den: u64,
    },
    /// A floating-point number.
    F64(f64),
    /// A text.
    Text(&'i str),
    /// Bytes.
    Bytes(RefVec<'i, u8>),
    /// A tick of the track's clock. In the facts of the whole export: nanoseconds from the Unix epoch.
    Time(i64),
}

/// Data of one source over one clock.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Track<'i> {
    /// Its name.
    pub name: &'i str,
    /// The device or file it is from; empty when not known.
    pub source: &'i str,
    /// The clock of its times.
    pub clock: Clock,
    /// What is known of this track alone. At most [FACTS_MAX](crate::FACTS_MAX).
    pub facts: RefVec<'i, Fact<'i>>,
    /// What its blocks hold.
    pub shape: Shape<'i>,
}

/// A clock. Every time of a track is a whole number of its ticks.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Clock {
    /// Its rate.
    pub ticks_per_second: Ratio,
    /// The tick that relative times count from.
    pub start: i64,
    /// Nanoseconds from the Unix epoch to tick 0; none for a clock without a date.
    pub wall_zero: Option<i64>,
}

/// An exact fraction, both parts above 0.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Ratio {
    /// The numerator.
    pub num: u64,
    /// The denominator.
    pub den: u64,
}

/// What the blocks of a track hold. A length is none where nobody knows it before the end.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Shape<'i> {
    /// Rows of typed cells: items with their fields, a spectrum, a table on the screen.
    Table {
        /// The columns. At most [COLUMNS_MAX](crate::COLUMNS_MAX).
        columns: RefVec<'i, Column<'i>>,
        /// How many rows come.
        rows: Option<u64>,
    },
    /// Channels sampled together at one rate.
    Samples {
        /// The channels. At most [COLUMNS_MAX](crate::COLUMNS_MAX).
        channels: RefVec<'i, Channel<'i>>,
        /// The type the samples are recorded in.
        stored: Stored,
        /// Frames per second.
        rate: Ratio,
        /// The tick of frame 0.
        first: i64,
        /// How many frames there are, the missing ones included.
        frames: Option<u64>,
        /// How many of them were not recorded.
        missing: Option<u64>,
    },
    /// Frames of one or more CAN buses, merged by time.
    CanFrames {
        /// The names of the buses. At most [COLUMNS_MAX](crate::COLUMNS_MAX).
        buses: RefVec<'i, &'i str>,
        /// How many frames come.
        frames: Option<u64>,
    },
    /// Changes of one or more digital signals, merged by time.
    Levels {
        /// The names of the signals. At most [COLUMNS_MAX](crate::COLUMNS_MAX).
        signals: RefVec<'i, &'i str>,
        /// How many changes come.
        changes: Option<u64>,
        /// The tick the last levels hold to. No change comes after it.
        end: i64,
    },
    /// Values at steps of time and at every place of one more axis: a spectrogram, a histogram over time.
    Grid {
        /// What the values are.
        cell: Channel<'i>,
        /// The type they are recorded in. A step takes at most half of [BLOCK_BYTES_MAX](crate::BLOCK_BYTES_MAX).
        stored: Stored,
        /// The axis beside time.
        axis: Axis<'i>,
        /// How many steps come.
        steps: Option<u64>,
    },
    /// Channels sampled together at one rate, taken as recorded blocks over the feed. All but `recorded` is as in
    /// [`Shape::Samples`](crate::Shape::Samples).
    SampleBlocks {
        /// The channels written, one for an I/Q pair. At most [COLUMNS_MAX](crate::COLUMNS_MAX).
        channels: RefVec<'i, Channel<'i>>,
        /// The type the numbers go out in.
        stored: Stored,
        /// Frames per second.
        rate: Ratio,
        /// The tick of frame 0.
        first: i64,
        /// How many frames there are, the missing ones included.
        frames: Option<u64>,
        /// How many of them were not recorded.
        missing: Option<u64>,
        /// Where in the feed they are.
        recorded: Recorded<'i>,
    },
    /// Signals of a bank of digital signals, taken as recorded blocks over the feed. Names, scopes, widths and names of
    /// values come with the bank's definition there.
    SignalBlocks {
        /// How many signals the bank has.
        signals: u32,
        /// The signals to write, by their number in the bank, rising; none for all of them.
        picked: RefVec<'i, u32>,
        /// The tick the last levels hold to. No change after it is written.
        end: i64,
        /// The parts of runs, one after the other in time, their items the changes of the bank. At most
        /// [INPUTS_MAX](crate::INPUTS_MAX). A run that is closed, aborted or cut is taken whole with an end item of `u64::MAX`: an end at its last
        /// change would leave out how long the levels held after it.
        inputs: RefVec<'i, RecordedInput>,
    },
}

/// An axis of evenly spaced places. Place `n` is at `(first + n * step) / den`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Axis<'i> {
    /// Its name: `Frequency`.
    pub name: &'i str,
    /// The unit of its places; empty without one.
    pub unit: &'i str,
    /// What it is, in a sentence; empty without one.
    pub description: &'i str,
    /// How many places it has, above 0.
    pub places: u32,
    /// The numerator of the first place.
    pub first: i64,
    /// The numerator of the distance from a place to the next.
    pub step: i64,
    /// The denominator of both, above 0.
    pub den: u64,
}

/// A column of a table.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Column<'i> {
    /// Its name.
    pub name: &'i str,
    /// The unit of its values; empty without one.
    pub unit: &'i str,
    /// What it is, in a sentence; empty without one.
    pub description: &'i str,
    /// What it is to its row.
    pub role: Role,
    /// What its values are.
    pub kind: Kind,
}

/// What a column is to its row. A format with a time axis takes `Start` and `End` for it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = unib32)]
pub enum Role {
    /// A value.
    Value,
    /// The time the row starts at.
    Start,
    /// The time the row ends at.
    End,
}

/// What the values of a column are, with the bounds a format needs to say what it cannot hold.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = unib32)]
pub enum Kind {
    /// Yes or no.
    Bool,
    /// A whole number from `min` to `max`.
    Int {
        /// The smallest.
        min: i128,
        /// The largest.
        max: i128,
    },
    /// A decimal number.
    Decimal {
        /// The most digits a mantissa has.
        digits_max: u8,
    },
    /// A fraction.
    Ratio {
        /// Every denominator divides it.
        den: u64,
    },
    /// A floating-point number of 32 bits.
    F32,
    /// A floating-point number of 64 bits.
    F64,
    /// A text.
    Text {
        /// The most characters, where known.
        chars_max: Option<u32>,
    },
    /// Bytes.
    Bytes {
        /// The most bytes, where known.
        bytes_max: Option<u32>,
    },
    /// A tick of the track's clock.
    Time,
}

/// A channel of samples.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Channel<'i> {
    /// Its name.
    pub name: &'i str,
    /// The unit of its values; empty without one.
    pub unit: &'i str,
    /// What it is, in a sentence; empty without one.
    pub description: &'i str,
    /// How a stored number becomes a value in `unit`; none where it is the value.
    pub scale: Option<Scale>,
}

/// An exact linear scale: `stored * factor + offset`. Both denominators are above 0.
///
/// A series whose scale does not fit is sent as scaled `F64`, and the host names the rounding as a loss.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Scale {
    /// The numerator of the factor.
    pub factor_num: i64,
    /// The denominator of the factor.
    pub factor_den: u64,
    /// The numerator of the offset.
    pub offset_num: i64,
    /// The denominator of the offset.
    pub offset_den: u64,
}

/// The type samples are recorded in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Stored {
    /// 8 bits, signed.
    I8,
    /// 8 bits, unsigned.
    U8,
    /// 16 bits, signed.
    I16,
    /// 16 bits, unsigned.
    U16,
    /// 24 bits, signed. The samples come in [`Values::I32`](crate::Values::I32).
    I24,
    /// 32 bits, signed.
    I32,
    /// 32 bits, unsigned.
    U32,
    /// 64 bits, signed.
    I64,
    /// 64 bits, unsigned.
    U64,
    /// Floating point, 32 bits.
    F32,
    /// Floating point, 64 bits.
    F64,
}
