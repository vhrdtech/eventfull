//! Edits a person makes in a view, turned into `eventfull_core` project calls with their inverses: one entry each.
//!
//! Places are on the clock of the anchor, never on the view's reference clock: the widget converts a drag through
//! the clock maps before it makes an intent.

use core::fmt;

use eventfull_core::{
    Actor, AnchorOwned, CLIP_PATH, CallOwned, ClipOwned, CommentOwned, DeleteItem, DrawOn, DrawingOwned, EDIT_ITEMS_MAX, EditItemsOwned,
    EntryOwned, EntryRef, FactRef, GradeOwned, ItemEditOwned, ItemRef, LabelOwned, MarkerOwned, OnOwned, OpenId, Place, RunId, Tick,
    TickSpan, Ticks, TrackId, TypedItemOwned, UserItemOwned,
};
use shrink_wrap::prelude::{SerializeShrinkWrapOwned, ShrinkWrapError};

/// The version of a user item: the entry that last put it. A new item is at its own id; a move or a resize puts it
/// again, so that entry is its next version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemVersion(pub EntryRef);

impl ItemVersion {
    /// The version of `item` as the project first put it, before any move or resize.
    pub fn first(item: &UserItemOwned) -> Self {
        Self(item.id)
    }
}

/// An edit of user items.
///
/// An edit of an item carries the version the item was read at, and is refused when the item has moved on since
/// ([IntentError::Stale]) or is gone ([IntentError::Gone]): what a person saw is what the edit changes.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "one is made per edit a person or an agent makes")]
pub enum EditIntent {
    /// A new marker at the anchor's place.
    CreateMarker {
        /// Where it sits.
        anchor: AnchorOwned,
        /// Its name, colour, note and kind.
        marker: MarkerOwned,
    },
    /// A new label on the anchor's place or item.
    Label {
        /// What it labels.
        anchor: AnchorOwned,
        /// Its text.
        label: LabelOwned,
    },
    /// A new grade of the anchor's place or item.
    Grade {
        /// What it grades.
        anchor: AnchorOwned,
        /// Its score and note.
        grade: GradeOwned,
    },
    /// A new drawing: on a row, the anchor is a span the drawing's x runs across.
    Draw {
        /// Where it sits.
        anchor: AnchorOwned,
        /// Its shape.
        drawing: DrawingOwned,
    },
    /// A derived item copied into a user item to edit (Q5): the derived track stays as its producer wrote it.
    CopyDerived {
        /// Where the copy sits: the derived item's track and place, or where a drag took it.
        anchor: AnchorOwned,
        /// The copy's payload: the derived item's, or a marker or label standing for it.
        payload: TypedItemOwned,
        /// The derived item.
        based_on: ItemRef,
    },
    /// A new comment (MRK-5): a thread's root on `anchors`, or a reply to the root `parent` names.
    Post {
        /// What a root is about; empty for a reply.
        anchors: Vec<AnchorOwned>,
        /// The thread's root, for a reply.
        parent: Option<EntryRef>,
        /// Its text, tags and change of the thread's state.
        comment: CommentOwned,
    },
    /// `item` put again as `with`, the same item edited: a new name, note, colour, grade or shape, or another
    /// actor's version a person picks in a conflict.
    Replace {
        /// The version the item was read at.
        read_at: ItemVersion,
        /// The item as it is now.
        item: UserItemOwned,
        /// The item as it is to be; its id is `item`'s.
        with: UserItemOwned,
    },
    /// `item` moved to `to`, a place of the same kind and, for a span, the same length, on its first anchor's clock.
    /// It no longer sits on exact derived items, so an anchor on items becomes one on their track.
    Move {
        /// The version the item was read at.
        read_at: ItemVersion,
        /// The item as it is now.
        item: UserItemOwned,
        /// Where it goes.
        to: Place,
    },
    /// A span item given a new span on its first anchor's clock.
    Resize {
        /// The version the item was read at.
        read_at: ItemVersion,
        /// The item as it is now.
        item: UserItemOwned,
        /// Its new span.
        span: TickSpan,
    },
    /// A new clip (TL-163): one anchor per edit track it lies on, each a span of that track on the edit's clock.
    PlaceClip {
        /// Where it lies: a span of each track, linked picture and sound one item.
        anchors: Vec<AnchorOwned>,
        /// What it plays.
        clip: ClipOwned,
    },
    /// A clip moved along by `by` ticks of its anchors' clock, every anchor alike so linked tracks stay in sync; and
    /// one anchor onto another track.
    MoveClip {
        /// The version the clip was read at.
        read_at: ItemVersion,
        /// The clip as it is now.
        item: UserItemOwned,
        /// How far along: later for a positive count.
        by: Ticks,
        /// An anchor, by its index, put on another track.
        onto: Option<(usize, TrackId)>,
    },
    /// A user item deleted.
    Delete {
        /// The version the item was read at.
        read_at: ItemVersion,
        /// The item as it is now, kept in the inverse.
        item: UserItemOwned,
    },
    /// Several user items changed in one entry, in order, all or none: a split, a ripple delete, a paste (TL-164,
    /// TL-165). One undo takes them all back.
    Items {
        /// The changes, at most [EDIT_ITEMS_MAX].
        changes: Vec<ItemChange>,
    },
}

