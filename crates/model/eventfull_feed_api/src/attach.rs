//! What a feed carries and where it goes on.

use eventfull_time::Tick;
use exact_units::Fixed;
use exact_units::prefix::Milli;
use exact_units::units::Second;
use shrink_wrap::prelude::*;
use ww_tape::{ItemNum, TrackNum};

use crate::limits::Limits;

/// A run's id: `eventfull_core`'s `RunId`, which needs `std` as this crate does not.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct RunId {
    /// The hash of its record.
    pub record: [u8; 16],
    /// What tells two runs of one record apart.
    pub nonce: u64,
}

/// Starts a feed or goes on with one.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Attach<'i> {
    /// Which attach to this program it is, over all its feeds: the caller counts, one higher at each. A new feed goes on
    /// with the next number, so a late [Taken] of the feed before never passes for its own.
    pub number: u32,
    /// The tracks that go in, each number once. At most [TRACKS_MAX](crate::TRACKS_MAX).
    pub inputs: RefVec<'i, Input>,
    /// The run that everything coming out belongs to. The caller names it, so a module needs no source of ids.
    pub output: RunId,
    /// Where each track of [output](Self::output) goes on. A track not named starts at item 0; all do at the first attach.
    pub go_on: RefVec<'i, Next>,
    /// The most the caller takes of what comes out.
    pub limits: Limits,
    /// How long a live item of the output may wait for others before it goes out.
    pub delay_max: Fixed<Second, Milli, u32>,
}

/// A track that goes in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Input {
    /// Its number in this feed, the same at every attach.
    pub track: TrackNum,
    /// The run it belongs to. Another run than at the attach before starts from [first_item](Self::first_item).
    pub run: RunId,
    /// Its first item in the feed, for a side that holds nothing of it yet.
    pub first_item: ItemNum,
    /// A module made the items, so a copy of them is a module's run too.
    pub by_module: bool,
}

/// Where a track of a run goes on.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Next {
    /// Its number in this feed.
    pub track: TrackNum,
    /// The item after the last one that arrived.
    pub item: ItemNum,
    /// Where a bank of digital signals goes on: every change before this tick arrived. None where nothing did yet, and for
    /// any other track.
    pub known_to: Option<Tick>,
}

/// Where a side goes on with a track of a run it names.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Position {
    /// Its number in this feed.
    pub track: TrackNum,
    /// The run whose items arrived.
    pub run: RunId,
    /// The item after the last one that arrived.
    pub next_item: ItemNum,
    /// Where a bank of digital signals goes on: every change before this tick arrived. None where nothing did yet, and for
    /// any other track.
    pub known_to: Option<Tick>,
}

/// The signals that a side takes of a bank.
///
/// The track stays as it is defined, and its signals keep their numbers: the levels of those left out are unknown in every
/// block.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Wanted<'i> {
    /// The track, a bank that goes in.
    pub track: TrackNum,
    /// The numbers of the signals, ascending, one at least.
    pub signals: RefVec<'i, u32>,
}

/// How many frames of the other side a program has taken in one attach.
///
/// Frames that only reached a buffer of the link do not count. The last frame counts too: a direction is done when the
/// other side has taken its [Finish](crate::Frame::Finish).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct Taken {
    /// The [number](Attach::number) of the attach. A count of another attach is dropped.
    pub attach: u32,
    /// How many since that attach. It never goes down, and a count above what was sent breaks the feed.
    pub frames: u64,
}

/// The answer to an [Attach].
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Attached<'i> {
    /// What the module holds of the inputs. A track not named, or named with another run, starts at its
    /// [first_item](Input::first_item).
    pub go_on: RefVec<'i, Position>,
    /// The most the module takes of what goes in.
    pub limits: Limits,
    /// The signals it takes of some banks. A bank not named comes whole. At most [WANTED_MAX](crate::WANTED_MAX) signals
    /// in all.
    pub wanted: RefVec<'i, Wanted<'i>>,
}
