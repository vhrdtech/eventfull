//! The most a side of a feed takes.

use exact_units::prefix::One;
use exact_units::units::{Byte, Item};
use exact_units::{Bytes, Count, Fixed, Millis};
use shrink_wrap::prelude::*;

/// The credit of `input`: 4 MiB. At 64 KiB a frame it is 64 frames on the way, enough for more than 500 MB/s between two
/// programs of one PC. More only makes a call beside the feed wait longer.
pub const INPUT_CREDIT: Bytes<u32> = Fixed::new(4 << 20);
/// The most of `output` on the way and not yet taken: 1 MiB. Four times that was no faster, and a call beside the feed
/// waited three times as long.
pub const OUTPUT_WINDOW: Bytes<u32> = Fixed::new(1 << 20);
/// How long a live item waits for others before it goes out in a block, unless the attach says otherwise: 20 ms, so a lane
/// drawn 50 times a second shows it in the next picture.
pub const DELAY_MAX: Millis<u32> = Fixed::new(20);
/// The tracks of one direction, whatever [Limits::tracks] says: an attach names each, and it must fit one message.
pub const TRACKS_MAX: usize = 4096;
/// The reason a side gives when a track fails or an attach is refused, in bytes: a sentence or two.
pub const REASON_MAX: usize = 300;

/// The most one side takes, told to the other at the attach.
///
/// The other side sends within them. The side that set them checks every frame against them before it takes memory.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Limits {
    /// The bytes one frame carries.
    pub frame: Fixed<Byte, One, u32>,
    /// A block as it travels.
    pub block: Fixed<Byte, One, u32>,
    /// A block's columns unpacked, together.
    pub unpacked: Fixed<Byte, One, u32>,
    /// All blocks and definitions that have begun and are not whole yet.
    pub unfinished: Fixed<Byte, One, u32>,
    /// One definition: a type with all it names is the largest.
    pub definition: Fixed<Byte, One, u32>,
    /// All definitions of an attach together.
    pub definitions: Fixed<Byte, One, u32>,
    /// Tracks defined.
    pub tracks: Count<Item, u32>,
}

impl Limits {
    /// The limits of a side that sets none of its own.
    ///
    /// - `frame` 64 KiB: the rate stops growing there, and a call waits for at most one frame.
    /// - `block` 16 MiB and `unpacked` 64 MiB: a sealed chunk goes as it is, and a store seals one at 1 MiB unless told otherwise.
    /// - `unfinished` 64 MiB: a block of 1 MiB for each of 64 tracks at once.
    /// - `definition` 1 MiB and `definitions` 16 MiB: a bundle of a large protocol is some 100 KiB.
    /// - `tracks` 1024: a bus with a track for each of its signals.
    pub const DEFAULT: Self = Self {
        frame: Fixed::new(64 << 10),
        block: Fixed::new(16 << 20),
        unpacked: Fixed::new(64 << 20),
        unfinished: Fixed::new(64 << 20),
        definition: Fixed::new(1 << 20),
        definitions: Fixed::new(16 << 20),
        tracks: Count::new(1024),
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
