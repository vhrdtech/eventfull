//! The composer: a draft of a new thread anchored to the view's selection, of a reply or of an edit, posted through
//! the host's [CommentWriter]; resolve, reopen, delete, attach and detach the same way.
//!
//! A new thread's anchors come from the selection: selected items grouped by run and track, consecutive ordinals one
//! [OnOwned::Items] anchor on the track's clock; a range over some tracks one [OnOwned::Track] anchor per track,
//! mapped onto the track's clock; a range over every track one [OnOwned::Time] anchor on the view's clock. With
//! nothing selected, the hovered item, else the cursor. Past [ANCHORS_MAX], the item anchors of one track merge into
//! one anchor on the track over their hull, and the draft says so. A selection drawn as a shape (TL-207) also keeps its
//! outline: one drawing a piece, posted as the root's children in the same entry, which show when the thread is
//! focused.

use core::fmt;

use eventfull_core::{
    ANCHORS_MAX, AnchorOwned, ClockKey, CommentOwned, DrawingOwned, EntryRef, ItemRef, OnOwned, Place, TAG_BYTES_MAX, TAGS_MAX,
    TEXT_BYTES_MAX, ThreadState, TrackId, UserItemOwned,
};
use eventfull_store::Store;
use eventfull_time::{Tick, TickSpan};

use super::write::{CommentWrite, CommentWriter, ReadPost, Written};
use super::{AnchorEnv, CommentError, CommentView};
use crate::edit::EditError;
use crate::selection::Selection;
use crate::state::ViewState;
use crate::{ItemVersion, typed};

/// What a draft becomes when posted.
#[derive(Debug, Clone, PartialEq)]
pub enum DraftOf {
    /// A new thread on these anchors, which chips show and a person may remove before posting.
    Thread {
        /// Its anchors, at most [ANCHORS_MAX].
        anchors: Vec<AnchorOwned>,
        /// Whether item anchors were merged into track anchors to stay within [ANCHORS_MAX].
        merged: bool,
        /// The selection's shape as drawings, each with its anchor ([Shape::drawings](crate::shape::Shape::drawings));
        /// empty for a selection that is no shape.
        drawings: Vec<(AnchorOwned, DrawingOwned)>,
    },
    /// A reply to the thread of this root.
    Reply {
        /// The thread's root.
        root: EntryRef,
    },
    /// An edit of a post, made at the version it was read at: a change by another actor meanwhile is a conflict.
    Edit {
        /// The version the post was read at.
        read_at: ItemVersion,
        /// The post as read.
        item: Box<UserItemOwned>,
    },
}

/// The composer's draft: what it becomes, its text, tags and change of the thread's state.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// What it becomes.
    pub of: DraftOf,
    /// Plain text, `#tag`, `@name` and `[n]` recognised.
    pub text: String,
    /// A root's tags; the text's `#tag` words join them when posted. Ignored on a reply.
    pub tags: Vec<String>,
    /// A change of the thread's state posted with it: "reply and resolve".
    pub state: Option<ThreadState>,
}

/// A limit a draft is past, as the project would refuse it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentLimit {
    /// The text is longer than [TEXT_BYTES_MAX] bytes.
    TextBytes,
    /// More than [TAGS_MAX] tags.
    Tags,
    /// A tag is longer than [TAG_BYTES_MAX] bytes.
    TagBytes,
    /// More than [ANCHORS_MAX] anchors, after merging each track's item anchors.
    Anchors,
    /// No text and no change of state: nothing to post.
    Empty,
}

impl fmt::Display for CommentLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TextBytes => write!(f, "a comment holds at most {TEXT_BYTES_MAX} bytes of text"),
            Self::Tags => write!(f, "a thread has at most {TAGS_MAX} tags"),
            Self::TagBytes => write!(f, "a tag is at most {TAG_BYTES_MAX} bytes"),
            Self::Anchors => write!(f, "a thread has at most {ANCHORS_MAX} anchors"),
            Self::Empty => write!(f, "the comment is empty"),
        }
    }
}

