//! Comment threads (MRK-5) as the project's model holds them, and anchors (MRK-7) resolved on a timeline.
//!
//! A thread is a root [Comment](eventfull_core::Comment) (a user item with no parent) and its children: the replies,
//! which are comments too, and drawings, which are any other payload. Each post's author is the actor of the entry
//! that made it, named by the newest [DefineActor](eventfull_core::Call::DefineActor) of that actor. A thread's state
//! is the newest state set among its root and replies, in project-track order.
//!
//! An anchor resolves on a [Timeline] to its place on its own clock, its track, and the items it names while a shown
//! layer holds them. When they are not shown it says why: another run shows there (a rerun), or what it names is
//! gone. Mapping the place to a view's clock is the view's; [ViewClock] only tells whether a map exists.

use eventfull_core::{
    ActorId, AnchorOwned, CallOwned, CommentOwned, EntryRef, ItemEditOwned, ItemRef, OnOwned, Place, ProjectModel, RunId, ThreadState,
    Tick, TickSpan, TrackId, UserItemOwned,
};
use eventfull_time::ClockKey;

use crate::StoreError;
use crate::catalogue::Tracks;
use crate::project::ProjectFile;
use crate::store::Store;
use crate::timeline::{Missing, Timeline, TrackState};

/// Who made a post or an edit: the actor, and its name when the project defines it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub id: ActorId,
    /// The name its newest definition gives; none for an actor never defined.
    pub name: Option<String>,
}

/// The newest edit of a post, made after the entry that posted it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub by: Author,
    /// The wall time of the edit's entry.
    pub wall: Tick,
    /// The edit's entry: the post's version, which an edit of it must name.
    pub version: EntryRef,
}

/// One comment of a thread: its root or a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    /// The user item's id.
    pub id: EntryRef,
    /// The entry that posted it: [Post::id] itself, but for an item a
    /// [PutItems](eventfull_core::Call::PutItems) put.
    pub made: EntryRef,
    pub comment: CommentOwned,
    /// The actor of the entry that posted it.
    pub author: Author,
    /// The wall time of the entry that posted it.
    pub wall: Tick,
    /// Who wrote it first, where [Post::author] only put it: an imported comment.
    pub credit: Option<String>,
    /// None for a post as it was first written.
    pub edited: Option<Edited>,
}

impl Post {
    /// The name to show: [Post::credit], else the author's; none for an actor never defined.
    pub fn byline(&self) -> Option<&str> {
        self.credit.as_deref().or(self.author.name.as_deref())
    }
}

/// One version of a post: what an entry in force put.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    /// The entry that put it: the post's id for the first version.
    pub version: EntryRef,
    pub comment: CommentOwned,
    /// The actor of that entry.
    pub by: Author,
    /// The wall time of that entry.
    pub wall: Tick,
}

/// A thread as the project holds it now.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub root: Post,
    /// What the thread is about: the root's anchors.
    pub anchors: Vec<AnchorOwned>,
    /// In the order posted: by [Post::made], then id.
    pub replies: Vec<Post>,
    /// The root's children that are no comments: drawings made for the thread, an application's own items.
    pub drawings: Vec<UserItemOwned>,
    /// The newest state set by the root or a reply; none for a thread never resolved.
    pub state: Option<ThreadState>,
}

impl Thread {
    /// Whether its newest state change resolved it.
    pub fn is_resolved(&self) -> bool {
        self.state == Some(ThreadState::Resolved)
    }

    /// The root and the replies, in project-track order.
    pub fn posts(&self) -> impl Iterator<Item = &Post> {
        core::iter::once(&self.root).chain(&self.replies)
    }
}

/// Whether a thread is open or resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Openness {
    /// Never resolved, or reopened since.
    Open,
    Resolved,
}

/// What a thread's anchors point into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// A stretch or items of the track.
    Track(TrackId),
    /// Items of the run.
    Run(RunId),
}

/// Which threads a read gives; the default gives every thread. Each field set narrows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadFilter {
    pub state: Option<Openness>,
    /// Threads whose root this actor posted.
    pub author: Option<ActorId>,
    /// Threads whose root has this tag.
    pub tag: Option<String>,
    /// Threads with a post whose text holds this, letter case ignored.
    pub text: Option<String>,
    /// Threads with an anchor into this.
    pub on: Option<Scope>,
}

