//! The kinds of what an entry changed (CORE-239), and the undo that steps over entries of kinds a person chose.
//!
//! An entry has the kinds of all it changed. It is stepped over only when each of them is on the list, so an entry is
//! taken back whole or not at all.

use crate::entry::EntryRef;
use crate::lost_steps::{LostSteps, Way};
use crate::model::ProjectModel;
use crate::paths::{PathEditOwned, PathRoot};
use crate::user::{ActorId, UserItemOwned, is_clip};
use crate::{CallOwned, ItemEditOwned, Redo, Undo};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::vec::Vec;

/// A kind of change a person may step over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UndoKind {
    /// Settings of the project.
    Settings,
    /// Files and tables.
    Data,
    /// Scripts.
    Scripts,
    /// Comments, markers and an application's own items.
    Notes,
    /// Lanes, clips, runs, clocks and the files that hold them.
    Timeline,
}

impl UndoKind {
    /// Every kind.
    pub const ALL: [Self; 5] = [Self::Settings, Self::Data, Self::Scripts, Self::Notes, Self::Timeline];

    fn bit(self) -> u8 {
        match self {
            Self::Settings => 1,
            Self::Data => 2,
            Self::Scripts => 4,
            Self::Notes => 8,
            Self::Timeline => 16,
        }
    }
}

/// A set of kinds; empty for an entry nothing undoes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct UndoKinds(u8);

impl UndoKinds {
    /// No kind.
    pub const NONE: Self = Self(0);

    /// Whether `kind` is one of them.
    pub fn has(self, kind: UndoKind) -> bool {
        self.0 & kind.bit() != 0
    }

    /// Whether there is none.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Each of them, in the order of [UndoKind::ALL].
    pub fn iter(self) -> impl Iterator<Item = UndoKind> {
        UndoKind::ALL.into_iter().filter(move |k| self.has(*k))
    }

    /// Whether an entry of these kinds is stepped over by `list`: there is one, and `list` has each.
    pub fn is_stepped_over_by(self, list: Self) -> bool {
        !self.is_empty() && self.0 & !list.0 == 0
    }

    fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl From<UndoKind> for UndoKinds {
    fn from(kind: UndoKind) -> Self {
        Self(kind.bit())
    }
}

impl FromIterator<UndoKind> for UndoKinds {
    fn from_iter<I: IntoIterator<Item = UndoKind>>(kinds: I) -> Self {
        kinds.into_iter().fold(Self::NONE, |all, k| all.or(k.into()))
    }
}

impl From<PathRoot> for UndoKind {
    fn from(root: PathRoot) -> Self {
        match root {
            PathRoot::Files | PathRoot::Data => Self::Data,
            PathRoot::Scripts => Self::Scripts,
            PathRoot::Settings => Self::Settings,
        }
    }
}

/// The undo or the redo a person makes next.
#[derive(Debug, Clone, PartialEq)]
pub struct UndoStep {
    /// The call that makes it.
    pub call: CallOwned,
    /// The entry whose change it takes back or brings back.
    pub edit: EntryRef,
    /// The newer entries in force it steps over, the newest first: edits, and for a redo undos too. Those of the kinds
    /// asked for, and those whose turn needs a run, bytes or a kept clock that a compact removed.
    pub stepped_over: Vec<EntryRef>,
}

/// Which entry last took each edit out of force or into it.
///
/// That entry's inverse is what takes the change back, not always the edit's own: a redo makes a cut again under
/// another name, or brings a value back over another one than the edit met.
#[derive(Debug, Clone, Default)]
pub(crate) struct Turns {
    /// By edit, the newest entry that turned it; none for an edit never undone
    newest: BTreeMap<EntryRef, EntryRef>,
    /// By entry that turned an edit, the entry whose inverse it applied
    applied: BTreeMap<EntryRef, EntryRef>,
}

impl Turns {
    /// The entry whose inverse turns `edit` now: `edit` itself until it is undone.
    pub(crate) fn last(&self, edit: EntryRef) -> EntryRef {
        self.newest.get(&edit).copied().unwrap_or(edit)
    }

