//! Editing user items in a view (API-5, MRK-1, TL-25): markers, spans, notes, flags, labels, grades and drawings made,
//! moved, resized, renamed and deleted as project calls under the editor's actor.
//!
//! An [Editor] runs each edit through the store ([Store::call_made_as]): the project's hook may veto or adjust it, and
//! undo and redo are the actor's own stack in the store. An edit of an item another actor changed or took away since
//! it was read is kept as a [Conflict] to pick from in place. A [Gesture] turns a drag into an intent, [Snap] holds the
//! edges a drag snaps to, and [EditKeys] binds keys to [EditCommand]s.

mod conflict;
mod gesture;
mod keys;
mod payload;
mod snap;

use core::fmt;

use eventfull_core::{
    Actor, AnchorOwned, CallOwned, ClipOwned, ClockKey, DeleteItem, EntryRef, GradeOwned, ItemRef, LabelOwned, MarkerKind, MarkerOwned,
    OnOwned, Place, Revert, TickSpan, Ticks, TrackId, UserItemOwned,
};
use eventfull_store::{CallMadeError, Store, StoreError};
use eventfull_time::Tick;

pub use conflict::{Conflict, Pick, Resolve};
pub use gesture::{Gesture, Handle, STROKE_POINTS_MAX, Tool, start_of};
pub use keys::{EDIT_COMMANDS, EditCommand, EditCommandSpec, EditKeys, KeyChord};
pub use payload::UserPayload;
pub use snap::{SNAP_PX, Snap};

use crate::{EditIntent, IntentError, ItemVersion};

/// Conflicts an editor keeps at most; an older one goes when a new one comes past it.
pub const CONFLICTS_MAX: usize = 32;

/// A user item as the editor last read it.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownItem {
    /// The item.
    pub item: UserItemOwned,
    /// Its version: an edit is made at it.
    pub version: ItemVersion,
    /// Its payload, read.
    pub payload: UserPayload,
}

/// One edit to run.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "a few are held at a time, by a person's edits")]
pub enum EditAction {
    /// An intent, checked against the item's version.
    Intent(EditIntent),
    /// The actor's newest edit undone.
    Undo,
    /// The actor's newest undo redone.
    Redo,
    /// A step of a resolved conflict.
    Resolve(Resolve),
}

/// Why an edit made no call.
#[derive(Debug)]
pub enum EditError {
    /// The item changed or went since it was read: kept as the editor's newest [Conflict].
    Conflict,
    /// The intent itself makes no call.
    Intent(IntentError),
    /// The store refused, or the hook vetoed, the call.
    Store(StoreError),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => write!(f, "the item was changed by another actor"),
            Self::Intent(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for EditError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Conflict => None,
            Self::Intent(e) => Some(e),
            Self::Store(e) => Some(e),
        }
    }
}

impl From<StoreError> for EditError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// Where a key's edit lands (MRK-1): the selected range as a span, else the item under the pointer, else the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Target {
    /// The cursor, on the view's reference clock.
    pub cursor: Option<Tick>,
    /// The selected range, on the view's reference clock.
    pub range: Option<TickSpan>,
    /// The derived item under the pointer or selected, with its span on the view's reference clock.
    pub item: Option<(ItemRef, TickSpan)>,
}

impl Target {
    /// The anchor on `clock` where an edit lands; none when there is no cursor, range or item.
    pub fn anchor(&self, clock: ClockKey) -> Option<AnchorOwned> {
        let at = |place, on| AnchorOwned { clock, place, on };
        if let Some(range) = self.range.filter(|r| !r.is_instant()) {
            return Some(at(Place::Span(range), OnOwned::Time));
        }
        if let Some((item, span)) = self.item {
            let place = if span.is_instant() {
                Place::At(span.start())
            } else {
                Place::Span(span)
            };
            return Some(at(place, OnOwned::Items { first: item, count: 1, field: String::new() }));
        }
        self.cursor.map(|t| at(Place::At(t), OnOwned::Time))
    }
}

/// What the editor holds between frames: its actor, the items as last read, the selection, a drag, a drawing tool,
/// a text edit and the conflicts not yet picked.
#[derive(Debug, Clone)]
pub struct Editor {
    actor: Actor,
    clock: ClockKey,
    /// The project's version the items were read at.
    read: Option<u64>,
    items: Vec<ShownItem>,
    selected: Option<EntryRef>,
    gesture: Option<Gesture>,
    tool: Option<Tool>,
    /// The item as read when its text edit began, and the text so far.
    renaming: Option<(ShownItem, String)>,
    conflicts: Vec<Conflict>,
}