/// One change of an [EditIntent::Items].
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "one is made per item an edit changes")]
pub enum ItemChange {
    /// `item` put again as `with`, the same item edited.
    Replace {
        /// The version the item was read at.
        read_at: ItemVersion,
        /// The item as it is now.
        item: UserItemOwned,
        /// The item as it is to be; its id is `item`'s.
        with: UserItemOwned,
    },
    /// A user item deleted with its children.
    Delete {
        /// The version the item was read at.
        read_at: ItemVersion,
        /// The item as it is now, kept in the inverse.
        item: UserItemOwned,
    },
    /// A new item. Its id is a placeholder ([ItemChange::placeholder]) the entry swaps for the item id of the change's
    /// place ([EntryRef::item_id]); a parent naming a placeholder of the same intent follows it.
    New(UserItemOwned),
}

impl ItemChange {
    /// The `k`th placeholder id of a new item: an entry of a run's facts track, which never names a user item.
    pub fn placeholder(k: u64) -> EntryRef {
        EntryRef::Fact(FactRef { run: RunId { record: [0; 16], nonce: 0 }, ordinal: k })
    }

    /// The item it changes as read, and the version it was read at; none for a new item.
    pub fn read(&self) -> Option<(&UserItemOwned, ItemVersion)> {
        match self {
            Self::Replace { item, read_at, .. } | Self::Delete { item, read_at } => Some((item, *read_at)),
            Self::New(_) => None,
        }
    }
}

/// What the project's writer gives a new entry: where it goes, when, by whom and in which open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryStamp {
    /// The entry the call becomes, also the id of an item it creates.
    pub id: EntryRef,
    /// Wall time when the entry was made.
    pub wall: Tick,
    /// Who makes the edit.
    pub actor: Actor,
    /// The open of the project it is made in.
    pub open: OpenId,
}

