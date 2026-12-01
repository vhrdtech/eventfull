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
    /// A flag at a point: drawn as a pennant, found by a jump.
    Flag,
}

/// A grade a person or an agent gives an item or a span: positive is right, negative wrong, 0 unsure.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Grade<'i> {
    pub score: i8,
    /// Why, in a few words; empty for none.
    pub note: &'i str,
}

/// A drawing on a row or a picture: one stroke or shape, in the unit square of its surface.
///
/// On a [row](DrawOn::Row), x runs across the anchor's span and y down the row, so a move or a resize of the anchor
/// moves or stretches the drawing with it. On a [picture](DrawOn::Picture), x and y are the frame's own, from its top
/// left corner, and the anchor says when the frame shows.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Drawing<'i> {
    pub on: DrawOn,
    pub shape: Shape<'i>,
    pub colour: Option<Colour>,
    /// Line width in points; 0 fills a closed shape.
    pub width: u8,
}

/// What a drawing's points are fractions of.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum DrawOn {
    /// The anchor's span along, the row's height across.
    Row,
    /// The frame of the anchor's picture track: a blur box is a rectangle on one.
    Picture,
}

/// A stroke or a shape.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum Shape<'i> {
    /// A free line through its points.
    Stroke(RefVec<'i, Point>),
    /// A rectangle between two corners.
    Rect { a: Point, b: Point },
    /// An ellipse in the rectangle between two corners.
    Ellipse { a: Point, b: Point },
    /// An arrow from a point to a point.
    Arrow { from: Point, to: Point },
}

/// A point of a drawing: fractions of its surface, 0 at the start or top, [Point::ONE] at the end or bottom.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Point {
    pub x: u16,
    pub y: u16,
}

impl Point {
    /// The far edge of a surface.
    pub const ONE: u16 = u16::MAX;

    /// The point at fractions `x` and `y` of a surface, each held to 0..=1.
    pub fn at(x: f64, y: f64) -> Self {
        // held to 0..=1 first, so the cast neither wraps nor saturates
        let unit = |v: f64| (v.clamp(0.0, 1.0) * f64::from(Self::ONE) + 0.5) as u16;
        Self { x: unit(x), y: unit(y) }
    }

    /// The point's fractions of its surface.
    pub fn fractions(&self) -> (f64, f64) {
        (f64::from(self.x) / f64::from(Self::ONE), f64::from(self.y) / f64::from(Self::ONE))
    }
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
