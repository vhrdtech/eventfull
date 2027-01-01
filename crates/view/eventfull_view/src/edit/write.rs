//! Where a clip edit goes (TL-192): a [ClipWriter] takes each [ClipWrite] the timeline's blade, drags and keys ask for.
//!
//! The [Editor] is the writer of a host that holds the project: it makes each edit as one entry of its actor, which the
//! actor's undo takes back. A host that follows a project another process writes implements the trait over that
//! process's commands instead: the edit is sent, and the clips show it once the followed project holds it
//! ([Written::Sent]). Each write names the clips as the editor read them, so the writing process refuses an edit of a
//! clip changed since.

use eventfull_core::{EntryRef, PathEditOwned, TrackId, UserItemOwned};
use eventfull_store::Store;
use eventfull_time::{Tick, Ticks};

use super::{Clipboard, EditAction, EditCommand, EditError, Editor, Gesture, ShownItem, Target, UserPayload};
use crate::IntentError;
use crate::clips::{Trim, trim_clip};
use crate::comments::Written;

/// One edit of clips.
#[derive(Debug, Clone, PartialEq)]
pub enum ClipWrite {
    /// Clip `clip` cut at tick `at` of its clock, on every track it lies on (TL-164).
    Blade {
        /// The clip as read.
        clip: ShownItem,
        /// Where it is cut.
        at: Tick,
    },
    /// Every clip of the editor's clock that tick `at` lies inside, cut there: a split at the playhead (TL-164).
    Split {
        /// Where they are cut.
        at: Tick,
    },
    /// Clip `clip` deleted, its place left empty: a lift (TL-165).
    Lift {
        /// The clip as read.
        clip: ShownItem,
    },
    /// Clip `clip` deleted and its gap closed: every later clip of its tracks and of every track not in `unlocked`
    /// moves back by its length (TL-165).
    RippleDelete {
        /// The clip as read.
        clip: ShownItem,
        /// The tracks whose lanes' sync lock is off.
        unlocked: Vec<TrackId>,
    },
    /// An edge of clip `clip` trimmed (TL-166).
    Trim {
        /// The clip as read.
        clip: ShownItem,
        /// Which edge of which anchor goes where, and whether the linked anchors follow.
        trim: Trim,
    },
    /// Clip `clip` moved `by` ticks along, every track it lies on alike.
    Move {
        /// The clip as read.
        clip: ShownItem,
        /// How far; later for a positive count.
        by: Ticks,
    },
    /// Copies of the items `copied` holds, with their first tick at `at`, on the tracks they came from: a paste, or the
    /// copy an Alt-drag leaves (TL-167).
    Paste {
        /// What was copied.
        copied: Clipboard,
        /// Where the copies start.
        at: Tick,
    },
    /// Copies of clips `clips` right after them, on their tracks (TL-167).
    Duplicate {
        /// The clips as read.
        clips: Vec<ShownItem>,
    },
    /// The sync lock of edit track `track`'s lane turned on or off by hand (TL-165): whether a ripple on another edit
    /// track moves its clips. A host that keeps the lock with the project writes it there and lays the lane out from
    /// what the project holds; the editor takes it for its next ripple.
    SyncLock {
        /// The track.
        track: TrackId,
        /// Whether its lane is sync-locked now.
        on: bool,
    },
    /// The writer's newest edit undone: the undo key while a clip writer is set.
    Undo,
    /// The writer's newest undo redone.
    Redo,
}

/// Takes the edits of clips: the blade's cuts, the drags of clips and their edges, and the clip keys.
pub trait ClipWriter: Send {
    /// Makes or sends `write`, `store` the project as the timeline read it; None when it changes nothing. A writer that
    /// sends it to another process sends each item as it is saved
    /// ([ClockNames::saved_item](eventfull_store::ClockNames::saved_item)): the clocks' names hold in this process.
    ///
    /// # Errors
    ///
    /// What the writer refused: a conflict, a cut or trim that does not fit, nothing to undo, or a refusal of the
    /// writing process.
    fn write(&mut self, store: &Store, write: ClipWrite) -> Result<Option<Written>, EditError>;
}

/// Takes the changes of a project's named values that a lane's menu asks for: today what a track's numbers mean as an
/// orientation (TL-389).
///
/// Without one the timeline puts them under the actor its store was opened for, which a person's undo steps past. A host
/// with an undo of its own puts them under its person's actor ([Store::edit_paths_as]), or sends them to the process that
/// writes the project.
pub trait PathWriter: Send {
    /// Makes or sends `edit`, `store` the project as the timeline read it. The edit names the value it replaces, so the
    /// project refuses it once that changed.
    ///
    /// # Errors
    ///
    /// What the writer or the project refused.
    fn write(&mut self, store: &Store, edit: PathEditOwned) -> Result<Written, EditError>;
}

