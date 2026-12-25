//! Where a comment change goes: a [CommentWriter] takes each [CommentWrite] the composer, the lane's card and the
//! panel ask for.
//!
//! The [Editor] is the writer of a host that holds the project: it makes each change as one entry of its actor, which
//! the actor's undo takes back. A host that follows a project another process writes implements the trait over that
//! process's commands instead: the change is sent, and the threads show it once the followed project holds it
//! ([Written::Sent]).

use eventfull_core::{ActorId, AnchorOwned, CommentOwned, DrawingOwned, EntryRef, ThreadState, UserItemOwned};
use eventfull_store::Store;

use super::CommentError;
use super::compose::fit_anchors;
use crate::edit::{EditAction, EditError, Editor};
use crate::{EditIntent, ItemChange, ItemVersion, typed};

/// A post as the view last read it: the item and the version it was read at.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadPost {
    /// The post: a thread's root with its anchors, or a reply with its parent.
    pub item: UserItemOwned,
    /// The version it was read at: a change by another actor since is a conflict.
    pub version: ItemVersion,
}

/// One change of the comments.
#[derive(Debug, Clone, PartialEq)]
pub enum CommentWrite {
    /// A new thread on these anchors, at most [ANCHORS_MAX](eventfull_core::ANCHORS_MAX). With drawings, one entry
    /// puts the root first ([EntryRef::item_id] 0 of the entry) and the drawings as its children.
    Post {
        /// Its anchors.
        anchors: Vec<AnchorOwned>,
        /// Its text, tags and state.
        comment: CommentOwned,
        /// The outline of the shape it was written on (TL-207), each drawing with its anchor; empty for none.
        drawings: Vec<(AnchorOwned, DrawingOwned)>,
    },
    /// A reply to the thread of `root`, with a change of the thread's state or none.
    Reply {
        /// The thread's root.
        root: EntryRef,
        /// The reply's text and its change of state.
        comment: CommentOwned,
    },
    /// A post's new text, tags and state.
    Edit {
        /// The post as read.
        post: ReadPost,
        /// What it says now.
        comment: CommentOwned,
    },
    /// Resolves or reopens the thread of `root` with an empty reply that sets `state`.
    SetState {
        /// The thread's root.
        root: EntryRef,
        /// The thread's new state.
        state: ThreadState,
    },
    /// Adds anchors to a thread: those of `more` its root lacks.
    Attach {
        /// The thread's root as read.
        root: ReadPost,
        /// The anchors to add, none the root holds already.
        more: Vec<AnchorOwned>,
    },
    /// Removes anchor `index` from a thread.
    Detach {
        /// The thread's root as read.
        root: ReadPost,
        /// The anchor's index among the root's anchors.
        index: usize,
    },
    /// Deletes a post: a root takes its replies and drawings with it.
    Delete {
        /// The post as read.
        post: ReadPost,
    },
    /// Takes back the writer's newest change.
    Undo,
    /// Makes the writer's newest undone change again.
    Redo,
}

/// What a writer did with a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// The project holds it as this entry.
    Made(EntryRef),
    /// It went to the process that writes the project; the threads show it once the followed project holds it.
    Sent,
}

impl Written {
    /// The entry the project holds it as; none for a change sent.
    pub fn made(self) -> Option<EntryRef> {
        match self {
            Self::Made(at) => Some(at),
            Self::Sent => None,
        }
    }
}

/// Takes the changes of the comments: the composer's posts, resolves, deletes, attaches and detaches, and their undo.
pub trait CommentWriter: Send {
    /// The actor the changes are made as.
    fn actor(&self) -> ActorId;

    /// Makes or sends `write`, `store` the project as the view read it.
    ///
    /// # Errors
    ///
    /// What the writer refused: a conflict, a limit, nothing to undo, or a refusal of the writing process.
    fn write(&mut self, store: &Store, write: CommentWrite) -> Result<Written, CommentError>;
}

impl CommentWriter for Editor {
    fn actor(&self) -> ActorId {
        Self::actor(self).id
    }

    fn write(&mut self, store: &Store, write: CommentWrite) -> Result<Written, CommentError> {
        let replace = |read: ReadPost, with: UserItemOwned| EditIntent::Replace { read_at: read.version, item: read.item, with };
        let intent = match write {
            CommentWrite::Undo => return Ok(Written::Made(self.run(store, EditAction::Undo)?)),
            CommentWrite::Redo => return Ok(Written::Made(self.run(store, EditAction::Redo)?)),
            CommentWrite::Post { anchors, comment, drawings } if drawings.is_empty() => EditIntent::Post { anchors, parent: None, comment },
            CommentWrite::Post { anchors, comment, drawings } => posted_with(anchors, &comment, drawings)?,
            CommentWrite::Reply { root, comment } => EditIntent::Post { anchors: Vec::new(), parent: Some(root), comment },
            CommentWrite::SetState { root, state } => {
                let comment = CommentOwned { text: String::new(), tags: Vec::new(), state: Some(state) };
                EditIntent::Post { anchors: Vec::new(), parent: Some(root), comment }
            }
            CommentWrite::Edit { post, comment } => {
                let payload = typed("Comment", &comment).map_err(EditError::Intent)?;
                let with = UserItemOwned { payload, ..post.item.clone() };
                replace(post, with)
            }
            CommentWrite::Attach { root, more } => {
                let mut anchors = root.item.anchors.clone();
                anchors.extend(more.into_iter().filter(|a| !root.item.anchors.contains(a)));
                fit_anchors(&mut anchors)?;
                let with = UserItemOwned { anchors, ..root.item.clone() };
                replace(root, with)
            }
            CommentWrite::Detach { root, index } => {
                if index >= root.item.anchors.len() {
                    return Err(CommentError::NoMark);
                }
                let mut with = root.item.clone();
                with.anchors.remove(index);
                replace(root, with)
            }
            CommentWrite::Delete { post } => EditIntent::Delete { read_at: post.version, item: post.item },
        };
        Ok(Written::Made(self.run(store, EditAction::Intent(intent))?))
    }
}

/// A new thread's root on `anchors` saying `comment`, with `drawings` as its children: one entry, the root first.
fn posted_with(
    anchors: Vec<AnchorOwned>,
    comment: &CommentOwned,
    drawings: Vec<(AnchorOwned, DrawingOwned)>,
) -> Result<EditIntent, EditError> {
    let root = ItemChange::placeholder(0);
    let item = |id, anchors, parent, payload| UserItemOwned {
        id,
        anchors,
        parent,
        payload,
        based_on: None,
        attachments: Vec::new(),
    };
    let mut changes = vec![ItemChange::New(item(
        root,
        anchors,
        None,
        typed("Comment", comment).map_err(EditError::Intent)?,
    ))];
    for ((anchor, drawing), k) in drawings.into_iter().zip(1_u64..) {
        let payload = typed("Drawing", &drawing).map_err(EditError::Intent)?;
        changes.push(ItemChange::New(item(ItemChange::placeholder(k), vec![anchor], Some(root), payload)));
    }
    Ok(EditIntent::Items { changes })
}
