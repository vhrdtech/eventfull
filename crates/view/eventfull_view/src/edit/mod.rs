//! Editing user items in a view (API-5, MRK-1, TL-25): markers, spans, notes, flags, labels, grades and drawings made,
//! moved, resized, renamed and deleted as project calls under the editor's actor.
//!
//! An [Editor] runs each edit through the store ([Store::call_made_as]): the project's hook may veto or adjust it, and
//! undo and redo are the actor's own stack in the store. An edit of an item another actor changed or took away since
//! it was read is kept as a [Conflict] to pick from in place. A [Gesture] turns a drag into an intent, [Snap] holds the
//! edges a drag snaps to, and [EditKeys] binds keys to [EditCommand]s. A [Clipboard] holds what was copied (TL-167).
//! A [ClipWriter] takes the edits of clips: the editor itself, or a host's writer over another process (TL-192).

mod clipboard;
mod conflict;
mod gesture;
mod keys;
mod payload;
mod snap;
mod write;

use core::fmt;
use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_core::{
    Actor, AnchorOwned, CallOwned, ClipOwned, ClockKey, DeleteItem, EntryRef, GradeOwned, ItemRef, LabelOwned, MarkerKind, MarkerOwned,
    OnOwned, Place, Revert, TickSpan, Ticks, TrackId, UserItemOwned,
};
use eventfull_store::{CallMadeError, ClockNames, Store, StoreError};
use eventfull_time::Tick;

pub use clipboard::{Clipboard, deletes};
pub use conflict::{Conflict, Pick, Resolve};
pub use gesture::{Gesture, Handle, STROKE_POINTS_MAX, Tool, start_of};
pub use keys::{EDIT_COMMANDS, EditCommand, EditCommandSpec, EditKeys, KeyChord};
pub use payload::UserPayload;
pub use snap::{SNAP_PX, Snap};
pub use write::{ClipWrite, ClipWriter, PathWriter};

use crate::clips::{Edge, Trim};
use crate::{EditIntent, IntentError, ItemChange, ItemVersion};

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
        let at = |place, on| AnchorOwned { clock, place, on, run: None };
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

/// What the editor holds between frames.
///
/// Its actor, the items as last read, the selection, a drag, a drawing tool or the blade, a text edit, the conflicts
/// not yet picked and the tracks a ripple leaves in place.
#[derive(Debug, Clone)]
pub struct Editor {
    actor: Actor,
    clock: ClockKey,
    /// The project's version the items were read at, and the names of its clocks then.
    read: Option<(u64, Arc<ClockNames>)>,
    items: Vec<ShownItem>,
    selected: Option<EntryRef>,
    gesture: Option<Gesture>,
    tool: Option<Tool>,
    /// The blade is picked: a click on a clip cuts it (TL-164).
    blade: bool,
    /// The tracks whose lanes' sync lock is off: a ripple moves their clips only when it starts there (TL-165).
    unlocked: BTreeSet<TrackId>,
    /// The item as read when its text edit began, and the text so far.
    renaming: Option<(ShownItem, String)>,
    conflicts: Vec<Conflict>,
    /// What was copied or cut last (TL-167).
    clipboard: Clipboard,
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
            blade: false,
            unlocked: BTreeSet::new(),
            renaming: None,
            conflicts: Vec::new(),
            clipboard: Clipboard::default(),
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

    /// Reads the store's user items again when the project or the names of its clocks changed since the last read;
    /// true when it did. Each item names its clocks as the view does ([ClockNames::shown_item]).
    pub fn refresh(&mut self, store: &Store) -> bool {
        let project = store.project();
        let version = project.version();
        let names = store.clock_names();
        if self.read.as_ref().is_some_and(|(v, n)| *v == version && Arc::ptr_eq(n, &names)) {
            return false;
        }
        self.items.clear();
        self.items.extend(project.user_items().into_iter().map(|(item, v)| {
            let item = names.shown_item(item);
            ShownItem {
                payload: UserPayload::of(&item.payload),
                item,
                version: ItemVersion(v),
            }
        }));
        self.read = Some((version, names));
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
        let Some(gesture) = self.gesture.take() else {
            return Ok(None);
        };
        let Some(intent) = gesture.finish().map_err(EditError::Intent)? else {
            return Ok(None);
        };
        let pasted = matches!(&intent, EditIntent::Items { changes } if changes.iter().all(|c| matches!(c, ItemChange::New(_))));
        let drawn = matches!(intent, EditIntent::Draw { .. });
        let at = self.run(store, EditAction::Intent(intent))?;
        if drawn {
            self.tool = None;
        }
        if pasted {
            self.select_new(at, 0);
        }
        Ok(Some(at))
    }