    /// The entry whose inverse the undo, redo or revert at `at` applied; none where it applied none.
    pub(crate) fn applied_by(&self, at: EntryRef) -> Option<EntryRef> {
        self.applied.get(&at).copied()
    }

    /// The entry at `at` turned `edit`, by the inverse [Self::last] names.
    pub(crate) fn turn(&mut self, edit: EntryRef, at: EntryRef) {
        self.applied.insert(at, self.last(edit));
        self.newest.insert(edit, at);
    }
}

impl CallOwned {
    /// The kinds of what this call changes. None for a call nothing undoes, and for an undo, a redo or a revert, whose
    /// kinds are those of the entry they name ([ProjectModel::undo_kinds]).
    pub fn undo_kinds(&self) -> UndoKinds {
        match self {
            Self::Put(_)
            | Self::Withdraw(_)
            | Self::Cut(_)
            | Self::Keep(_)
            | Self::SetKeepRule(_)
            | Self::KeptStretch(_)
            | Self::HoldKept(_)
            | Self::DeleteRun(_)
            | Self::RestoreRun(_)
            | Self::Attach(_)
            | Self::Relink(_)
            | Self::Detach(_)
            | Self::PutMapSegment(_)
            | Self::DropMapSegment(_)
            | Self::Pin(_)
            | Self::Unpin(_)
            | Self::SetMirror(_)
            | Self::EndMirror(_)
            | Self::Reference(_)
            | Self::Dereference(_)
            | Self::Absorb(_) => UndoKind::Timeline.into(),
            Self::PutItem(item) => of_item(item).into(),
            Self::PutItems(p) => p.items.iter().map(|n| of_item(&n.item)).collect(),
            // what a delete took away is in the inverse
            Self::EditItems(_) => self.item_edits().iter().filter_map(of_edit).collect(),
            Self::ShowPuts(_) => {
                let items = self.item_edits().iter().filter_map(of_edit);
                items.chain(self.path_edits().iter().filter_map(of_path)).chain([UndoKind::Timeline]).collect()
            }
            Self::EditPaths(e) => e.edits.iter().filter_map(of_path).collect(),
            Self::DeleteItem(_)
            | Self::Began(_)
            | Self::TracksAdded(_)
            | Self::Abort(_)
            | Self::Closed(_)
            | Self::Recovered(_)
            | Self::Reopened(_)
            | Self::PruneTrack(_)
            | Self::Create(_)
            | Self::Opened(_)
            | Self::SavedAs(_)
            | Self::StoreTransaction(_)
            | Self::RestorePoint(_)
            | Self::Prune(_)
            | Self::Compact(_)
            | Self::MirrorFailed(_)
            | Self::Combine(_)
            | Self::Undo(_)
            | Self::Redo(_)
            | Self::Revert(_)
            | Self::Gap(_)
            | Self::DefineActor(_)
            | Self::PieceCut(_)
            | Self::Evicted(_)
            | Self::KeepRuleFrom(_)
            | Self::NotKept(_)
            | Self::Dropped(_)
            | Self::JudgeMarks(_)
            | Self::HeldInMemory(_)
            | Self::Need(_)
            | Self::GapFrom(_)
            | Self::PutBlob(_)
            | Self::DropBlobs(_)
            | Self::Unknown(_) => UndoKinds::NONE,
        }
    }
}

fn of_item(item: &UserItemOwned) -> UndoKind {
    if is_clip(&item.payload.ty) {
        UndoKind::Timeline
    } else {
        UndoKind::Notes
    }
}

fn of_edit(edit: &ItemEditOwned) -> Option<UndoKind> {
    match edit {
        ItemEditOwned::Put(item) => Some(of_item(item)),
        ItemEditOwned::Delete(_) | ItemEditOwned::Unknown(_) => None,
    }
}

fn of_path(edit: &PathEditOwned) -> Option<UndoKind> {
    PathRoot::of(edit.path()?).ok().map(UndoKind::from)
}

impl ProjectModel {
    /// The kinds of all that entry `at` changed: of its call and of what undoes it, which holds what it took away. Those
    /// of the edit an undo, a redo or a revert leads to. None for an entry this model does not hold,
    /// and for one nothing undoes.
    pub fn undo_kinds(&self, at: EntryRef) -> UndoKinds {
        let Some((call, inverse)) = self.edit_root(at).and_then(|root| self.call_and_inverse(root)) else {
            return UndoKinds::NONE;
        };
        if inverse.is_empty() {
            return UndoKinds::NONE;
        }
        inverse.iter().fold(call.undo_kinds(), |all, c| all.or(c.undo_kinds()))
    }

