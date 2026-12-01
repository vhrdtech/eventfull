//! Conflicts shown in place: an edit made on an item another actor changed or took away since it was read.

use eventfull_core::{ActorId, EntryRef, ProjectModel, UserItemOwned};

use crate::{EditIntent, IntentError, ItemVersion};

/// An edit that met another actor's change, kept until a person picks.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "a few are held at a time, by a person's edits")]
pub enum Conflict {
    /// The item was changed since it was read: both versions to pick from.
    Edited {
        /// The item as the edit would have made it; none for a delete.
        mine: Option<UserItemOwned>,
        /// The item as it is now.
        theirs: UserItemOwned,
        /// The entry that made it so, and its actor.
        at: EntryRef,
        /// Who made it.
        by: Option<ActorId>,
    },
    /// The item was taken away since it was read: "deleted by X", with a revert.
    Deleted {
        /// The item as the edit would have made it; none for a delete.
        mine: Option<UserItemOwned>,
        /// The item's id.
        item: EntryRef,
        /// The entry that took it away, which a revert takes back.
        gone_by: EntryRef,
        /// Who made it.
        by: Option<ActorId>,
    },
}

/// What a person picks in a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Their own edit: put over the other version, or the item brought back and the edit made on it.
    Mine,
    /// The other actor's version, or the delete, as it stands.
    Theirs,
}

/// One step a resolved conflict makes, in order.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "a few are held at a time, by a person's edits")]
pub enum Resolve {
    /// Revert this entry: a delete, or the undo that took a put back.
    Revert(EntryRef),
    /// Put this item over whatever version is there.
    Put(UserItemOwned),
    /// Delete this item at whatever version it is.
    Delete(EntryRef),
}

impl Conflict {
    /// The conflict `intent` met, from the error it was refused with and the project as it is; none for an error
    /// that is not a conflict.
    pub fn of(intent: &EditIntent, error: &IntentError, model: &ProjectModel) -> Option<Self> {
        let mine = intent.intended();
        match *error {
            IntentError::Stale { item, now, .. } => {
                let theirs = model.state.items.get(&item)?.clone();
                Some(Self::Edited { mine, theirs, at: now.0, by: model.actor_of(now.0) })
            }
            IntentError::Gone { item } => {
                let gone_by = model.item_gone_by(item)?;
                Some(Self::Deleted { mine, item, gone_by, by: model.actor_of(gone_by) })
            }
            _ => None,
        }
    }

    /// The item it is about.
    pub fn item(&self) -> EntryRef {
        match self {
            Self::Edited { theirs, .. } => theirs.id,
            Self::Deleted { item, .. } => *item,
        }
    }

    /// Who made the other change.
    pub fn by(&self) -> Option<ActorId> {
        match self {
            Self::Edited { by, .. } | Self::Deleted { by, .. } => *by,
        }
    }

    /// The steps `pick` makes, in order; none to keep things as they stand.
    pub fn resolve(&self, pick: Pick) -> Vec<Resolve> {
        match (self, pick) {
            (_, Pick::Theirs) => Vec::new(),
            (Self::Edited { mine: Some(mine), .. }, Pick::Mine) => vec![Resolve::Put(mine.clone())],
            (Self::Edited { mine: None, theirs, .. }, Pick::Mine) => vec![Resolve::Delete(theirs.id)],
            (Self::Deleted { mine, gone_by, .. }, Pick::Mine) => {
                let mut steps = vec![Resolve::Revert(*gone_by)];
                steps.extend(mine.clone().map(Resolve::Put));
                steps
            }
        }
    }
}

impl EditIntent {
    /// The item this intent puts, as it would be: of a move, a resize or a replace; none for a new item or a delete.
    pub fn intended(&self) -> Option<UserItemOwned> {
        let (item, read_at) = match self {
            Self::Move { item, read_at, .. } | Self::Resize { item, read_at, .. } | Self::Replace { item, read_at, .. } => (item, *read_at),
            _ => return None,
        };
        let at = |_| Some::<ItemVersion>(read_at);
        match self.call(item.id, &at).ok()?.0 {
            eventfull_core::CallOwned::PutItem(item) => Some(item),
            _ => None,
        }
    }
}
