//! User items and actors (R2): what a person or an agent puts on the timeline, placed so it resolves without the runs
//! it points at (R3).
//!
//! User items, manual clock map segments and pins change by [Call](crate::Call)s on the project track, each entry
//! with its inverse.

use shrink_wrap::prelude::*;

use crate::entry::EntryRef;
use crate::ids::{ItemRef, TrackId};
use eventfull_time::{ClockKey, Tick, TickSpan};
use ww_tape::TypedItem;
#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

/// Who acts: a person, an agent or a tool, by a stable hash of its name ([ActorDef]).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ActorId(pub u64);

/// An actor's name and kind.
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

/// A user item: authoritative, apart from derived tracks, surviving any rerun.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct UserItem<'i> {
    /// The entry that created it.
    pub id: EntryRef,
    pub anchor: Anchor<'i>,
    /// A [Marker], a [Label] or an application's own type.
    pub payload: TypedItem<'i>,
    /// The derived item this one was copied from for editing (Q5); the derived track stays as written.
    pub based_on: Option<ItemRef>,
}

/// Where a user item sits (MRK-7, R3).
///
/// Always on the clock of the thing pointed at, never on a view's reference clock, so a better clock map moves the
/// item with its data. With a track and an exact item, it still resolves by clock and track when that item's run
/// is gone, and the view marks it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Anchor<'i> {
    pub clock: ClockKey,
    pub place: Place,
    /// The track the item is about; none for a mark on time alone.
    pub track: Option<TrackId>,
    /// The exact item, while its run exists; gc does not keep a run for it.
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
