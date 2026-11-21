//! Facts: what is said about a run after its record, as records of the store's fact track in its chains.
//!
//! A fact is written by the run's writer while one holds the run, else appended to the run's last piece after its last
//! close record. Facts are only appended, so their order in the chain (piece, then place in the piece) is fixed, and a
//! [FactRef] names one exactly. A copied run carries its facts.

use shrink_wrap::prelude::*;

use crate::ids::{RunId, TrackId};
use crate::user::ActorId;
use eventfull_time::{ClockSpan, Tick};

/// One fact about a run: who said it, when, and what.
///
/// `wall` is nanoseconds since the Unix epoch on the writing machine, 0 in deterministic mode; it is for people, and no
/// order is taken from it except among puts that don't name each other.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Fact<'i> {
    pub actor: ActorId,
    pub wall: Tick,
    pub what: FactKind<'i>,
}

/// What a [Fact] says.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum FactKind<'i> {
    /// The run is shown over these tracks.
    Put(Put<'i>),
    /// A put is taken back for some of its tracks.
    Withdraw(Withdraw<'i>),
    /// The producer stopped the run early, and why: written before the close record that ends its writing. The close
    /// reason says the same to ww_tape, which keeps no reason text.
    Abort { reason: &'i str },
    /// A writer ends its session on the run: written just before each close record of the run's last piece.
    Closed,
    /// A recovery ended a run whose writer had stopped without closing it: written before the close record the
    /// recovery appends.
    Recovered,
}

/// The fact "this run is shown over these tracks": over `range`, or over everything it holds when none.
///
/// A put goes over the puts named in `over`, the tops of its tracks when it was written: the layers of a track are
/// ordered by these references alone, newest on top. Two puts of one track neither of which reaches the other through
/// `over` are concurrent, and readers say so rather than pick one.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Put<'i> {
    /// The track identities shown, each once.
    pub tracks: RefVec<'i, TrackId>,
    /// The range shown, on a named clock; none for everything the run holds, which hides every older put of the tracks.
    pub range: Option<ClockSpan>,
    /// The puts this one goes over, each once.
    pub over: RefVec<'i, FactRef>,
}

/// A put taken back for `tracks`: those of its tracks the run is no longer shown over. Appended to the run that holds
/// the put, so that run's chain tells both.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Withdraw<'i> {
    pub put: FactRef,
    /// The put's tracks withdrawn, each once: all of them to take the put back whole.
    pub tracks: RefVec<'i, TrackId>,
}

/// One fact of a run: its place among the run's [Fact] items in chain order, from 0.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct FactRef {
    pub run: RunId,
    pub ordinal: u64,
}