impl ClipWriter for Editor {
    fn write(&mut self, store: &Store, write: ClipWrite) -> Result<Option<Written>, EditError> {
        let made = match write {
            ClipWrite::Blade { clip, at } => self.blade(store, clip.item.id, at)?,
            ClipWrite::Split { at } => self.split_at(store, at)?,
            ClipWrite::Lift { clip } => Some(self.delete(store, clip.item.id)?),
            ClipWrite::RippleDelete { clip, unlocked } => {
                let locked = core::mem::replace(&mut self.unlocked, unlocked.into_iter().collect());
                let made = self.ripple_delete(store, clip.item.id);
                self.unlocked = locked;
                Some(made?)
            }
            ClipWrite::Trim { clip, trim } => self.trim(store, clip.item.id, &trim)?,
            ClipWrite::Move { clip, by } => Some(self.move_clip(store, clip.item.id, by, None)?),
            ClipWrite::Paste { copied, at } => Some(self.paste_from(store, &copied, at)?),
            ClipWrite::Duplicate { clips } => {
                let ids: Vec<EntryRef> = clips.iter().map(|c| c.item.id).collect();
                self.duplicate(store, &ids)?
            }
            ClipWrite::SyncLock { track, on } => {
                // the editor keeps no lock of its own past its next ripple: the layout holds it (TL-165)
                if on {
                    self.unlocked.remove(&track);
                } else {
                    self.unlocked.insert(track);
                }
                None
            }
            ClipWrite::Undo => Some(self.run(store, EditAction::Undo)?),
            ClipWrite::Redo => Some(self.run(store, EditAction::Redo)?),
        };
        Ok(made.map(Written::Made))
    }
}

impl Editor {
    /// The clip edit `command` makes at `target`, its local part done: a cut's copy taken. None for a command that is
    /// not a clip's: no clip selected, none under the cursor, nothing copied, or another kind of command, which
    /// [Editor::command] runs.
    ///
    /// # Errors
    ///
    /// [IntentError::OutOfRange] for clips placed past the clock's range.
    pub fn clip_write(&mut self, command: EditCommand, target: &Target) -> Result<Option<ClipWrite>, EditError> {
        let selected = self
            .selected
            .and_then(|id| self.item(id))
            .filter(|s| matches!(s.payload, UserPayload::Clip(_)))
            .cloned();
        Ok(match (command, selected) {
            (EditCommand::Split, _) => match target.cursor {
                Some(at) if !crate::clips::split_at(&self.items, at, self.clock).map_err(EditError::Intent)?.is_empty() => {
                    Some(ClipWrite::Split { at })
                }
                _ => None,
            },
            (EditCommand::Delete, Some(clip)) => Some(ClipWrite::Lift { clip }),
            (EditCommand::RippleDelete, Some(clip)) => {
                Some(ClipWrite::RippleDelete { clip, unlocked: self.unlocked.iter().copied().collect() })
            }
            (EditCommand::Cut, Some(clip)) => {
                self.copy(&[clip.item.id]);
                Some(ClipWrite::Lift { clip })
            }
            (EditCommand::Duplicate, Some(clip)) => Some(ClipWrite::Duplicate { clips: vec![clip] }),
            (EditCommand::Undo, _) => Some(ClipWrite::Undo),
            (EditCommand::Redo, _) => Some(ClipWrite::Redo),
            (EditCommand::Paste, _) => {
                let clips = !self.clipboard.is_empty() && self.clipboard.items().iter().all(|i| i.clip().is_some());
                match target.cursor {
                    Some(at) if clips => Some(ClipWrite::Paste { copied: self.clipboard.clone(), at }),
                    _ => None,
                }
            }
            _ => None,
        })
    }

    /// Whether the drag in progress is a clip's: a move, a copy or a trim, which [Editor::finish_clip] ends.
    pub fn dragging_clip(&self) -> bool {
        match &self.gesture {
            Some(Gesture::Move { item, .. }) => item.clip().is_some(),
            Some(Gesture::Trim { .. }) => true,
            _ => false,
        }
    }

    /// Ends the drag of a clip in progress: the clip edit it makes, not run. Ok(None) when there was none, it was not
    /// a clip's, or it changed nothing.
    ///
    /// # Errors
    ///
    /// [EditError::Intent] for a trim past what a source holds or of an instant, a move past the clock's range.
    pub fn finish_clip(&mut self) -> Result<Option<ClipWrite>, EditError> {
        if !self.dragging_clip() {
            return Ok(None);
        }
        let Some(gesture) = self.gesture.take() else {
            return Ok(None);
        };
        let shown = |item: UserItemOwned, version| ShownItem { payload: UserPayload::of(&item.payload), item, version };
        Ok(match gesture {
            Gesture::Move { item, read_at, to, copy, .. } => {
                // a place of a newer version is not moved
                let from = item.anchor().map(|a| a.place).and_then(super::start_of);
                let Some((from, at)) = from.zip(super::start_of(to)) else {
                    return Ok(None);
                };
                match (copy, at.checked_since(from)) {
                    (_, None) => return Err(EditError::Intent(IntentError::OutOfRange)),
                    (_, Some(Ticks(0))) => None,
                    (true, Some(_)) => Some(ClipWrite::Paste { copied: Clipboard::one(item), at }),
                    (false, Some(by)) => Some(ClipWrite::Move { clip: shown(item, read_at), by }),
                }
            }
            Gesture::Trim { item, read_at, trim, reach } => {
                let held = |s: &eventfull_core::ClipSource| reach.iter().find(|(t, _)| *t == s.track).and_then(|(_, r)| *r);
                let with = trim_clip(&item, &trim, &held).map_err(EditError::Intent)?;
                (with != item).then(|| ClipWrite::Trim { clip: shown(item, read_at), trim })
            }
            other => {
                self.gesture = Some(other);
                None
            }
        })
    }
}
