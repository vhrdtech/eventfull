//! What of a track's late items a view leaves out, in words (TL-388).
//!
//! An item that comes later than its run's reorder window lies in a backfill run, and every view reads it in its place in
//! time. A view that shows without some of them says so: [LateLeft].

use core::fmt;

use eventfull_store::{JoinedReads, Late, Missing};

use crate::digits::Grouped;
use crate::holes::missing_text;

/// Late items of a track that are not among those shown, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LateLeft {
    /// More than are held sorted: none of these are shown.
    TooMany(u64),
    /// The backfill run that holds them gives nothing: how many they are is not known.
    Missing(Missing),
    /// They lie in chunks that do not read.
    Unreadable(u64),
    /// They are still being read, those on another PC with them.
    Unread(u64),
}

impl LateLeft {
    /// What `late` leaves out, the most pressing reason alone; None where every late item is shown.
    pub fn of(late: &Late) -> Option<Self> {
        if let Some(n) = late.too_many() {
            return Some(Self::TooMany(n));
        }
        // bytes on their way are not lost
        match late.missing() {
            Some((_, why)) if !matches!(why, Missing::Away(_)) => return Some(Self::Missing(why)),
            _ => {}
        }
        if late.unreadable() > 0 {
            return Some(Self::Unreadable(late.unreadable()));
        }
        if late.unread() > 0 {
            return Some(Self::Unread(late.unread()));
        }
        late.missing().map(|(_, why)| Self::Missing(why))
    }

    /// What `reads` leaves out.
    pub fn of_reads(reads: &JoinedReads<'_>) -> Option<Self> {
        reads.late().and_then(|l| Self::of(l))
    }

    /// Whether a later read may bring them: nothing is lost.
    pub fn is_passing(self) -> bool {
        matches!(self, Self::Unread(_) | Self::Missing(Missing::Away(_)))
    }
}

impl fmt::Display for LateLeft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany(1) => f.write_str("no room to sort 1 late item here; a straightened copy of the run shows it"),
            Self::TooMany(n) => {
                write!(f, "{} late items are too many to sort here; a straightened copy of the run shows them", Grouped(*n))
            }
            Self::Missing(why) => write!(f, "late items are not shown: their backfill run {}", missing_text(*why)),
            Self::Unreadable(1) => f.write_str("1 late item does not read"),
            Self::Unreadable(n) => write!(f, "{} late items do not read", Grouped(*n)),
            Self::Unread(1) => f.write_str("1 late item is still being read"),
            Self::Unread(n) => write!(f, "{} late items are still being read", Grouped(*n)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each reason says how many, and too many says what shows them.
    #[test]
    fn what_is_left_out_says_how_many_and_why() {
        let said = |l: LateLeft| l.to_string();
        assert!(said(LateLeft::TooMany(5_000_000)).starts_with("5\u{2009}000\u{2009}000 late items are too many"));
        assert!(said(LateLeft::TooMany(5_000_000)).contains("straightened copy"));
        assert_eq!(said(LateLeft::Unreadable(1)), "1 late item does not read");
        assert_eq!(said(LateLeft::Missing(Missing::Gone)), "late items are not shown: their backfill run is gone");
        assert!(LateLeft::Unread(3).is_passing());
        assert!(!LateLeft::TooMany(3).is_passing());
    }
}
