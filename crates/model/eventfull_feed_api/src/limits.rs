//! The most a side of a feed takes.

use exact_units::prefix::One;
use exact_units::units::{Byte, Item};
use exact_units::{Bytes, Count, Fixed, Millis};
use shrink_wrap::prelude::*;

/// The credit of `input`: 1 MiB, 16 frames of 64 KiB on the way. Four times that was slower on two PCs, and a call beside
/// the feed waited longer.
pub const INPUT_CREDIT: Bytes<u32> = Fixed::new(1 << 20);
/// The most of `output` on the way and not yet taken: 1 MiB. Four times that was no faster, and a call beside the feed
/// waited three times as long.
pub const OUTPUT_WINDOW: Bytes<u32> = Fixed::new(1 << 20);
/// How long a live item waits for others before it goes out in a block, unless the attach says otherwise: 20 ms, so a lane
/// drawn 50 times a second shows it in the next picture.
pub const DELAY_MAX: Millis<u32> = Fixed::new(20);
/// The tracks of one direction, whatever [Limits::tracks] says: an attach names each, and it must fit one message.
pub const TRACKS_MAX: usize = 4096;
/// The signals that one answer names of all its banks together: 64 Ki take at most 320 KiB of its message. Who needs more of a
/// bank takes it whole.
pub const WANTED_MAX: usize = 64 << 10;
/// The definitions of one attach: a clock, a map, a type and the track itself for each track.
///
/// Without it many tiny ones
/// would take far more memory than their bytes. A map that replaces one is not counted again.
pub const DEFINITIONS_MAX: usize = 4 * TRACKS_MAX;
/// The most bytes of maps that take the place of another one, for each run of a feed.
///
/// 16 MiB is as much as all definitions of an attach may have by default. A map of a recording of hours has some KiB, so it
/// can change thousands of times. Only the last map between two clocks is held, but each change is work for whoever stores it.
pub const REPLACED_MAPS_MAX: Bytes<u32> = Fixed::new(16 << 20);
/// The least that [Limits::frame] may be: smaller frames would cost more than what they carry.
pub const FRAME_MIN: Bytes<u32> = Fixed::new(1 << 10);
/// The least that [Limits::block] may be: a block holds the head of its chunk and one item of common size.
pub const BLOCK_MIN: Bytes<u32> = Fixed::new(4 << 10);
/// The least that [Limits::unfinished] may be: the smallest block that [Limits::block] can be set to.
pub const UNFINISHED_MIN: Bytes<u32> = Fixed::new(4 << 10);
/// The least that [Limits::unpacked] may be: a small block can hold many equal items.
pub const UNPACKED_MIN: Bytes<u32> = Fixed::new(64 << 10);
/// The reason a side gives when a track fails or an attach is refused, in bytes: a sentence or two.
pub const REASON_MAX: usize = 300;

/// The bundles that define the types of one list, such as that of a module's outputs.
pub const BUNDLES_MAX: usize = 64;
/// The bytes of all these bundles together.
pub const BUNDLES_BYTES_MAX: usize = 256 << 10;

/// The most one side takes, told to the other at the attach.
///
/// Neither side takes an attach whose limits are below [FRAME_MIN], [BLOCK_MIN], [UNFINISHED_MIN] or [UNPACKED_MIN].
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
    /// Tracks defined. 0 for a side that wants nothing back.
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