    /// Selects the item that change `k` of entry `at` put new, when the project holds it.
    fn select_new(&mut self, at: EntryRef, k: usize) {
        if let Some(id) = at.item_id(k).filter(|id| self.item(*id).is_some()) {
            self.selected = Some(id);
        }
    }

    /// A drag of an edge of anchor `anchor` of clip `id` as last read (TL-166), begun: the linked anchors follow when
    /// `linked`. Each source is held to the ticks its track holds in `store` now. False for an item not read, not a
    /// clip or lacking the anchor.
    pub fn begin_trim(&mut self, store: &Store, id: EntryRef, (anchor, edge): (usize, Edge), linked: bool) -> bool {
        let Some(shown) = self.item(id).cloned() else {
            return false;
        };
        let reach = source_reaches(store, &shown.item);
        match Gesture::trim(shown.item, shown.version, (anchor, edge), linked, reach) {
            Some(g) => {
                self.gesture = Some(g);
                true
            }
            None => false,
        }
    }

    /// Trims clip `id` as last read (TL-166): the edge of an anchor to a tick, the linked anchors following unless
    /// unlinked, within what each source's track holds in `store`. One entry; Ok(None) when the edge is already there.
    ///
    /// # Errors
    ///
    /// As [Editor::edit_items]; [IntentError::Gone] for an item not read, as [trim_clip](crate::clips::trim_clip) for
    /// a trim it refuses.
    pub fn trim(&mut self, store: &Store, id: EntryRef, trim: &Trim) -> Result<Option<EntryRef>, EditError> {
        let shown = self.item(id).cloned().ok_or(EditError::Intent(IntentError::Gone { item: id }))?;
        let reach = source_reaches(store, &shown.item);
        let held = |s: &eventfull_core::ClipSource| reach.iter().find(|(t, _)| *t == s.track).and_then(|(_, r)| *r);
        let with = crate::clips::trim_clip(&shown.item, trim, &held).map_err(EditError::Intent)?;
        if with == shown.item {
            return Ok(None);
        }
        self.edit_items(store, vec![ItemChange::Replace { read_at: shown.version, item: shown.item, with }])
            .map(Some)
    }

    /// What was copied or cut last.
    pub fn clipboard(&self) -> &Clipboard {
        &self.clipboard
    }

    /// Copies items `ids` as last read, each with its children (TL-167); false when none of them was read, and the
    /// clipboard keeps what it held.
    pub fn copy(&mut self, ids: &[EntryRef]) -> bool {
        let copied = Clipboard::of(&self.items, ids);
        if copied.is_empty() {
            return false;
        }
        self.clipboard = copied;
        true
    }

    /// Copies items `ids` as last read and deletes them with their children (TL-167): one entry. Ok(None) when none
    /// of them was read.
    ///
    /// # Errors
    ///
    /// As [Editor::edit_items].
    pub fn cut(&mut self, store: &Store, ids: &[EntryRef]) -> Result<Option<EntryRef>, EditError> {
        if !self.copy(ids) {
            return Ok(None);
        }
        let changes = deletes(&self.items, ids);
        self.edit_items(store, changes).map(Some)
    }

    /// Pastes the copied items with their first tick at `at`, on the tracks they were copied from (TL-167): one entry;
    /// the first one pasted is selected.
    ///
    /// # Errors
    ///
    /// As [Editor::edit_items]; as [Clipboard::paste_at]; [IntentError::Overlap] for a clip landing on another.
    pub fn paste(&mut self, store: &Store, at: Tick) -> Result<EntryRef, EditError> {
        let copied = self.clipboard.clone();
        self.paste_from(store, &copied, at)
    }

    /// Pastes the items `copied` holds with their first tick at `at`, as [Editor::paste] pastes the clipboard's.
    /// Items of another project go through [Clipboard::taken] first.
    ///
    /// # Errors
    ///
    /// As [Editor::paste].
    pub fn paste_from(&mut self, store: &Store, copied: &Clipboard, at: Tick) -> Result<EntryRef, EditError> {
        let changes = copied.paste_at(at).map_err(EditError::Intent)?;
        let made = self.edit_items(store, changes)?;
        self.select_new(made, 0);
        Ok(made)
    }

