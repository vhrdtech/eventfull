//! User items and actors (R2): what a person or an agent puts on the timeline, placed so it resolves without the runs
//! it points at (R3).
//!
//! User items, manual clock map segments and pins change by [Call](crate::Call)s on the project track, each entry
//! with its inverse.

use shrink_wrap::prelude::*;

use crate::entry::EntryRef;
use crate::ids::{BlobRef, ClockRef, ItemRef, RunId, TrackId};
use eventfull_time::{ClockKey, Tick, TickSpan};
use ww_tape::TypedItem;
#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

/// Who acts: a person, an agent or a tool, by a stable hash of its name ([ActorDef]).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ActorId(pub u64);

/// An actor's name and kind, as [DefineActor](crate::Call::DefineActor) puts it on the project track.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ActorDef<'i> {
    pub id: ActorId,
    /// At most [ACTOR_NAME_BYTES_MAX] bytes.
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

/// Anchors one user item may have ([UserItem::anchors]).
pub const ANCHORS_MAX: usize = 64;
/// Items one [PutItems](crate::PutItems) may hold.
pub const PUT_ITEMS_MAX: usize = 4096;
/// Edits one [EditItems](crate::EditItems) may hold.
pub const EDIT_ITEMS_MAX: usize = 4096;
/// Bytes of a comment's text ([Comment::text]).
pub const TEXT_BYTES_MAX: usize = 16 * 1024;
/// Tags of one comment ([Comment::tags]).
pub const TAGS_MAX: usize = 16;
/// Bytes of one tag of a comment.
pub const TAG_BYTES_MAX: usize = 48;
/// Bytes of an actor's name ([ActorDef::name]).
pub const ACTOR_NAME_BYTES_MAX: usize = 128;
/// Sources one clip may play ([Clip::sources]).
pub const CLIP_SOURCES_MAX: usize = 16;
/// Effects one clip may hold ([Clip::effects]): an effect over each word of a long recording fits.
pub const CLIP_EFFECTS_MAX: usize = 4096;
/// Bytes of a clip's name ([Clip::name]).
pub const CLIP_NAME_BYTES_MAX: usize = 256;
/// The path [type_ref](crate::type_ref) names [Clip] by: the payload of a clip, the item type of an edit track.
pub const CLIP_PATH: &str = "Clip";

/// A user item: authoritative, apart from derived tracks, surviving any rerun.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct UserItem<'i> {
    /// The entry that created it.
    pub id: EntryRef,
    /// Where it sits and what it is about: none for an item about the whole project, at most [ANCHORS_MAX].
    pub anchors: RefVec<'i, Anchor<'i>>,
    /// The item it belongs to: a reply's thread root, a drawing's comment. A parent has no parent of its own.
    pub parent: Option<EntryRef>,
    /// A [Marker], a [Label], a [Comment] or an application's own type.
    pub payload: TypedItem<'i>,
    /// The derived item this one was copied from for editing (Q5); the derived track stays as written.
    pub based_on: Option<ItemRef>,
    /// The bytes kept for it beside the items, a comment's pictures, at most [ATTACHMENTS_MAX](crate::ATTACHMENTS_MAX):
    /// they stay while it is there or an undo can bring it back. What each is for is the payload's to say.
    #[default = Default::default()]
    #[since = "w4.17"]
    pub attachments: RefVec<'i, BlobRef>,
}

/// Where a user item sits and what it points at (MRK-7, R3).
///
/// Always on the clock of the thing pointed at, never on a view's reference clock, so a better clock map moves the
/// item with its data. It still resolves by clock and place when the items it names are gone, and the view marks it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Anchor<'i> {
    pub clock: ClockKey,
    pub place: Place,
    pub on: On<'i>,
    /// A run that defines `clock`: the clock is the one it defines. None for a clock that no run defines, and in what
    /// older builds saved ([ClockRef]).
    #[default = None]
    #[since = "w4.18"]
    pub run: Option<RunId>,
}

/// What an [Anchor] points at.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum On<'i> {
    /// A time alone, on every track.
    Time,
    /// A stretch of one track.
    Track(TrackId),
    /// `count` stored items of one track from `first`, while their run exists; gc does not keep a run for them.
    Items {
        first: ItemRef,
        count: u64,
        /// A field of those items, by its path in their type (`header.len`); empty for the whole item.
        field: &'i str,
    },
    /// Another user item: a marker, a drawing.
    User(EntryRef),
}

#[cfg(feature = "std")]
impl AnchorOwned {
    /// The clock `place` counts.
    pub fn clock_ref(&self) -> ClockRef {
        ClockRef { key: self.clock, run: self.run }
    }
}

#[cfg(feature = "std")]
impl OnOwned {
    /// The track pointed at; none for a time alone or a user item.
    pub fn track(&self) -> Option<TrackId> {
        match self {
            Self::Track(t) => Some(*t),
            Self::Items { first, .. } => Some(first.track),
            _ => None,
        }
    }

    /// The first item pointed at; none but for [OnOwned::Items].
    pub fn item(&self) -> Option<ItemRef> {
        match self {
            Self::Items { first, .. } => Some(*first),
            _ => None,
        }
    }
}