/// Why an intent makes no call.
#[derive(Debug, Clone, PartialEq)]
pub enum IntentError {
    /// A move from a tick to a span or back; a span's length changes by [EditIntent::Resize].
    PlaceKind,
    /// A resize of an item placed at a tick.
    NotASpan,
    /// A move of a span to a span of another length; a length changes by [EditIntent::Resize].
    LengthChanged,
    /// A resize to an instant, an item at one tick is placed with [Place::At]; or a split that leaves a piece or a
    /// source's range an instant.
    Instant,
    /// The item was edited since it was read: its version is not the one the intent carries.
    Stale {
        /// The item's id.
        item: EntryRef,
        /// The version the intent was made at.
        read_at: ItemVersion,
        /// The version the item has now.
        now: ItemVersion,
    },
    /// The item is deleted, or was never there.
    Gone {
        /// The item's id.
        item: EntryRef,
    },
    /// A replace whose new item has another id.
    OtherItem,
    /// A drawing on a row anchored at a tick: its x runs across a span.
    RowNeedsSpan,
    /// A move or a resize of an item with no anchor: it sits nowhere.
    NoAnchor,
    /// The payload did not encode.
    Encode(ShrinkWrapError),
    /// A clip edit of an item that holds no clip.
    NotAClip,
    /// A clip that would lie over another clip of one of its tracks.
    Overlap {
        /// The clip it would lie over.
        with: EntryRef,
    },
    /// A move past the clock's first or last tick, or onto an anchor the clip lacks.
    OutOfRange,
    /// More changes than one entry makes ([EDIT_ITEMS_MAX]).
    TooMany,
    /// A clip whose anchors lie on several clocks: its tracks have no one time to split or close a gap at; or items
    /// copied from several clocks, which no one offset moves.
    Clocks,
    /// A trim that would play a source past what its track holds (TL-166).
    PastSource {
        /// The source's track.
        track: TrackId,
    },
    /// A paste with nothing copied (TL-167).
    NothingCopied,
}

impl fmt::Display for IntentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlaceKind => write!(f, "a move keeps a tick a tick and a span a span"),
            Self::NotASpan => write!(f, "only a span item resizes"),
            Self::LengthChanged => write!(f, "a move keeps a span's length"),
            Self::Instant => write!(f, "a span would become an instant"),
            Self::Stale { .. } => write!(f, "the item was edited since it was read"),
            Self::Gone { .. } => write!(f, "the item is gone"),
            Self::OtherItem => write!(f, "a replace keeps the item's id"),
            Self::RowNeedsSpan => write!(f, "a drawing on a row is anchored to a span"),
            Self::NoAnchor => write!(f, "the item has no anchor to move"),
            Self::Encode(e) => write!(f, "encoding the payload: {e}"),
            Self::NotAClip => write!(f, "the item is not a clip"),
            Self::Overlap { .. } => write!(f, "a clip may not lie over another clip of its track"),
            Self::OutOfRange => write!(f, "the move goes past the clock's range or names an anchor the clip lacks"),
            Self::TooMany => write!(f, "an edit changes at most {EDIT_ITEMS_MAX} items"),
            Self::Clocks => write!(f, "the items lie on several clocks"),
            Self::PastSource { .. } => write!(f, "the clip would play past what its source holds"),
            Self::NothingCopied => write!(f, "nothing is copied"),
        }
    }
}

impl core::error::Error for IntentError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Encode(e) => Some(e),
            _ => None,
        }
    }
}

