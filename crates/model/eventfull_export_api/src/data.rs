//! The data of an export, in blocks of columns.

use shrink_wrap::prelude::*;

/// A piece of one track. All of a track comes before the next track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Block<'i> {
    /// The track's place in the request.
    pub track: u16,
    /// The data, at most [BLOCK_BYTES_MAX](crate::BLOCK_BYTES_MAX).
    pub data: Data<'i>,
}

/// The data of a block, in the kind of its track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Data<'i> {
    /// Rows: one entry per column, all of the same length.
    Table(RefVec<'i, Cells<'i>>),
    /// Frames of samples.
    Samples {
        /// How many frames before the first of these were not recorded.
        ///
        /// A long gap comes as several blocks without values, each for no more frames than would fit in a block.
        missing: u64,
        /// The channels of each frame side by side.
        values: Values<'i>,
    },
    /// Frames of CAN buses.
    CanFrames(CanFrames<'i>),
    /// Changes of digital signals.
    Levels(Levels<'i>),
    /// Steps of a grid.
    Grid(GridSteps<'i>),
}

/// Whole steps of a grid in the order of time.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct GridSteps<'i> {
    /// When each step starts. Time nobody recorded is a wider distance between two.
    pub ticks: RefVec<'i, i64>,
    /// The places of each step side by side.
    pub values: Values<'i>,
}

/// The cells of one column.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Cells<'i> {
    /// One per row, or none at all where every row has a value.
    pub states: RefVec<'i, CellState>,
    /// One per row: 0 or an empty text where the row has no value.
    pub values: Values<'i>,
}

/// Whether a cell has a value.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = unib32)]
pub enum CellState {
    /// It has one.
    Value,
    /// The row has nothing for this column.
    Empty,
    /// There was a value, and it was not recorded.
    NotRecorded,
}

/// Values of one type. Whole numbers use the narrowest type that holds the bounds of the column's kind, see
/// [`IntType::of`](crate::IntType::of); times use `I64`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Values<'i> {
    /// Yes or no.
    Bool(RefVec<'i, bool>),
    /// 8 bits, signed.
    I8(RefVec<'i, i8>),
    /// 8 bits, unsigned.
    U8(RefVec<'i, u8>),
    /// 16 bits, signed.
    I16(RefVec<'i, i16>),
    /// 16 bits, unsigned.
    U16(RefVec<'i, u16>),
    /// 32 bits, signed.
    I32(RefVec<'i, i32>),
    /// 32 bits, unsigned.
    U32(RefVec<'i, u32>),
    /// 64 bits, signed.
    I64(RefVec<'i, i64>),
    /// 64 bits, unsigned.
    U64(RefVec<'i, u64>),
    /// 128 bits, signed.
    I128(RefVec<'i, i128>),
    /// Floating point, 32 bits.
    F32(RefVec<'i, f32>),
    /// Floating point, 64 bits.
    F64(RefVec<'i, f64>),
    /// Decimal numbers, `mantissa * 10^exponent`.
    Decimal {
        /// The digits.
        mantissas: RefVec<'i, i128>,
        /// The powers of ten.
        exponents: RefVec<'i, i8>,
    },
    /// Fractions.
    Ratio {
        /// The numerators.
        nums: RefVec<'i, i128>,
        /// The denominators, never 0.
        dens: RefVec<'i, u64>,
    },
    /// Texts and bytes. Value n ends at `ends[n]` and starts where the one before ends. A text is UTF-8, which the
    /// receiver checks.
    Bytes {
        /// Where each value ends.
        ends: RefVec<'i, u32>,
        /// All values, one after the other.
        bytes: RefVec<'i, u8>,
    },
}

/// Frames of CAN buses in the order of time, one entry of each list per frame.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct CanFrames<'i> {
    /// When each was on the bus.
    pub ticks: RefVec<'i, i64>,
    /// The bus, as its place in the shape.
    pub buses: RefVec<'i, u16>,
    /// The identifier: 11 bits, or 29 with [`CanFlags::extended`](CanFlags).
    pub ids: RefVec<'i, u32>,
    /// What kind of frame it is.
    pub flags: RefVec<'i, CanFlags>,
    /// The length in bytes the frame states. A remote frame has one and no data.
    pub lens: RefVec<'i, u8>,
    /// Where the data of each frame ends in `bytes`; it starts where the one before ends.
    pub ends: RefVec<'i, u32>,
    /// The data of all frames.
    pub bytes: RefVec<'i, u8>,
}

/// What kind of CAN frame it is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, Default, PartialEq, Eq))]
pub struct CanFlags {
    /// The identifier has 29 bits.
    pub extended: bool,
    /// It asks for data and has none.
    pub remote: bool,
    /// A CAN FD frame.
    pub fd: bool,
    /// The data went at the faster rate (CAN FD).
    pub rate_switch: bool,
    /// The sender was error passive (CAN FD).
    pub error_state: bool,
    /// The recording device sent it.
    pub sent: bool,
}

/// Changes of digital signals in the order of time, one entry of each list per change.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Levels<'i> {
    /// When each happened.
    pub ticks: RefVec<'i, i64>,
    /// The signal, as its place in the shape.
    pub signals: RefVec<'i, u16>,
    /// The level from then on.
    pub levels: RefVec<'i, Level>,
}

/// The level of a digital signal.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = unib32)]
pub enum Level {
    /// 0.
    Low,
    /// 1.
    High,
    /// Nothing was recorded from here to the next change.
    NotRecorded,
}