/// The `#tag` words of `text`, without the `#`, in order, each once: a `#` at a word's start followed by letters,
/// digits, `_` or `-`.
pub fn tags_of(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let mut prev = None;
    for (at, c) in text.char_indices() {
        if c == '#' && prev.is_none_or(|p: char| p.is_whitespace() || p == '(') {
            let rest = &text[at + 1..];
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).unwrap_or(rest.len());
            let tag = &rest[..end];
            if !tag.is_empty() && !tags.iter().any(|t| t == tag) {
                tags.push(tag.to_owned());
            }
        }
        prev = Some(c);
    }
    tags
}

impl Draft {
    /// Whether it posts a thread's root: a new thread, or an edit of a root.
    fn is_root(&self) -> bool {
        match &self.of {
            DraftOf::Thread { .. } => true,
            DraftOf::Reply { .. } => false,
            DraftOf::Edit { item, .. } => item.parent.is_none(),
        }
    }

    /// The comment it posts: a root's tags and its text's `#tag` words merged.
    ///
    /// # Errors
    ///
    /// The limit it is past.
    pub fn comment(&self) -> Result<CommentOwned, CommentLimit> {
        if self.text.trim().is_empty() && self.state.is_none() {
            return Err(CommentLimit::Empty);
        }
        if self.text.len() > TEXT_BYTES_MAX {
            return Err(CommentLimit::TextBytes);
        }
        let mut tags = Vec::new();
        if self.is_root() {
            for t in self.tags.iter().cloned().chain(tags_of(&self.text)) {
                if !tags.contains(&t) {
                    tags.push(t);
                }
            }
        }
        if tags.len() > TAGS_MAX {
            return Err(CommentLimit::Tags);
        }
        if tags.iter().any(|t| t.len() > TAG_BYTES_MAX) {
            return Err(CommentLimit::TagBytes);
        }
        Ok(CommentOwned { text: self.text.clone(), tags, state: self.state })
    }
}

/// `span` as a place: an instant at its start, else the span.
fn place_of(span: TickSpan) -> Place {
    if span.is_instant() {
        Place::At(span.start())
    } else {
        Place::Span(span)
    }
}

/// The span of `place`; none for a newer writer's place.
fn span_of(place: Place) -> Option<TickSpan> {
    match place {
        Place::At(t) => TickSpan::new(t, t),
        Place::Span(s) => Some(s),
        Place::Unknown(_) => None,
    }
}

/// What a new thread is anchored to: the view's selection, else the hovered item, else the cursor.
struct Target<'a> {
    selection: &'a Selection,
    hover: Option<ItemRef>,
    cursor: Option<Tick>,
}

/// The anchors of `target`, `clock` the view's reference clock; true when item anchors merged to stay within
/// [ANCHORS_MAX].
fn anchors_of(target: &Target<'_>, clock: ClockKey, env: &dyn AnchorEnv) -> Result<(Vec<AnchorOwned>, bool), CommentError> {
    let sel = target.selection;
    let mut anchors = items_anchors(sel.items(), env)?;
    if let Some(range) = sel.range() {
        match sel.tracks() {
            None => anchors.push(AnchorOwned { clock, place: place_of(range), on: OnOwned::Time, run: None }),
            Some(tracks) => {
                for &track in tracks {
                    let on = env.track_clock(track).ok_or(CommentError::NoMap(track))?;
                    let span = if on == clock { Some(range) } else { env.map(range, clock, on) };
                    let span = span.ok_or(CommentError::NoMap(track))?;
                    anchors.push(AnchorOwned {
                        clock: on,
                        place: place_of(span),
                        on: OnOwned::Track(track),
                        run: None,
                    });
                }
            }
        }
    }
    if sel.is_empty() {
        if let Some(item) = target.hover {
            anchors = items_anchors(&[item], env)?;
        } else if let Some(t) = target.cursor {
            anchors.push(AnchorOwned { clock, place: Place::At(t), on: OnOwned::Time, run: None });
        } else {
            return Err(CommentError::NothingToAnchor);
        }
    }
    let merged = fit_anchors(&mut anchors)?;
    Ok((anchors, merged))
}