impl EditIntent {
    /// The call this intent makes and the calls that undo it, a deleted item's children aside; a new item takes the id `id`. `now` tells the version
    /// an item has in the project now, none when it is gone; an edit of an item at another version is refused.
    pub fn call(&self, id: EntryRef, now: &dyn Fn(EntryRef) -> Option<ItemVersion>) -> Result<(CallOwned, Vec<CallOwned>), IntentError> {
        if let Self::Move { item, read_at, .. }
        | Self::MoveClip { item, read_at, .. }
        | Self::Resize { item, read_at, .. }
        | Self::Delete { item, read_at }
        | Self::Replace { item, read_at, .. } = self
        {
            check_version(item, *read_at, now)?;
        }
        if let Self::Items { changes } = self {
            for (item, read_at) in changes.iter().filter_map(ItemChange::read) {
                check_version(item, read_at, now)?;
            }
        }
        let created = |anchor: &AnchorOwned, payload: TypedItemOwned| {
            let item = UserItemOwned {
                id,
                anchors: vec![anchor.clone()],
                parent: None,
                payload,
                based_on: None,
                attachments: Vec::new(),
            };
            (CallOwned::PutItem(item), vec![CallOwned::DeleteItem(DeleteItem { id })])
        };
        Ok(match self {
            Self::CreateMarker { anchor, marker } => created(anchor, typed("Marker", marker)?),
            Self::Label { anchor, label } => created(anchor, typed("Label", label)?),
            Self::Grade { anchor, grade } => created(anchor, typed("Grade", grade)?),
            Self::Draw { anchor, drawing } => {
                if drawing.on == DrawOn::Row && !matches!(anchor.place, Place::Span(s) if !s.is_instant()) {
                    return Err(IntentError::RowNeedsSpan);
                }
                created(anchor, typed("Drawing", drawing)?)
            }
            Self::CopyDerived { anchor, payload, based_on } => {
                let item = UserItemOwned {
                    id,
                    anchors: vec![anchor.clone()],
                    parent: None,
                    payload: payload.clone(),
                    based_on: Some(*based_on),
                    attachments: Vec::new(),
                };
                (CallOwned::PutItem(item), vec![CallOwned::DeleteItem(DeleteItem { id })])
            }
            Self::Post { anchors, parent, comment } => {
                let item = UserItemOwned {
                    id,
                    anchors: anchors.clone(),
                    parent: *parent,
                    payload: typed("Comment", comment)?,
                    based_on: None,
                    attachments: Vec::new(),
                };
                (CallOwned::PutItem(item), vec![CallOwned::DeleteItem(DeleteItem { id })])
            }
            Self::Replace { item, with, .. } => {
                if with.id != item.id {
                    return Err(IntentError::OtherItem);
                }
                replaced(item, with.clone())
            }
            Self::Move { item, to, .. } => {
                let from = item.anchor().ok_or(IntentError::NoAnchor)?.place;
                let same_kind = matches!((from, to), (Place::At(_), Place::At(_)) | (Place::Span(_), Place::Span(_)));
                if !same_kind {
                    return Err(IntentError::PlaceKind);
                }
                if let (Place::Span(from), Place::Span(to)) = (from, to)
                    && from.len() != to.len()
                {
                    return Err(IntentError::LengthChanged);
                }
                let mut moved = item.clone();
                let anchor = moved.anchors.first_mut().ok_or(IntentError::NoAnchor)?;
                anchor.place = *to;
                if let OnOwned::Items { first, .. } = anchor.on {
                    anchor.on = OnOwned::Track(first.track);
                }
                replaced(item, moved)
            }
            Self::Resize { item, span, .. } => {
                if !matches!(item.anchor().ok_or(IntentError::NoAnchor)?.place, Place::Span(_)) {
                    return Err(IntentError::NotASpan);
                }
                if span.is_instant() {
                    return Err(IntentError::Instant);
                }
                let mut resized = item.clone();
                resized.anchors.first_mut().ok_or(IntentError::NoAnchor)?.place = Place::Span(*span);
                replaced(item, resized)
            }
            Self::PlaceClip { anchors, clip } => {
                let item = UserItemOwned {
                    id,
                    anchors: anchors.clone(),
                    parent: None,
                    payload: typed(CLIP_PATH, clip)?,
                    based_on: None,
                    attachments: Vec::new(),
                };
                (CallOwned::PutItem(item), vec![CallOwned::DeleteItem(DeleteItem { id })])
            }
            Self::MoveClip { item, by, onto, .. } => replaced(item, moved_clip(item, *by, *onto)?),
            Self::Delete { item, .. } => (CallOwned::DeleteItem(DeleteItem { id: item.id }), vec![CallOwned::PutItem(item.clone())]),
            Self::Items { changes } => edited(id, changes)?,
        })
    }

    /// The entry of this intent, stamped by `stamp`; `now` as in [EditIntent::call].
    pub fn into_entry(&self, stamp: EntryStamp, now: &dyn Fn(EntryRef) -> Option<ItemVersion>) -> Result<EntryOwned, IntentError> {
        let (call, inverse) = self.call(stamp.id, now)?;
        Ok(EntryOwned {
            wall: stamp.wall,
            actor: stamp.actor,
            open: stamp.open,
            call,
            inverse,
            place: None,
            clocks: Vec::new(),
        })
    }
}

