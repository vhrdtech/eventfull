//! What can be checked of one message by itself: lengths, counts, numbers named once.
//!
//! What needs to know what came before is checked by the receiver in `eventfull_feed`.

use std::collections::BTreeSet;
use std::fmt;

use exact_units::Bytes;
use ww_tape::TrackNum;

use crate::attach::{AttachOwned, AttachedOwned, WantedOwned};
use crate::frame::{BlockPartOwned, DefinePartOwned, EndOwned, FrameOwned, Gap, GapCause, HowOwned};
use crate::limits::{BLOCK_MIN, FRAME_MIN, Limits, REASON_MAX, TRACKS_MAX, UNFINISHED_MIN, UNPACKED_MIN, WANTED_MAX};

/// What a message says that it may not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bad {
    /// Something is larger than it may be.
    TooLarge {
        /// What.
        part: Part,
        /// How large.
        len: u64,
        /// How large it may be.
        at_most: u64,
    },
    /// Something is smaller than it may be.
    TooSmall {
        /// What.
        part: Part,
        /// How large.
        len: u64,
        /// How large it is at least.
        at_least: u64,
    },
    /// Something that is never empty is.
    Empty(Part),
    /// It is of a kind that this version of the contract does not know.
    Unknown(Part),
    /// The bytes go past the length the frame says.
    PastEnd(Part),
    /// A track is named twice.
    Twice(TrackNum),
    /// Item numbers go past the last number.
    ItemsOverflow(TrackNum),
    /// The signals wanted of a bank do not ascend, or one is named twice.
    SignalOrder {
        /// The bank.
        track: TrackNum,
        /// The signal that is not above the one before it.
        signal: u32,
    },
}

/// A part of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    /// The bytes of a frame.
    Frame,
    /// A block.
    Block,
    /// A definition.
    Definition,
    /// The items of a gap.
    Gap,
    /// The end of a track.
    End,
    /// The reason of a failure.
    Reason,
    /// The tracks of an attach, or of its answer.
    Tracks,
    /// The columns of a block, unpacked.
    Unpacked,
    /// The blocks and definitions that have begun and are not whole yet.
    Unfinished,
    /// The signals wanted of banks.
    Wanted,
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Frame => "frame",
            Self::Block => "block",
            Self::Definition => "definition",
            Self::Gap => "gap",
            Self::End => "end",
            Self::Reason => "reason",
            Self::Tracks => "tracks",
            Self::Unpacked => "unpacked columns",
            Self::Unfinished => "unfinished blocks and definitions",
            Self::Wanted => "signals wanted",
        })
    }
}

impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { part, len, at_most } => write!(f, "{part}: {len}, at most {at_most}"),
            Self::TooSmall { part, len, at_least } => write!(f, "{part}: {len}, at least {at_least}"),
            Self::Empty(part) => write!(f, "{part}: empty"),
            Self::Unknown(part) => write!(f, "{part}: of an unknown kind"),
            Self::PastEnd(part) => write!(f, "{part}: bytes past its length"),
            Self::Twice(track) => write!(f, "track {} named twice", track.get()),
            Self::ItemsOverflow(track) => write!(f, "track {}: item numbers past the last one", track.get()),
            Self::SignalOrder { track, signal } => write!(f, "track {}: signal {signal} wanted out of order or twice", track.get()),
        }
    }
}

impl std::error::Error for Bad {}

impl Limits {
    /// Checks that blocks and frames of a useful size fit. [Limits::tracks] may be 0.
    pub fn check(&self) -> Result<(), Bad> {
        let floors = [
            (Part::Frame, self.frame, FRAME_MIN),
            (Part::Block, self.block, BLOCK_MIN),
            (Part::Unfinished, self.unfinished, UNFINISHED_MIN),
            (Part::Unpacked, self.unpacked, UNPACKED_MIN),
        ];
        for (part, len, at_least) in floors {
            if len < at_least {
                return Err(Bad::TooSmall { part, len: len.get().into(), at_least: at_least.get().into() });
            }
        }
        Ok(())
    }
}