impl ThreadFilter {
    fn passes(&self, t: &Thread) -> bool {
        let open = match self.state {
            None => true,
            Some(Openness::Resolved) => t.is_resolved(),
            Some(Openness::Open) => !t.is_resolved(),
        };
        let text = self.text.as_ref().map(|s| s.to_lowercase());
        open && self.author.is_none_or(|a| t.root.author.id == a)
            && self.tag.as_ref().is_none_or(|tag| t.root.comment.tags.contains(tag))
            && text.is_none_or(|s| t.posts().any(|p| p.comment.text.to_lowercase().contains(&s)))
            && self.on.is_none_or(|on| t.anchors.iter().any(|a| into(&a.on, on)))
    }
}

/// Whether an anchor on `on` points into `scope`.
fn into(on: &OnOwned, scope: Scope) -> bool {
    match scope {
        Scope::Track(track) => on.track() == Some(track),
        Scope::Run(run) => on.item().is_some_and(|i| i.run == run),
    }
}

impl ProjectFile {
    /// The threads `filter` passes, in the order their roots were posted.
    pub fn threads(&self, filter: &ThreadFilter) -> Vec<Thread> {
        self.inner().with_model(|m| {
            let roots = m.state.items.values().filter(|i| i.parent.is_none());
            let mut out: Vec<Thread> = roots.filter_map(|i| thread(m, i)).filter(|t| filter.passes(t)).collect();
            out.sort_by_key(|t| (t.root.made, t.root.id));
            out
        })
    }

    /// The thread whose root is `root`; none when the project holds no such comment, or it is a reply.
    pub fn thread(&self, root: EntryRef) -> Option<Thread> {
        self.inner()
            .with_model(|m| m.state.items.get(&root).filter(|i| i.parent.is_none()).and_then(|i| thread(m, i)))
    }

    /// The name of actor `id` its newest definition gives; none for an actor never defined.
    pub fn actor_name(&self, id: ActorId) -> Option<String> {
        self.inner().with_model(|m| m.actor_name(id).map(str::to_owned))
    }

    /// Every version of comment `id` in force, oldest first, the newest the post as it reads now: the entry that posted
    /// it, then each edit not undone. Empty for an id that holds no comment now.
    pub fn post_history(&self, id: EntryRef) -> Vec<Revision> {
        self.inner().with_model(|m| {
            if m.state.items.get(&id).is_none_or(|i| i.comment().is_none()) {
                return Vec::new();
            }
            let puts = m.item_entries(id).iter().copied().filter(|at| m.in_force(*at));
            puts.filter_map(|at| {
                let comment = decoded(put_by(m.call_of(at)?, id)?)?;
                Some(Revision { version: at, comment, by: author(m, at), wall: wall(m, at) })
            })
            .collect()
        })
    }
}

/// Item `id` as `call` puts it; none for a call that puts it not.
fn put_by(call: &CallOwned, id: EntryRef) -> Option<&UserItemOwned> {
    match call {
        CallOwned::PutItem(item) => (item.id == id).then_some(item),
        CallOwned::PutItems(batch) => batch.items.iter().map(|n| &n.item).find(|item| item.id == id),
        CallOwned::EditItems(edit) => edit.edits.iter().rev().find_map(|e| match e {
            ItemEditOwned::Put(item) if item.id == id => Some(item),
            _ => None,
        }),
        _ => None,
    }
}

/// The thread `root` starts; none when it holds no comment.
fn thread(m: &ProjectModel, root: &UserItemOwned) -> Option<Thread> {
    let comment = decoded(root)?;
    let mut replies = Vec::new();
    let mut drawings = Vec::new();
    for child in m.children(root.id) {
        let item = m.state.items.get(&child).expect("the model's children index names only items it holds");
        match decoded(item) {
            Some(c) => replies.push(post(m, item.id, c)),
            None => drawings.push(item.clone()),
        }
    }
    replies.sort_by_key(|p| (p.made, p.id));
    let anchors = root.anchors.clone();
    let root = post(m, root.id, comment);
    let state = core::iter::once(&root).chain(&replies).filter_map(|p| p.comment.state).next_back();
    Some(Thread { root, anchors, replies, drawings, state })
}

/// The comment `item` holds; none for another payload.
fn decoded(item: &UserItemOwned) -> Option<CommentOwned> {
    item.comment().map(|c| c.expect("the model refuses to put a comment that does not decode"))
}