    /// Duplicates items `ids` as last read in place, each with its children (TL-167): copies on the same tracks, later
    /// by the length the items take, so a clip's copy follows it and a marker's lies on it. One entry; the clipboard
    /// is left as it is. Ok(None) when none of them was read.
    ///
    /// # Errors
    ///
    /// As [Editor::paste].
    pub fn duplicate(&mut self, store: &Store, ids: &[EntryRef]) -> Result<Option<EntryRef>, EditError> {
        let copied = Clipboard::of(&self.items, ids);
        if copied.is_empty() {
            return Ok(None);
        }
        let by = copied
            .extent()
            .map_err(EditError::Intent)?
            .and_then(|(_, span)| span.len())
            .ok_or(EditError::Intent(IntentError::NoAnchor))?;
        let changes = copied.copies(by).map_err(EditError::Intent)?;
        let made = self.edit_items(store, changes)?;
        self.select_new(made, 0);
        Ok(Some(made))
    }

    /// The drawing tool the next drag on a row takes.
    pub fn tool(&self) -> Option<Tool> {
        self.tool
    }

    /// Whether the blade is picked: a click on a clip cuts it there ([Editor::blade]) until [EditCommand::Cancel] or
    /// another tool drops it (TL-164).
    pub fn blading(&self) -> bool {
        self.blade
    }