/// `items` as one anchor per run of consecutive ordinals of one run and track, on the track's clock.
fn items_anchors(items: &[ItemRef], env: &dyn AnchorEnv) -> Result<Vec<AnchorOwned>, CommentError> {
    let mut items = items.to_vec();
    items.sort_unstable();
    items.dedup();
    let next = |a: &ItemRef, b: &ItemRef| a.run == b.run && a.track == b.track && a.ordinal.checked_add(1) == Some(b.ordinal);
    let mut anchors = Vec::new();
    for group in items.chunk_by(next) {
        let (Some(&first), Some(&last)) = (group.first(), group.last()) else {
            continue;
        };
        let clock = env.track_clock(first.track).ok_or(CommentError::Unknown(first))?;
        let a = env.item_span(&first).ok_or(CommentError::Unknown(first))?;
        let b = env.item_span(&last).ok_or(CommentError::Unknown(last))?;
        anchors.push(AnchorOwned {
            clock,
            place: place_of(a.hull(b)),
            on: OnOwned::Items {
                first,
                count: last.ordinal - first.ordinal + 1,
                field: String::new(),
            },
            run: None,
        });
    }
    Ok(anchors)
}

/// Merges the item anchors of one track at a time into one anchor on the track over their hull, the track with the
/// most first, until at most [ANCHORS_MAX] remain; true when it merged.
pub(super) fn fit_anchors(anchors: &mut Vec<AnchorOwned>) -> Result<bool, CommentError> {
    let mut merged = false;
    while anchors.len() > ANCHORS_MAX {
        let items_on = |t: TrackId, a: &AnchorOwned| matches!(a.on, OnOwned::Items { first, .. } if first.track == t);
        let mut tracks: Vec<TrackId> = anchors.iter().filter_map(|a| a.on.item().map(|i| i.track)).collect();
        tracks.sort_unstable();
        let most = tracks.chunk_by(|a, b| a == b).filter(|c| c.len() > 1).max_by_key(|c| c.len());
        let track = most.and_then(|c| c.first().copied()).ok_or(CommentError::Limit(CommentLimit::Anchors))?;
        let hull = anchors
            .iter()
            .filter(|a| items_on(track, a))
            .filter_map(|a| span_of(a.place))
            .reduce(TickSpan::hull);
        let mut kept = Vec::with_capacity(anchors.len());
        let mut first = true;
        for a in anchors.drain(..) {
            if !items_on(track, &a) {
                kept.push(a);
            } else if first {
                // the merged anchor takes the place of the track's first item anchor
                first = false;
                let place = hull.map_or(a.place, place_of);
                kept.push(AnchorOwned { clock: a.clock, place, on: OnOwned::Track(track), run: a.run });
            }
        }
        *anchors = kept;
        merged = true;
    }
    Ok(merged)
}

impl CommentView {
    /// Opens the composer on a new thread anchored to `view`'s selection, else its hovered item, else its cursor, its
    /// tags the filter's tag. A draft of a new thread closed unposted on the same anchors opens again.
    ///
    /// # Errors
    ///
    /// Nothing to anchor to, an item that does not read, a range that does not map onto a track's clock, or more
    /// anchors than [ANCHORS_MAX] after merging.
    pub fn compose(&mut self, view: &ViewState, env: &dyn AnchorEnv) -> Result<&mut Draft, CommentError> {
        let target = Target {
            selection: view.selection(),
            hover: view.hover(),
            cursor: view.cursor(),
        };
        let (anchors, merged) = anchors_of(&target, self.clock, env)?;
        let drawings = view.selection().shape().map(|s| s.drawings(self.clock)).unwrap_or_default();
        let of = DraftOf::Thread { anchors, merged, drawings };
        let tags = self.filter.threads.tag.iter().cloned().collect();
        Ok(self.open(Draft { of, text: String::new(), tags, state: None }))
    }

    /// Opens the composer on a reply to the thread of `root`; a reply to it closed unposted opens again.
    ///
    /// # Errors
    ///
    /// [CommentError::NoThread] when the view does not show it.
    pub fn compose_reply(&mut self, root: EntryRef) -> Result<&mut Draft, CommentError> {
        self.thread(root).ok_or(CommentError::NoThread(root))?;
        let of = DraftOf::Reply { root };
        Ok(self.open(Draft { of, text: String::new(), tags: Vec::new(), state: None }))
    }