    /// The undo `actor` makes next where entries of the kinds in `over` are stepped over: of its newest edit in force
    /// that is not. With an empty list it is [Self::undo_next].
    ///
    /// An undo that needs what a compact removed is stepped over whatever `over` is: a run, or while they are missing the
    /// bytes or the clock of what it brings back. The latter still goes by the name of its edit, without them.
    /// Whether another goes is asked by applying it: a later entry that changed the same is named then
    /// ([Refusal::ChangedSince](crate::Refusal::ChangedSince)).
    pub fn undo_step(&self, actor: ActorId, over: UndoKinds) -> Option<UndoStep> {
        self.step((actor, Way::Undo, over)).as_deref().cloned()
    }

    /// The redo `actor` makes next where entries of the kinds in `over` are stepped over: of its newest undo in force
    /// that is not, made after its last edit in force that is not. With an empty list it is [Self::redo_next].
    ///
    /// A redo that needs what a compact removed is stepped over whatever `over` is, as for [Self::undo_step]. Its edit still
    /// ended the redo of what was undone before it: a compact offers no redo that there was not without it.
    pub fn redo_step(&self, actor: ActorId, over: UndoKinds) -> Option<UndoStep> {
        self.step((actor, Way::Redo, over)).as_deref().cloned()
    }

    /// The next step, kept until the model changes.
    pub(crate) fn step(&self, (actor, way, over): (ActorId, Way, UndoKinds)) -> Option<Arc<UndoStep>> {
        self.steps.step((actor, way, over), || match way {
            Way::Undo => self.find_undo(actor, over),
            Way::Redo => self.find_redo(actor, over),
        })
    }

    fn find_undo(&self, actor: ActorId, over: UndoKinds) -> Option<UndoStep> {
        let mut lost = LostSteps::of(self);
        let mut stepped_over = Vec::new();
        for at in self.edits_back(actor).filter(|at| self.is_edit(*at)) {
            if self.undo_kinds(at).is_stepped_over_by(over) || lost.is_lost(at) {
                stepped_over.push(at);
                continue;
            }
            return Some(UndoStep {
                call: CallOwned::Undo(Undo { of: at }),
                edit: self.edit_root(at)?,
                stepped_over,
            });
        }
        None
    }

    /// The edit of `actor` that the undo at `at` took out of force; a revert is one. None for another's, or one not held.
    fn undone_edit(&self, at: EntryRef, actor: ActorId) -> Option<EntryRef> {
        let mut x = at;
        while let CallOwned::Undo(Undo { of }) | CallOwned::Redo(Redo { of }) = self.call_of(x)? {
            x = *of;
        }
        Some(x).filter(|x| self.actor_of(*x) == Some(actor))
    }

    fn find_redo(&self, actor: ActorId, over: UndoKinds) -> Option<UndoStep> {
        let mut lost = LostSteps::of(self);
        let mut stepped_over = Vec::new();
        // the place of the newest edit whose redo is lost: it ended the redo of what was undone before it
        let mut ended = None;
        for at in self.edits_back(actor) {
            let is_undo = matches!(self.call_of(at), Some(CallOwned::Undo(_)));
            if !is_undo && !self.is_edit(at) {
                continue;
            }
            if self.undo_kinds(at).is_stepped_over_by(over) {
                stepped_over.push(at);
                continue;
            }
            if !is_undo || self.place_of(at) < ended {
                return None;
            }
            if lost.is_lost(at) {
                stepped_over.push(at);
                ended = ended.max(self.undone_edit(at, actor).and_then(|edit| self.place_of(edit)));
                continue;
            }
            return Some(UndoStep {
                call: CallOwned::Redo(Redo { of: at }),
                edit: self.edit_root(at)?,
                stepped_over,
            });
        }
        None
    }
}