#[cfg(feature = "std")]
impl UserItemOwned {
    /// The first anchor; none for an item about the whole project.
    pub fn anchor(&self) -> Option<&AnchorOwned> {
        self.anchors.first()
    }

    /// The [Comment] this item holds; none for another payload. A comment that does not decode is an error, and one
    /// the [ProjectModel](crate::ProjectModel) refuses to put.
    pub fn comment(&self) -> Option<Result<CommentOwned, ShrinkWrapError>> {
        is_comment(&self.payload.ty).then(|| CommentOwned::from_ww_bytes_owned(&self.payload.value))
    }

    /// The [Clip] this item holds; none for another payload. A clip that does not decode is an error, and one the
    /// [ProjectModel](crate::ProjectModel) refuses to put.
    pub fn clip(&self) -> Option<Result<ClipOwned, ShrinkWrapError>> {
        is_clip(&self.payload.ty).then(|| ClipOwned::from_ww_bytes_owned(&self.payload.value))
    }
}

/// Whether a payload of type `ty` is eventfull's own [Clip].
#[cfg(feature = "std")]
pub fn is_clip(ty: &crate::TypeRefOwned) -> bool {
    ty.krate.crate_id == env!("CARGO_PKG_NAME") && ty.path == CLIP_PATH
}

/// Whether a payload of type `ty` is eventfull's own [Comment].
#[cfg(feature = "std")]
pub fn is_comment(ty: &crate::TypeRefOwned) -> bool {
    ty.krate.crate_id == env!("CARGO_PKG_NAME") && ty.path == "Comment"
}

/// A comment (MRK-5): a thread's root when it has no parent, else a reply to the root its parent names.
///
/// A thread's state is the newest `state` set among its root and replies, in project-track order; its author is the
/// actor of the entry that created the root.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Comment<'i> {
    /// Plain text: `#tag`, `@name` and `[n]` (the thread's anchor n) are recognised; at most [TEXT_BYTES_MAX] bytes.
    pub text: &'i str,
    /// A root's tags, empty on a reply: at most [TAGS_MAX], each at most [TAG_BYTES_MAX] bytes.
    pub tags: RefVec<'i, &'i str>,
    /// A change of the thread's state made with this comment; none for a plain comment.
    pub state: Option<ThreadState>,
}

/// A thread's state, as a comment changes it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum ThreadState {
    Resolved,
    Reopened,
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
    /// Line width in points; 0 fills a closed shape, except a lasso: a view may draw its outline only.
    pub width: u8,
    /// On a [row](DrawOn::Row) of a series lane: the values its y runs between, so the drawing stays on its values
    /// when the lane's value range changes (TL-207). None: y runs down the row.
    #[default = None]
    #[since = "w4.5"]
    pub values: Option<ValueSpan>,
}

/// The values a drawing's y runs between on a series lane: from `top` at y 0 to `bottom` at [Point::ONE].
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy))]
pub struct ValueSpan {
    pub top: f64,
    pub bottom: f64,
}

// compared by bits, so a span equals itself even when a value is NaN
impl PartialEq for ValueSpan {
    fn eq(&self, other: &Self) -> bool {
        self.top.to_bits() == other.top.to_bits() && self.bottom.to_bits() == other.bottom.to_bits()
    }
}

impl Eq for ValueSpan {}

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
    /// A closed outline through its points: a lasso.
    #[since = "w4.5"]
    Lasso(RefVec<'i, Point>),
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

/// A clip of an edit (TL-163): ranges of sources, each played over the span of one of its item's anchors.
///
/// Each anchor of a clip's item is a span of an edit track ([On::Track]), on the edit's clock. A clip on several
/// tracks is one item: video and sound of one source linked, moved and deleted together. Each source plays its range
/// over its anchor's span, its start at the span's start and its end at the span's end; a range longer or shorter than
/// the span plays faster or slower. The item's entry gives its author; its parent, a group it belongs to.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Clip<'i> {
    /// Shown on the clip; empty shows its first source's track. At most [CLIP_NAME_BYTES_MAX] bytes.
    pub name: &'i str,
    pub colour: Option<Colour>,
    /// What it plays, at least one and at most [CLIP_SOURCES_MAX]; an anchor may play several, layered first on top.
    pub sources: RefVec<'i, ClipSource>,
    /// What changes its pictures or sound, in order: an application's own types. At most [CLIP_EFFECTS_MAX].
    pub effects: RefVec<'i, TypedItem<'i>>,
}

/// A range of a source track a [Clip] plays over one of its item's anchors.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct ClipSource {
    /// The anchor it plays over: its index among the item's anchors.
    pub anchor: u16,
    /// The track it plays: a picture or packet track, a sound or a series track.
    pub track: TrackId,
    /// The track's clock, which `range` counts.
    pub clock: ClockKey,
    /// The ticks played: the first at the anchor span's start, the end at its end. Never an instant.
    pub range: TickSpan,
    /// The run whose definition of `clock` is meant, as [Anchor::run].
    #[default = None]
    #[since = "w4.18"]
    pub run: Option<RunId>,
}

impl ClipSource {
    /// The clock `range` counts.
    pub fn clock_ref(&self) -> ClockRef {
        ClockRef { key: self.clock, run: self.run }
    }
}