impl Editor {
    /// An editor making its edits as `actor`, placing new items on `clock`, the view's reference clock.
    pub fn new(actor: Actor, clock: ClockKey) -> Self {
        Self {
            actor,
            clock,
            read: None,
            items: Vec::new(),
            selected: None,
            gesture: None,
            tool: None,
            renaming: None,
            conflicts: Vec::new(),
        }
    }

    /// Who it edits as.
    pub fn actor(&self) -> Actor {
        self.actor
    }

    /// The clock new items are placed on.
    pub fn clock(&self) -> ClockKey {
        self.clock
    }

    /// Places new items on `clock` from now on: the view's reference clock changed.
    pub fn set_clock(&mut self, clock: ClockKey) {
        self.clock = clock;
    }

    /// Reads the store's user items again when the project changed since the last read; true when it did.
    pub fn refresh(&mut self, store: &Store) -> bool {
        let project = store.project();
        let version = project.version();
        if self.read == Some(version) {
            return false;
        }
        self.read = Some(version);
        self.items.clear();
        self.items.extend(project.user_items().into_iter().map(|(item, v)| ShownItem {
            payload: UserPayload::of(&item.payload),
            item,
            version: ItemVersion(v),
        }));
        if self.selected.is_some_and(|s| self.item(s).is_none()) {
            self.selected = None;
        }
        true
    }

    /// The user items as last read, by id.
    pub fn items(&self) -> &[ShownItem] {
        &self.items
    }

    /// User item `id` as last read.
    pub fn item(&self, id: EntryRef) -> Option<&ShownItem> {
        self.items.iter().find(|i| i.item.id == id)
    }

    /// The selected user item.
    pub fn selected(&self) -> Option<EntryRef> {
        self.selected
    }

    /// Selects user item `id`, or nothing.
    pub fn select(&mut self, id: Option<EntryRef>) {
        self.selected = id;
    }

    /// The drag in progress.
    pub fn gesture(&self) -> Option<&Gesture> {
        self.gesture.as_ref()
    }

    /// The drag in progress, to move on.
    pub fn gesture_mut(&mut self) -> Option<&mut Gesture> {
        self.gesture.as_mut()
    }

    /// Starts `gesture`, dropping one in progress.
    pub fn begin(&mut self, gesture: Gesture) {
        self.gesture = Some(gesture);
    }

    /// Ends the drag in progress: the edit it makes, run. Ok(None) when there was none or it changed nothing.
    ///
    /// # Errors
    ///
    /// As [Editor::run].
    pub fn finish(&mut self, store: &Store) -> Result<Option<EntryRef>, EditError> {
        let Some(intent) = self.gesture.take().and_then(Gesture::finish) else {
            return Ok(None);
        };
        let drawn = matches!(intent, EditIntent::Draw { .. });
        let at = self.run(store, EditAction::Intent(intent))?;
        if drawn {
            self.tool = None;
        }
        Ok(Some(at))
    }

    /// The drawing tool the next drag on a row takes.
    pub fn tool(&self) -> Option<Tool> {
        self.tool
    }

    /// The text edit in place: the item and the text so far.
    pub fn renaming(&self) -> Option<(EntryRef, &str)> {
        self.renaming.as_ref().map(|(s, t)| (s.item.id, t.as_str()))
    }

    /// The text edit's text, to change.
    pub fn renaming_text(&mut self) -> Option<&mut String> {
        self.renaming.as_mut().map(|(_, t)| t)
    }

    /// Starts editing the text of item `id` in place, from its text now; false for an item with no such text. The
    /// edit is made at the item's version now: a change by another actor meanwhile is a conflict.
    pub fn rename(&mut self, id: EntryRef) -> bool {
        let Some(shown) = self.item(id) else {
            return false;
        };
        let Some(text) = shown.payload.text() else {
            return false;
        };
        self.renaming = Some((shown.clone(), text.to_owned()));
        true
    }

    /// Ends the text edit: its text put on the item, through a replace checked against the version read. Ok(None)
    /// when nothing was edited or the text is the same.
    ///
    /// # Errors
    ///
    /// As [Editor::run].
    pub fn commit_rename(&mut self, store: &Store) -> Result<Option<EntryRef>, EditError> {
        let Some((shown, text)) = self.renaming.take() else {
            return Ok(None);
        };
        if shown.payload.text() == Some(text.as_str()) {
            return Ok(None);
        }
        let Some(payload) = shown
            .payload
            .with_text(&text)
            .map(|p| p.to_typed())
            .transpose()
            .map_err(EditError::Intent)?
            .flatten()
        else {
            return Ok(None);
        };
        let with = UserItemOwned { payload, ..shown.item.clone() };
        let intent = EditIntent::Replace { read_at: shown.version, item: shown.item.clone(), with };
        self.run(store, EditAction::Intent(intent)).map(Some)
    }

