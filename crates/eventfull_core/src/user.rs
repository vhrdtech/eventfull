//! The user log (R2): user items, manual clock map segments and pins, as operations with their inverses.
//!
//! Each actor session writes its own log; the store merges all logs in `(lamport, actor, session, seq)` order. The
//! log is portable: it names results only through anchors, which resolve without them (R3), and pins.

use shrink_wrap::prelude::*;

use crate::ids::{ItemRef, ResultId, TrackId};
use eventfull_time::{ClockKey, MapSegment, Tick, TickSpan};
use ww_tape::TypedItem;
#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

/// Who acts: a person, an agent or a tool, by a stable hash of its name ([ActorDef]).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ActorId(pub u64);

/// An actor's name, written once at the head of each of its session logs.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ActorDef<'i> {
    pub id: ActorId,
    pub name: &'i str,
    pub kind: ActorKind,
}

/// What kind of actor.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ActorKind {
    Person,
    Agent,
    Tool,
}

/// One op of one actor session, also the id of the user item it creates.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct OpId {
    pub actor: ActorId,
    /// The actor's session, unique per actor (random 64 bits).
    pub session: u64,
    /// 0 and up within the session.
    pub seq: u64,
}

/// One change to the user state.
///
/// `inverse` is computed when the op is applied and stored with it, so undo works after a reload: applying it in
/// order undoes the op. Undo appends an op; nothing is erased.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Op<'i> {
    pub id: OpId,
    /// Lamport clock: above every op the session has seen.
    pub lamport: u64,
    /// Nanoseconds since the Unix epoch on the writing machine, for people; order goes by `lamport`.
    pub wall: Tick,
    pub kind: OpKind<'i>,
    pub inverse: RefVec<'i, Change<'i>>,
}

/// What an op does.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum OpKind<'i> {
    /// Changes applied together.
    Apply { changes: RefVec<'i, Change<'i>> },
    /// Undo an op of the same session: applies that op's inverse.
    Undo { op: OpId },
    /// Revert another actor's op (Q19): applies that op's inverse, as an edit of this actor.
    Revert { op: OpId },
}

/// One change to the user state, the unit an op and its inverse are made of.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum Change<'i> {
    /// A user item, new or replacing the one with its id.
    PutItem(UserItem<'i>),
    DeleteItem {
        id: OpId,
    },
    /// A manual map segment from `from` to `to` (TRK-15), overriding an estimated map over its range (R5).
    PutMapSegment {
        from: ClockKey,
        to: ClockKey,
        segment: MapSegment,
    },
    /// Drop the manual segment of `from` to `to` that starts at `a0`.
    DropMapSegment {
        from: ClockKey,
        to: ClockKey,
        a0: Tick,
    },
    /// A person pins a result as current for a track identity over a range, over the store's pointer.
    Pin {
        track: TrackId,
        result: ResultId,
        span: Option<TickSpan>,
    },
    Unpin {
        track: TrackId,
        result: ResultId,
    },
}

/// A user item: authoritative, apart from derived tracks, surviving any rerun.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct UserItem<'i> {
    /// The op that created it.
    pub id: OpId,
    pub anchor: Anchor<'i>,
    /// A [Marker], a [Label] or an application's own type.
    pub payload: TypedItem<'i>,
    /// The derived item this one was copied from for editing (Q5); the derived track stays as written.
    pub based_on: Option<ItemRef>,
}

/// Where a user item sits (MRK-7, R3).
///
/// Always on the clock of the thing pointed at, never on a view's reference clock, so a better clock map moves the
/// item with its data. With a track and an exact item, it still resolves by clock and track when that item's result
/// is gone, and the view marks it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Anchor<'i> {
    pub clock: ClockKey,
    pub place: Place,
    /// The track the item is about; none for a mark on time alone.
    pub track: Option<TrackId>,
    /// The exact item, while its result exists; gc does not keep a result for it.
    pub item: Option<ItemRef>,
    /// A field of that item, by its path in the item's type (`header.len`); empty for the whole item.
    pub field: &'i str,
}

/// A tick or a span on the anchor's clock.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Place {
    At(Tick),
    Span(TickSpan),
}

/// A marker a person or agent sets.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Marker<'i> {
    pub name: &'i str,
    pub colour: Option<Colour>,
    pub note: &'i str,
    pub kind: MarkerKind,
}

/// What a marker is for.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum MarkerKind {
    /// A plain mark.
    Note,
    /// A place to come back to.
    Bookmark,
    /// Something wrong here.
    Issue,
}

/// A label on an item or a span: a class name, a tag.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Label<'i> {
    pub text: &'i str,
    pub colour: Option<Colour>,
}

/// sRGB with alpha, 8 bits each.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}
