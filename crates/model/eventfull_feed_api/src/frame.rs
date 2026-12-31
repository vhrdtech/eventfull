//! What travels in a feed.

use eventfull_time::Tick;
use exact_units::Fixed;
use exact_units::prefix::One;
use exact_units::units::Byte;
use shrink_wrap::prelude::*;
use ww_tape::{ItemNum, TrackNum};

/// One message of a feed, either way.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum Frame<'i> {
    /// A part of a definition.
    Define(DefinePart<'i>),
    /// A part of a block.
    Block(BlockPart<'i>),
    /// Items that do not come.
    Gap(Gap),
    /// A track is complete up to a time.
    Mark(Mark),
    /// Items came too late for the track.
    Late(Late),
    /// A track has ended.
    End(End<'i>),
    /// Every track has ended, and no other is defined: nothing follows. The one who reads cannot know it otherwise, as
    /// a module says its tracks only when it defines them.
    Finish,
}

/// Bytes of a definition: one of ww_tape's `Describe` records, as a tape holds it.
///
/// Its parts follow each other with no part of another definition between them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct DefinePart<'i> {
    /// Where the bytes go: the length of the parts before, 0 in the first.
    pub at: Fixed<Byte, One, u32>,
    /// The length of the whole definition, the same in each part.
    pub len: Fixed<Byte, One, u32>,
    /// The bytes, never none.
    pub bytes: RefVec<'i, u8>,
}

/// Bytes of a block: an events or a series chunk, as a tape holds it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct BlockPart<'i> {
    /// The track.
    pub track: TrackNum,
    /// The block's first item, the same in each part: the item after the last one of the track that came or was named by
    /// a [Gap].
    pub first_item: ItemNum,
    /// Where the bytes go: the length of the parts before, 0 in the first.
    pub at: Fixed<Byte, One, u32>,
    /// The length of the whole block, the same in each part.
    pub len: Fixed<Byte, One, u32>,
    /// The bytes, never none.
    pub bytes: RefVec<'i, u8>,
}

/// Items of a track that do not come. The next item is the one after them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Gap {
    /// The track.
    pub track: TrackNum,
    /// The first of them.
    pub first_item: ItemNum,
    /// How many, 1 and up.
    pub items: u64,
    /// Why.
    pub cause: GapCause,
}

/// Why items do not come.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum GapCause {
    /// The reader was too slow for a feed in real time, which goes on at the newest item.
    FellBehind,
    /// The store dropped them from memory before they were read.
    MemoryLimit,
    /// They were deleted.
    Removed,
    /// Their block is damaged where it is kept.
    Damaged,
    /// Each alone is larger than a block that the other side takes.
    TooLarge,
    /// A live source lost them before anybody could keep them: they came faster than they were taken.
    SourceLost,
    /// A live source lost items and does not know how many. Each item of the gap stands for one such loss, of any size.
    SourceLostUncounted,
}

/// Every item of the track that starts before `until` has come or is named by a [Gap]. It never goes back.
///
/// A track without events says so with it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Mark {
    /// The track.
    pub track: TrackNum,
    /// The time, in ticks of the track's clock.
    pub until: Tick,
}

/// Items of a track that came after later ones were final. They have no number in its run and lie in the run's backfill
/// run, so they do not come in this feed and no [Gap] names them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Late {
    /// The track.
    pub track: TrackNum,
    /// How many there are by now. It never goes down within an attach.
    pub items: u64,
}

/// The end of a track: nothing of it follows in this attach.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct End<'i> {
    /// The track.
    pub track: TrackNum,
    /// The items it has had, so a receiver sees that none is missing.
    pub items: ItemNum,
    /// How it ended.
    pub how: How<'i>,
}

/// How a track ended.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum How<'i> {
    /// All of it came.
    Finished,
    /// It was stopped before its end.
    Cancelled,
    /// It could not go on, and why: a sentence for the person, at most [REASON_MAX](crate::REASON_MAX) bytes.
    Failed(&'i str),
}