    /// The tracks whose lanes' sync lock is off ([LaneDef::sync_off](crate::LaneDef::sync_off)): a ripple leaves
    /// their clips in place unless it starts on them (TL-165). The widget sets them from the layout each frame.
    pub fn set_unlocked(&mut self, tracks: impl IntoIterator<Item = TrackId>) {
        self.unlocked.clear();
        self.unlocked.extend(tracks);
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
                    // a change of several items is refused whole: a person reads them again and repeats it
                    let keeps = !matches!(intent, EditIntent::Items { .. });
                    intent.call(next, &now).map(|(call, _)| call).map_err(|e| {
                        let conflict = if keeps { Conflict::of(&intent, &e, m) } else { None };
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
            EditCommand::RippleDelete => match selected {
                Some(s) if matches!(s.payload, UserPayload::Clip(_)) => {
                    let unlocked = &self.unlocked;
                    let changes =
                        crate::clips::ripple_delete(&self.items, s.item.id, &|t| !unlocked.contains(&t)).map_err(EditError::Intent)?;
                    Some(EditIntent::Items { changes })
                }
                Some(s) => Some(EditIntent::Delete { read_at: s.version, item: s.item }),
                None => None,
            },
            EditCommand::Split => match target.cursor {
                Some(at) => {
                    let changes = crate::clips::split_at(&self.items, at, self.clock).map_err(EditError::Intent)?;
                    (!changes.is_empty()).then_some(EditIntent::Items { changes })
                }
                None => None,
            },
            EditCommand::Copy | EditCommand::Cut | EditCommand::Paste | EditCommand::Duplicate => {
                return self.clipboard_command(store, command, selected.map(|s| s.item.id), target.cursor);
            }
            EditCommand::Blade => {
                self.blade = true;
                self.tool = None;
                None
            }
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
                self.blade = false;
                None
            }
            EditCommand::DrawRect => {
                self.tool = Some(Tool::Rect);
                self.blade = false;
                None
            }
            EditCommand::Cancel => {
                self.gesture = None;
                self.tool = None;
                self.blade = false;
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

    /// What clipboard command `command` does to item `selected` and at `cursor`, run (TL-167); Ok(None) for one that
    /// made no call.
    fn clipboard_command(
        &mut self,
        store: &Store,
        command: EditCommand,
        selected: Option<EntryRef>,
        cursor: Option<Tick>,
    ) -> Result<Option<EntryRef>, EditError> {
        match (command, selected, cursor) {
            (EditCommand::Copy, Some(id), _) => {
                self.copy(&[id]);
                Ok(None)
            }
            (EditCommand::Cut, Some(id), _) => self.cut(store, &[id]),
            (EditCommand::Paste, _, Some(at)) if !self.clipboard.is_empty() => self.paste(store, at).map(Some),
            (EditCommand::Duplicate, Some(id), _) => self.duplicate(store, &[id]),
            _ => Ok(None),
        }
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

    /// Changes several user items in one entry, in order, all or none, undone as one: a split, a ripple delete, a
    /// paste (TL-164, TL-165). Each item changed is checked against the version it was read at, and every clip put
    /// against the clips as they would be after it.
    ///
    /// # Errors
    ///
    /// As [Editor::run], except that an item changed or gone since it was read is refused as [IntentError::Stale] or
    /// [IntentError::Gone], not kept as a conflict; [IntentError::Overlap] for a clip that would lie over another.
    pub fn edit_items(&mut self, store: &Store, changes: Vec<ItemChange>) -> Result<EntryRef, EditError> {
        self.run(store, EditAction::Intent(EditIntent::Items { changes }))
    }

    /// Cuts clip `id` as last read at tick `at` of its clock, every track it lies on alike (TL-164): one entry. Ok(None)
    /// when `at` lies inside none of its spans.
    ///
    /// # Errors
    ///
    /// As [Editor::edit_items]; [IntentError::Gone] for an item not read, as [split_clip](crate::clips::split_clip)
    /// for a clip that does not cut there.
    pub fn blade(&mut self, store: &Store, id: EntryRef, at: Tick) -> Result<Option<EntryRef>, EditError> {
        let shown = self.item(id).ok_or(EditError::Intent(IntentError::Gone { item: id }))?;
        let Some((before, after)) = crate::clips::split_clip(&shown.item, at, ItemChange::placeholder(0)).map_err(EditError::Intent)?
        else {
            return Ok(None);
        };
        let changes = vec![
            ItemChange::Replace { read_at: shown.version, item: shown.item.clone(), with: before },
            ItemChange::New(after),
        ];
        self.edit_items(store, changes).map(Some)
    }

    /// Cuts every clip on the editor's clock that tick `at` lies inside, at `at`: a split at the playhead (TL-164), one
    /// entry. Ok(None) when `at` lies inside no clip.
    ///
    /// # Errors
    ///
    /// As [Editor::blade].
    pub fn split_at(&mut self, store: &Store, at: Tick) -> Result<Option<EntryRef>, EditError> {
        let changes = crate::clips::split_at(&self.items, at, self.clock).map_err(EditError::Intent)?;
        if changes.is_empty() {
            return Ok(None);
        }
        self.edit_items(store, changes).map(Some)
    }

    /// Deletes clip `id` as last read and closes its gap (TL-165): every later clip of its tracks and of every track
    /// not set unlocked ([Editor::set_unlocked]) moves back by the gap's length. One entry, undone as one.
    ///
    /// # Errors
    ///
    /// As [Editor::edit_items]; as [ripple_delete](crate::clips::ripple_delete) for a clip that does not ripple.
    pub fn ripple_delete(&mut self, store: &Store, id: EntryRef) -> Result<EntryRef, EditError> {
        let unlocked = &self.unlocked;
        let changes = crate::clips::ripple_delete(&self.items, id, &|t| !unlocked.contains(&t)).map_err(EditError::Intent)?;
        self.edit_items(store, changes)
    }

    /// The items whose first anchor is on `track`, or on time alone for none, placed on the editor's clock.
    pub fn items_on(&self, track: Option<TrackId>) -> impl Iterator<Item = &ShownItem> {
        let clock = self.clock;
        let on = move |a: &AnchorOwned| match track {
            Some(t) => a.on.track() == Some(t),
            None => matches!(a.on, OnOwned::Time),
        };
        self.items
            .iter()
            .filter(move |i| i.item.anchor().is_some_and(|a| on(a) && a.clock_ref() == clock.into()))
    }
}

/// The ticks each source track of clip `item` holds in `store`, on the source's clock, by track.
fn source_reaches(store: &Store, item: &UserItemOwned) -> Vec<(TrackId, Option<TickSpan>)> {
    let Some(Ok(clip)) = item.clip() else {
        return Vec::new();
    };
    let mut out: Vec<(TrackId, Option<TickSpan>)> = Vec::new();
    for s in &clip.sources {
        if !out.iter().any(|(t, _)| *t == s.track) {
            out.push((s.track, crate::clips::source_reach(store, s.track, s.clock)));
        }
    }
    out
}