fn post(m: &ProjectModel, id: EntryRef, comment: CommentOwned) -> Post {
    let made = *m.item_entries(id).first().expect("an item the model holds was put by an entry it lists");
    let version = m.item_version(id).expect("an item the model holds has a version");
    let edited = (version != made).then(|| Edited { by: author(m, version), wall: wall(m, version), version });
    Post {
        id,
        made,
        credit: m.credit_of(id).map(str::to_owned),
        comment,
        author: author(m, made),
        wall: wall(m, made),
        edited,
    }
}

fn author(m: &ProjectModel, at: EntryRef) -> Author {
    let id = m.actor_of(at).expect("entries the model lists are applied");
    Author { id, name: m.actor_name(id).map(str::to_owned) }
}

fn wall(m: &ProjectModel, at: EntryRef) -> Tick {
    m.wall_of(at).expect("entries the model lists are applied")
}

/// The clock a view draws on, and the clock paths it knows: an anchor on a clock with no path to it has no map.
#[derive(Debug, Clone, Copy)]
pub struct ViewClock<'a> {
    pub clock: ClockKey,
    pub tracks: &'a Tracks,
}

/// Where an anchor resolves, and whether what it names is still shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The anchor's place on its own clock: an instant for a tick; none for a place a newer writer made.
    pub span: Option<TickSpan>,
    /// The track it is on: of a stretch or items; none for a time alone or a user item.
    pub track: Option<TrackId>,
    /// The items it names, from the first, while a shown layer holds them; none otherwise.
    pub items: Option<(ItemRef, u64)>,
    pub state: AnchorState,
}

/// Whether what an anchor names is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnchorState {
    /// Shown as named: the items in a shown layer, the track, the user item, or a time alone.
    Exact,
    /// The items' run is in the project, but other runs show at their place: a rerun's, newest first. Empty when no
    /// run shows there.
    OlderResult { shown: Vec<RunId> },
    /// What it names is gone: it resolves by place alone.
    Gone(GoneWhy),
    /// The anchor's clock has no map to the view's clock: listed, not drawn.
    NoMap,
    /// A newer writer made the anchor's place or what it points at, of a kind this build does not know.
    Unknown,
}

/// Why what an anchor names is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoneWhy {
    /// The project holds no such run.
    UnknownRun,
    /// The run was deleted; a restore of it brings its items back.
    Deleted,
    /// A compact or a prune removed the run's bytes.
    Removed,
    /// The run's track was pruned: its items are gone, its summaries read.
    Pruned,
    /// The run is shown there but gives nothing.
    Missing(Missing),
    /// No layer shows the track.
    NoTrack,
    /// The track counts another clock than the anchor.
    OtherClock(ClockKey),
    /// The user item it points at is gone.
    ItemGone,
}

/// A thread with each of its anchors resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedThread {
    pub thread: Thread,
    /// One per anchor of [Thread::anchors], in order.
    pub resolved: Vec<Resolution>,
}

/// The span of `place`: an instant for a tick; none for a newer writer's place.
fn span_of(place: Place) -> Option<TickSpan> {
    match place {
        Place::At(t) => Some(TickSpan::new(t, t).expect("an instant is ordered")),
        Place::Span(s) => Some(s),
        Place::Unknown(_) => None,
    }
}

impl Timeline {
    /// Where `anchor` resolves on this timeline; [AnchorState::NoMap] when `view` is given and the anchor's clock has
    /// no path to its clock.
    pub fn resolve(&self, anchor: &AnchorOwned, view: Option<ViewClock<'_>>) -> Result<Resolution, StoreError> {
        let span = span_of(anchor.place);
        let mut r = Resolution {
            span,
            track: anchor.on.track(),
            items: None,
            state: AnchorState::Exact,
        };
        if view.is_some_and(|v| !v.tracks.has_path(anchor.clock, v.clock)) {
            r.state = AnchorState::NoMap;
            return Ok(r);
        }
        let Some(span) = span else {
            r.state = AnchorState::Unknown;
            return Ok(r);
        };
        r.state = match &anchor.on {
            OnOwned::Unknown(_) => AnchorState::Unknown,
            OnOwned::Time => AnchorState::Exact,
            OnOwned::User(id) => {
                if self.store().project.inner().with_model(|m| m.state.items.contains_key(id)) {
                    AnchorState::Exact
                } else {
                    AnchorState::Gone(GoneWhy::ItemGone)
                }
            }
            OnOwned::Track(track) => self.track_state(*track, anchor.clock)?.map_or(AnchorState::Exact, AnchorState::Gone),
            OnOwned::Items { first, count, .. } => {
                let state = self.items_state(*first, anchor.clock, span)?;
                if state == AnchorState::Exact {
                    r.items = Some((*first, *count));
                }
                state
            }
        };
        Ok(r)
    }