    /// Opens the composer on an edit of post `id`, a root or a reply, from its text, tags and state as read.
    ///
    /// # Errors
    ///
    /// [CommentError::NoThread] when the view shows no such post.
    pub fn compose_edit(&mut self, id: EntryRef) -> Result<&mut Draft, CommentError> {
        let (ReadPost { item, version }, comment) = self.read_comment(id)?;
        let of = DraftOf::Edit { read_at: version, item: Box::new(item) };
        Ok(self.open(Draft { of, text: comment.text, tags: comment.tags, state: comment.state }))
    }

    /// `draft` open in the composer, or the kept draft of the same thing.
    fn open(&mut self, draft: Draft) -> &mut Draft {
        let kept = self.kept.take().filter(|k| k.of == draft.of);
        self.draft.insert(kept.unwrap_or(draft))
    }

    /// The draft open in the composer.
    pub fn draft(&self) -> Option<&Draft> {
        self.draft.as_ref()
    }

    /// The draft open in the composer, to write.
    pub fn draft_mut(&mut self) -> Option<&mut Draft> {
        self.draft.as_mut()
    }

    /// Removes anchor `index` of a new thread's draft, as a chip's close does; false when there is no such anchor.
    pub fn remove_anchor(&mut self, index: usize) -> bool {
        match &mut self.draft {
            Some(Draft { of: DraftOf::Thread { anchors, .. }, .. }) if index < anchors.len() => {
                anchors.remove(index);
                true
            }
            _ => false,
        }
    }

    /// Closes the composer, keeping the draft: composing the same thing again opens it.
    pub fn cancel(&mut self) {
        if let Some(d) = self.draft.take() {
            self.kept = Some(d);
        }
    }

    /// Closes the composer and drops the draft.
    pub fn discard(&mut self) {
        self.draft = None;
    }

    /// Posts the draft through `writer` and closes the composer; a new thread the project holds at once is focused. The
    /// draft stays open when nothing was posted.
    ///
    /// # Errors
    ///
    /// [CommentError::NoDraft], [CommentError::Limit] for a draft past a limit, else what the writer refused: an
    /// edit of a post another actor changed meanwhile is kept as the editor's conflict.
    pub fn post(&mut self, writer: &mut dyn CommentWriter, store: &Store) -> Result<Written, CommentError> {
        let draft = self.draft.as_ref().ok_or(CommentError::NoDraft)?;
        let comment = draft.comment().map_err(CommentError::Limit)?;
        let write = match &draft.of {
            DraftOf::Thread { anchors, drawings, .. } => {
                if anchors.len() > ANCHORS_MAX {
                    return Err(CommentError::Limit(CommentLimit::Anchors));
                }
                CommentWrite::Post { anchors: anchors.clone(), comment, drawings: drawings.clone() }
            }
            DraftOf::Reply { root } => CommentWrite::Reply { root: *root, comment },
            DraftOf::Edit { read_at, item } => {
                let post = ReadPost { item: UserItemOwned::clone(item), version: *read_at };
                CommentWrite::Edit { post, comment }
            }
        };
        let new_thread = match &draft.of {
            DraftOf::Thread { drawings, .. } => Some(!drawings.is_empty()),
            _ => None,
        };
        let written = self.write(writer, store, write)?;
        self.draft = None;
        if let (Some(drawn), Written::Made(at)) = (new_thread, written) {
            // with drawings the root is the entry's first item ([CommentWrite::Post])
            let root = if drawn { at.item_id(0) } else { Some(at) };
            self.focus = root.map(|root| super::focus::Focus { root, hot: None });
        }
        Ok(written)
    }

    /// Resolves or reopens the thread of `root` with an empty reply that sets `state`: one entry.
    ///
    /// # Errors
    ///
    /// [CommentError::NoThread] when the view does not show it, else what the writer refused.
    pub fn set_state(
        &mut self,
        root: EntryRef,
        state: ThreadState,
        writer: &mut dyn CommentWriter,
        store: &Store,
    ) -> Result<Written, CommentError> {
        self.thread(root).ok_or(CommentError::NoThread(root))?;
        self.write(writer, store, CommentWrite::SetState { root, state })
    }