impl FrameOwned {
    /// Checks the frame by itself against the limits of the side it came to: its bytes, the length it says, the reason.
    /// Nothing is copied. Whether a gap has to count items depends on its track, so that is not checked here.
    pub fn check(&self, limits: &Limits) -> Result<(), Bad> {
        match self {
            Self::Define(DefinePartOwned { at, len, bytes }) => {
                part(Part::Definition, bytes.len(), (*at, *len), (limits.frame, limits.definition))
            }
            Self::Block(BlockPartOwned { track: _, first_item: _, at, len, bytes }) => {
                part(Part::Block, bytes.len(), (*at, *len), (limits.frame, limits.block))
            }
            Self::Gap(Gap { track, first_item, items, cause }) => {
                if (*cause == GapCause::NotRecorded) && *items != 0 {
                    return Err(Bad::TooLarge { part: Part::Gap, len: *items, at_most: 0 });
                }
                if matches!(cause, GapCause::Unknown(_)) {
                    return Err(Bad::Unknown(Part::Gap));
                }
                let next = first_item.checked_add(*items).ok_or(Bad::ItemsOverflow(*track))?;
                // a live source goes on after a loss, so a number must be left for its next item
                let goes_on = matches!(cause, GapCause::SourceLost | GapCause::SourceLostUncounted);
                if goes_on && next.get() == u64::MAX {
                    Err(Bad::ItemsOverflow(*track))
                } else {
                    Ok(())
                }
            }
            Self::Mark(_) | Self::Late(_) | Self::Finish => Ok(()),
            Self::End(EndOwned { how, .. }) => match how {
                HowOwned::Failed(why) => at_most(Part::Reason, why.len(), REASON_MAX),
                HowOwned::Finished | HowOwned::Cancelled => Ok(()),
                HowOwned::Unknown(_) => Err(Bad::Unknown(Part::End)),
            },
            Self::Unknown(_) => Err(Bad::Unknown(Part::Frame)),
        }
    }
}

impl AttachOwned {
    /// Checks the request by itself: its limits, the number of its tracks, and each named once.
    pub fn check(&self) -> Result<(), Bad> {
        self.limits.check()?;
        tracks(self.inputs.iter().map(|i| i.track))?;
        tracks(self.go_on.iter().map(|n| n.track))
    }
}

impl AttachedOwned {
    /// Checks the answer by itself: its limits, the number of its tracks, and each named once.
    pub fn check(&self) -> Result<(), Bad> {
        self.limits.check()?;
        tracks(self.go_on.iter().map(|p| p.track))?;
        wanted(&self.wanted)
    }
}

/// The signals `wanted`: each track once, its signals ascending, at most [WANTED_MAX] in all.
fn wanted(wanted: &[WantedOwned]) -> Result<(), Bad> {
    tracks(wanted.iter().map(|w| w.track))?;
    let all = wanted.iter().map(|w| w.signals.len()).fold(0, usize::saturating_add);
    at_most(Part::Wanted, all, WANTED_MAX)?;
    for WantedOwned { track, signals } in wanted {
        if signals.is_empty() {
            return Err(Bad::Empty(Part::Wanted));
        }
        if let Some((_, signal)) = signals.iter().zip(signals.iter().skip(1)).find(|(before, signal)| before >= signal) {
            return Err(Bad::SignalOrder { track: *track, signal: *signal });
        }
    }
    Ok(())
}

/// The tracks `numbers`, at most [TRACKS_MAX], each there once.
fn tracks(numbers: impl ExactSizeIterator<Item = TrackNum>) -> Result<(), Bad> {
    at_most(Part::Tracks, numbers.len(), TRACKS_MAX)?;
    let mut seen = BTreeSet::new();
    for number in numbers {
        if !seen.insert(number) {
            return Err(Bad::Twice(number));
        }
    }
    Ok(())
}

/// A part of `bytes` bytes that goes to `at` of `len`, within `frame` and `whole`.
fn part(what: Part, bytes: usize, (at, len): (Bytes<u32>, Bytes<u32>), (frame, whole): (Bytes<u32>, Bytes<u32>)) -> Result<(), Bad> {
    let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
    let (at, len) = (u64::from(at.get()), u64::from(len.get()));
    let (frame, whole) = (u64::from(frame.get()), u64::from(whole.get()));
    if bytes == 0 {
        return Err(Bad::Empty(Part::Frame));
    }
    if bytes > frame {
        return Err(Bad::TooLarge { part: Part::Frame, len: bytes, at_most: frame });
    }
    if len > whole {
        return Err(Bad::TooLarge { part: what, len, at_most: whole });
    }
    if at.checked_add(bytes).is_none_or(|end| end > len) {
        return Err(Bad::PastEnd(what));
    }
    Ok(())
}

fn at_most(part: Part, len: usize, at_most: usize) -> Result<(), Bad> {
    if len <= at_most {
        return Ok(());
    }
    let wide = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
    Err(Bad::TooLarge { part, len: wide(len), at_most: wide(at_most) })
}