    /// Why `track` is not shown on `clock`; none when it is.
    fn track_state(&self, track: TrackId, clock: ClockKey) -> Result<Option<GoneWhy>, StoreError> {
        let t = self.track(track)?;
        Ok(match t.clock {
            _ if t.layers.is_empty() => Some(GoneWhy::NoTrack),
            Some(c) if c != clock => Some(GoneWhy::OtherClock(c)),
            _ => None,
        })
    }

    /// Whether the items from `first` are shown at `span`.
    fn items_state(&self, first: ItemRef, clock: ClockKey, span: TickSpan) -> Result<AnchorState, StoreError> {
        let run = self.store().run_state(first.run);
        if let Some(r) = &run {
            let why = if r.hidden {
                Some(GoneWhy::Deleted)
            } else if r.removed {
                Some(GoneWhy::Removed)
            } else if r.pruned.contains_key(&first.track) {
                Some(GoneWhy::Pruned)
            } else {
                None
            };
            if let Some(why) = why {
                return Ok(AnchorState::Gone(why));
            }
        }
        if let Some(why) = self.track_state(first.track, clock)? {
            return Ok(AnchorState::Gone(why));
        }
        let t = self.track(first.track)?;
        let mut shown = Vec::new();
        for owner in t.coverage(span).into_iter().filter_map(|c| c.owner) {
            if t.run_at(owner.run).is_some_and(|at| at.holds(first.run)) {
                return Ok(match owner.state {
                    s if s.gives() => AnchorState::Exact,
                    TrackState::Missing(m) => AnchorState::Gone(GoneWhy::Missing(m)),
                    _ => AnchorState::Gone(GoneWhy::Pruned),
                });
            }
            if !shown.contains(&owner.run) {
                shown.push(owner.run);
            }
        }
        if run.is_none() {
            return Ok(AnchorState::Gone(GoneWhy::UnknownRun));
        }
        let current = t.current();
        shown.sort_by_key(|r| current.iter().position(|c| c == r));
        Ok(AnchorState::OlderResult { shown })
    }

    /// The threads `filter` passes, each anchor resolved, in the order their roots were posted.
    pub fn threads(&self, filter: &ThreadFilter, view: Option<ViewClock<'_>>) -> Result<Vec<ResolvedThread>, StoreError> {
        let threads = self.store().project.threads(filter);
        threads.into_iter().map(|t| self.resolved(t, view)).collect()
    }

    /// The thread whose root is `root`, each anchor resolved; none when the project holds no such thread.
    pub fn thread(&self, root: EntryRef, view: Option<ViewClock<'_>>) -> Result<Option<ResolvedThread>, StoreError> {
        let thread = self.store().project.thread(root);
        thread.map(|t| self.resolved(t, view)).transpose()
    }

    fn resolved(&self, thread: Thread, view: Option<ViewClock<'_>>) -> Result<ResolvedThread, StoreError> {
        let resolved = thread.anchors.iter().map(|a| self.resolve(a, view)).collect::<Result<_, _>>()?;
        Ok(ResolvedThread { thread, resolved })
    }
}

impl Store {
    /// The threads `filter` passes, each anchor resolved on the timeline as of now ([Timeline::threads]).
    pub fn threads(&self, filter: &ThreadFilter, view: Option<ViewClock<'_>>) -> Result<Vec<ResolvedThread>, StoreError> {
        self.timeline()?.threads(filter, view)
    }

    /// The thread whose root is `root`, each anchor resolved on the timeline as of now ([Timeline::thread]).
    pub fn thread(&self, root: EntryRef, view: Option<ViewClock<'_>>) -> Result<Option<ResolvedThread>, StoreError> {
        self.timeline()?.thread(root, view)
    }

    /// Every version of comment `id` in force, oldest first ([ProjectFile::post_history]).
    pub fn post_history(&self, id: EntryRef) -> Vec<Revision> {
        self.project().post_history(id)
    }

    /// The name of actor `id` its newest definition gives ([ProjectFile::actor_name]).
    pub fn actor_name(&self, id: ActorId) -> Option<String> {
        self.project().actor_name(id)
    }
}