    /// Deletes post `id` at the version read: a root takes its replies and drawings with it, in one entry.
    ///
    /// # Errors
    ///
    /// [CommentError::NoThread] when the view shows no such post, else what the writer refused.
    pub fn delete(&mut self, id: EntryRef, writer: &mut dyn CommentWriter, store: &Store) -> Result<Written, CommentError> {
        let post = self.read_post(id)?;
        self.write(writer, store, CommentWrite::Delete { post })
    }

    /// Adds the anchors of `view`'s selection to the thread of `root`, those it has already left out, merged to stay
    /// within [ANCHORS_MAX]: one edit of the root.
    ///
    /// # Errors
    ///
    /// As [CommentView::compose], and what the writer refused.
    pub fn attach(
        &mut self,
        root: EntryRef,
        view: &ViewState,
        env: &dyn AnchorEnv,
        writer: &mut dyn CommentWriter,
        store: &Store,
    ) -> Result<Written, CommentError> {
        let read = self.read_post(root)?;
        let target = Target {
            selection: view.selection(),
            hover: view.hover(),
            cursor: view.cursor(),
        };
        let (more, _) = anchors_of(&target, self.clock, env)?;
        let names = store.clock_names();
        let more = more.into_iter().map(|a| names.saved_anchor(a));
        let more: Vec<AnchorOwned> = more.filter(|a| !read.item.anchors.contains(a)).collect();
        self.write(writer, store, CommentWrite::Attach { root: read, more })
    }

    /// Removes anchor `index` from the thread of `root`: one edit of the root.
    ///
    /// # Errors
    ///
    /// [CommentError::NoMark] for no such anchor, else as [CommentView::attach].
    pub fn detach(&mut self, root: EntryRef, index: usize, writer: &mut dyn CommentWriter, store: &Store) -> Result<Written, CommentError> {
        let read = self.read_post(root)?;
        if index >= read.item.anchors.len() {
            return Err(CommentError::NoMark);
        }
        self.write(writer, store, CommentWrite::Detach { root: read, index })
    }

    /// Hands `write` to `writer`: a change made past the composer, such as a reply from a panel's own text box. The
    /// threads read again at the next refresh.
    ///
    /// # Errors
    ///
    /// What the writer refused.
    pub fn write(&mut self, writer: &mut dyn CommentWriter, store: &Store, mut write: CommentWrite) -> Result<Written, CommentError> {
        if let CommentWrite::Post { anchors, drawings, .. } = &mut write {
            // the writer may send them to a process with other names for the clocks
            let names = store.clock_names();
            for a in anchors.iter_mut().chain(drawings.iter_mut().map(|(a, _)| a)) {
                *a = names.saved_anchor(a.clone());
            }
        }
        let written = writer.write(store, write)?;
        self.read = None;
        Ok(written)
    }

    /// Post `id` as last read: a thread's root or a reply.
    fn read_post(&self, id: EntryRef) -> Result<ReadPost, CommentError> {
        Ok(self.read_comment(id)?.0)
    }

    /// Post `id` as last read, with its comment.
    fn read_comment(&self, id: EntryRef) -> Result<(ReadPost, CommentOwned), CommentError> {
        for t in &self.threads {
            let thread = t.thread();
            let Some(post) = thread.posts().find(|p| p.id == id) else {
                continue;
            };
            let root = id == thread.root.id;
            let payload = typed("Comment", &post.comment).map_err(EditError::Intent)?;
            let item = UserItemOwned {
                id,
                anchors: if root { thread.anchors.clone() } else { Vec::new() },
                parent: (!root).then_some(thread.root.id),
                payload,
                based_on: None,
                attachments: Vec::new(),
            };
            let version = ItemVersion(post.edited.as_ref().map_or(post.made, |e| e.version));
            return Ok((ReadPost { item, version }, post.comment.clone()));
        }
        Err(CommentError::NoThread(id))
    }
}