/// Clip `item` with every anchor `by` later, and anchor `onto`'s index on its track.
pub(crate) fn moved_clip(item: &UserItemOwned, by: Ticks, onto: Option<(usize, TrackId)>) -> Result<UserItemOwned, IntentError> {
    if item.clip().is_none() {
        return Err(IntentError::NotAClip);
    }
    let mut moved = item.clone();
    for a in &mut moved.anchors {
        let Place::Span(s) = a.place else {
            return Err(IntentError::NotAClip);
        };
        let start = s.start().checked_add(by).ok_or(IntentError::OutOfRange)?;
        let end = s.end().checked_add(by).ok_or(IntentError::OutOfRange)?;
        a.place = Place::Span(TickSpan::new(start, end).ok_or(IntentError::OutOfRange)?);
    }
    if let Some((index, track)) = onto {
        moved.anchors.get_mut(index).ok_or(IntentError::OutOfRange)?.on = OnOwned::Track(track);
    }
    Ok(moved)
}

/// Refused when `item` read at `read_at` is gone or at another version `now`.
fn check_version(item: &UserItemOwned, read_at: ItemVersion, now: &dyn Fn(EntryRef) -> Option<ItemVersion>) -> Result<(), IntentError> {
    match now(item.id) {
        None => Err(IntentError::Gone { item: item.id }),
        Some(v) if v != read_at => Err(IntentError::Stale { item: item.id, read_at, now: v }),
        Some(_) => Ok(()),
    }
}

/// The [EditItems](eventfull_core::EditItems) call of `changes` as entry `id` makes it, with the calls that undo it.
fn edited(id: EntryRef, changes: &[ItemChange]) -> Result<(CallOwned, Vec<CallOwned>), IntentError> {
    if changes.len() > EDIT_ITEMS_MAX {
        return Err(IntentError::TooMany);
    }
    let mut ids = std::collections::BTreeMap::new();
    for (k, c) in changes.iter().enumerate() {
        if let ItemChange::New(item) = c {
            ids.insert(item.id, id.item_id(k).ok_or(IntentError::TooMany)?);
        }
    }
    let real = |mut item: UserItemOwned| {
        if let Some(r) = ids.get(&item.id) {
            item.id = *r;
        }
        if let Some(p) = item.parent.and_then(|p| ids.get(&p)) {
            item.parent = Some(*p);
        }
        item
    };
    let mut edits = Vec::with_capacity(changes.len());
    let mut undo = Vec::with_capacity(changes.len());
    for c in changes {
        match c {
            ItemChange::Replace { item, with, .. } => {
                if with.id != item.id {
                    return Err(IntentError::OtherItem);
                }
                edits.push(ItemEditOwned::Put(real(with.clone())));
                undo.push(CallOwned::PutItem(item.clone()));
            }
            ItemChange::Delete { item, .. } => {
                edits.push(ItemEditOwned::Delete(DeleteItem { id: item.id }));
                undo.push(CallOwned::PutItem(item.clone()));
            }
            ItemChange::New(item) => {
                let item = real(item.clone());
                undo.push(CallOwned::DeleteItem(DeleteItem { id: item.id }));
                edits.push(ItemEditOwned::Put(item));
            }
        }
    }
    undo.reverse();
    Ok((CallOwned::EditItems(EditItemsOwned { edits }), undo))
}

fn replaced(old: &UserItemOwned, new: UserItemOwned) -> (CallOwned, Vec<CallOwned>) {
    (CallOwned::PutItem(new), vec![CallOwned::PutItem(old.clone())])
}

/// `value`, a type of eventfull_core at `path` (`Marker`, `Label`, `Grade`, `Drawing`, `Comment`), as a typed item.
///
/// # Errors
///
/// The value did not encode.
pub fn typed(path: &str, value: &impl SerializeShrinkWrapOwned) -> Result<TypedItemOwned, IntentError> {
    let value = value.to_ww_bytes_owned().map_err(IntentError::Encode)?;
    Ok(TypedItemOwned { ty: eventfull_core::type_ref_owned(path), value })
}