    /// The conflicts not yet picked, oldest first.
    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }

    /// Picks `pick` in conflict `index`: its steps run, and it goes. Ok(None) for no such conflict or no step.
    ///
    /// # Errors
    ///
    /// The store refused a step; the conflict stays.
    pub fn pick(&mut self, store: &Store, index: usize, pick: Pick) -> Result<Option<EntryRef>, EditError> {
        let Some(conflict) = self.conflicts.get(index) else {
            return Ok(None);
        };
        let mut last = None;
        for step in conflict.resolve(pick) {
            last = Some(self.run(store, EditAction::Resolve(step))?);
        }
        if index < self.conflicts.len() {
            self.conflicts.remove(index);
        }
        Ok(last)
    }

    /// Runs `action` through the store as the editor's actor, and reads the items again. An intent refused as stale
    /// or gone becomes a conflict.
    ///
    /// # Errors
    ///
    /// [EditError::Conflict] for an edit of an item changed or gone, [EditError::Intent] for an intent that makes no
    /// call, [EditError::Store] for a refusal or a veto.
    pub fn run(&mut self, store: &Store, action: EditAction) -> Result<EntryRef, EditError> {
        let actor = self.actor;
        let made = match action {
            EditAction::Intent(intent) => {
                if let Some(with) = crate::clips::overlap(&intent, &self.items) {
                    return Err(EditError::Intent(IntentError::Overlap { with }));
                }
                let made = store.call_made_as(actor, |m, next| {
                    let now = |id| m.item_version(id).map(ItemVersion);
                    // a conflict is read under the same lock as the refusal: the state that refused it
                    intent.call(next, &now).map(|(call, _)| call).map_err(|e| {
                        let conflict = Conflict::of(&intent, &e, m);
                        Box::new((e, conflict))
                    })
                });
                match made.map_err(|e| match e {
                    CallMadeError::Maker(b) => CallMadeError::Maker(*b),
                    CallMadeError::Store(e) => CallMadeError::Store(e),
                }) {
                    Ok(at) => Ok(at),
                    Err(CallMadeError::Store(e)) => Err(EditError::Store(e)),
                    Err(CallMadeError::Maker((_, Some(c)))) => {
                        if self.conflicts.len() == CONFLICTS_MAX {
                            self.conflicts.remove(0);
                        }
                        self.conflicts.push(c);
                        Err(EditError::Conflict)
                    }
                    Err(CallMadeError::Maker((e, None))) => Err(EditError::Intent(e)),
                }
            }
            EditAction::Undo => store.undo_as(actor).map_err(EditError::Store),
            EditAction::Redo => store.redo_as(actor).map_err(EditError::Store),
            EditAction::Resolve(Resolve::Revert(of)) => store.call_as(actor, CallOwned::Revert(Revert { of })).map_err(EditError::Store),
            EditAction::Resolve(Resolve::Put(item)) => store.call_as(actor, CallOwned::PutItem(item)).map_err(EditError::Store),
            EditAction::Resolve(Resolve::Delete(id)) => {
                store.call_as(actor, CallOwned::DeleteItem(DeleteItem { id })).map_err(EditError::Store)
            }
        };
        self.refresh(store);
        if let Ok(at) = made
            && self.item(at).is_some()
        {
            self.selected = Some(at);
        }
        made
    }

    /// What `command` does at `target`, run: an edit made, a tool or a text edit started, a drag dropped. Ok(None)
    /// for a command that made no call, for [EditCommand::Comment], whose composer the widget opens
    /// ([CommentView::compose](crate::comments::CommentView::compose)), and for a host's own command, which the host runs.
    ///
    /// # Errors
    ///
    /// As [Editor::run].
    pub fn command(&mut self, store: &Store, command: EditCommand, target: &Target) -> Result<Option<EntryRef>, EditError> {
        let marker = |kind| MarkerOwned { name: String::new(), colour: None, note: String::new(), kind };
        let selected = self.selected.and_then(|id| self.item(id)).cloned();
        let anchor = target.anchor(self.clock);
        let intent = match command {
            EditCommand::Marker => anchor.map(|anchor| EditIntent::CreateMarker { anchor, marker: marker(MarkerKind::Bookmark) }),
            EditCommand::Flag => anchor.map(|anchor| EditIntent::CreateMarker { anchor, marker: marker(MarkerKind::Flag) }),
            EditCommand::Note => anchor.map(|anchor| EditIntent::CreateMarker { anchor, marker: marker(MarkerKind::Note) }),
            EditCommand::Label => {
                anchor.map(|anchor| EditIntent::Label { anchor, label: LabelOwned { text: String::new(), colour: None } })
            }
            EditCommand::GradeUp | EditCommand::GradeDown => {
                let step: i8 = if command == EditCommand::GradeUp { 1 } else { -1 };
                match selected {
                    Some(ShownItem { item, version, payload: UserPayload::Grade(g) }) => {
                        let grade = GradeOwned { score: g.score.saturating_add(step), ..g };
                        let payload = crate::typed("Grade", &grade).map_err(EditError::Intent)?;
                        let with = UserItemOwned { payload, ..item.clone() };
                        Some(EditIntent::Replace { read_at: version, item, with })
                    }
                    _ => anchor.map(|anchor| EditIntent::Grade { anchor, grade: GradeOwned { score: step, note: String::new() } }),
                }
            }
            EditCommand::Delete => selected.map(|s| EditIntent::Delete { read_at: s.version, item: s.item }),
            EditCommand::Undo => return self.run(store, EditAction::Undo).map(Some),
            EditCommand::Redo => return self.run(store, EditAction::Redo).map(Some),
            EditCommand::Rename => {
                if let Some(s) = selected {
                    self.rename(s.item.id);
                }
                None
            }
            EditCommand::DrawStroke => {
                self.tool = Some(Tool::Stroke);
                None
            }
            EditCommand::DrawRect => {
                self.tool = Some(Tool::Rect);
                None
            }
            EditCommand::Cancel => {
                self.gesture = None;
                self.tool = None;
                self.renaming = None;
                None
            }
            EditCommand::Comment | EditCommand::Host(_) => None,
        };
        let Some(intent) = intent else {
            return Ok(None);
        };
        let names = matches!(command, EditCommand::Marker | EditCommand::Flag | EditCommand::Note | EditCommand::Label);
        let at = self.run(store, EditAction::Intent(intent))?;
        if names {
            self.rename(at);
        }
        Ok(Some(at))
    }

    /// Places a new clip on `anchors`, a span of each edit track it lies on (TL-163): one entry, undone as one.
    ///
    /// # Errors
    ///
    /// As [Editor::run]; [IntentError::Overlap] for a clip that would lie over another one of its tracks.
    pub fn place_clip(&mut self, store: &Store, anchors: Vec<AnchorOwned>, clip: ClipOwned) -> Result<EntryRef, EditError> {
        self.run(store, EditAction::Intent(EditIntent::PlaceClip { anchors, clip }))
    }

    /// Moves clip `id` as last read `by` ticks along, every track it lies on alike, and its anchor `onto` onto
    /// another track: one entry.
    ///
    /// # Errors
    ///
    /// As [Editor::place_clip]; [IntentError::Gone] for an item not read, [IntentError::NotAClip] for one that holds
    /// no clip.
    pub fn move_clip(&mut self, store: &Store, id: EntryRef, by: Ticks, onto: Option<(usize, TrackId)>) -> Result<EntryRef, EditError> {
        let shown = self.item(id).ok_or(EditError::Intent(IntentError::Gone { item: id }))?;
        let intent = EditIntent::MoveClip { read_at: shown.version, item: shown.item.clone(), by, onto };
        self.run(store, EditAction::Intent(intent))
    }

    /// Deletes user item `id` as last read, a clip with every track it lies on: one entry.
    ///
    /// # Errors
    ///
    /// As [Editor::run]; [IntentError::Gone] for an item not read.
    pub fn delete(&mut self, store: &Store, id: EntryRef) -> Result<EntryRef, EditError> {
        let shown = self.item(id).ok_or(EditError::Intent(IntentError::Gone { item: id }))?;
        let intent = EditIntent::Delete { read_at: shown.version, item: shown.item.clone() };
        self.run(store, EditAction::Intent(intent))
    }

    /// The items whose first anchor is on `track`, or on time alone for none, placed on the editor's clock.
    pub fn items_on(&self, track: Option<TrackId>) -> impl Iterator<Item = &ShownItem> {
        let clock = self.clock;
        let on = move |a: &AnchorOwned| match track {
            Some(t) => a.on.track() == Some(t),
            None => matches!(a.on, OnOwned::Time),
        };
        self.items.iter().filter(move |i| i.item.anchor().is_some_and(|a| on(a) && a.clock == clock))
    }
}
