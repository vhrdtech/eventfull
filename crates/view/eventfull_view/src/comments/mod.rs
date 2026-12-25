//! The view model of comments (MRK-5): threads read from the store, filtered, placed on the commentary lane, one of
//! them focused, jumps between them, and the composer's draft, without egui.
//!
//! A [CommentView] reads the threads its [CommentFilter] passes ([Store::threads]), each anchor resolved
//! ([Timeline::resolve](eventfull_store::Timeline::resolve)) and placed on the view's reference clock through the
//! host's clock maps ([AnchorEnv]). [CommentView::lane] lays the threads out in rows at the hull of their anchors,
//! overlapping ones stacked and the rest grouped into count marks. A focused thread lights its anchors on their own
//! lanes ([CommentView::lit]); [CommentCommand]s step between threads and between a thread's anchors. The composer's
//! [Draft] turns the view's selection into anchors and posts through the host's [CommentWriter]: through the
//! [Editor](crate::edit::Editor), every post, reply, edit, resolve and delete is one entry the actor's undo takes back.

mod compose;
mod focus;
mod panel;
mod place;
mod write;

use core::fmt;
use std::sync::Arc;

use eventfull_core::{ClockKey, EntryRef, ItemRef, TrackId};
use eventfull_store::{ClockNames, ResolvedThread, Store, StoreError, Thread, ThreadFilter, ViewClock};
use eventfull_time::TickSpan;

pub use compose::{CommentLimit, Draft, DraftOf, tags_of};
pub use focus::{COMMENT_COMMANDS, CommentCommand, Lit, OffScreen};
pub use panel::{Batch, author_name, first_line, post_author, state_change, thread_time, wall_text};
pub use place::{LaneLayout, LaneMark, MARK_GAP_PX, MARK_MIN_PX};
pub use write::{CommentWrite, CommentWriter, ReadPost, Written};

use crate::edit::EditError;
use crate::selection::Selection;
use crate::window::WindowError;

/// What the view needs of the data behind it to place anchors: track clocks, clock maps and item spans.
///
/// The host implements it over what its layout reads; a view whose tracks all count its reference clock maps a span
/// to itself.
pub trait AnchorEnv {
    /// The clock `track` counts; none for a track the view does not know.
    fn track_clock(&self, track: TrackId) -> Option<ClockKey>;
    /// `span` of clock `from` on clock `to`, rounded outward; none when no map joins them. Never asked for one clock.
    fn map(&self, span: TickSpan, from: ClockKey, to: ClockKey) -> Option<TickSpan>;
    /// The span of `item` on its track's clock; none when it does not read.
    fn item_span(&self, item: &ItemRef) -> Option<TickSpan>;
}

/// Which threads a comment view shows: the store's filter, and optionally only those anchored to a selection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommentFilter {
    /// State, author, tag, text and track or run, as the store reads them.
    pub threads: ThreadFilter,
    /// Only threads with an anchor on this selection: on its items, or meeting its range on a track it covers.
    pub selection: Option<Selection>,
}

/// A thread as a comment view shows it: resolved, each anchor placed on the view's clock.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownThread {
    /// The thread with each anchor resolved.
    pub thread: ResolvedThread,
    /// One per anchor: its span on the view's clock; none for an anchor without a map or without a place.
    pub on_view: Vec<Option<TickSpan>>,
    /// The hull of the anchors placed; none when none is: a thread about the whole project, or listed only.
    pub hull: Option<TickSpan>,
}

impl ShownThread {
    /// The root's id, which names the thread.
    pub fn root(&self) -> EntryRef {
        self.thread.thread.root.id
    }

    /// The thread as the store holds it.
    pub fn thread(&self) -> &Thread {
        &self.thread.thread
    }

    /// Whether an anchor of the thread is on `selection`: on a selected item, or meeting the range on a covered track.
    fn on_selection(&self, selection: &Selection) -> bool {
        let anchors = self.thread.thread.anchors.iter().zip(&self.on_view);
        anchors.zip(&self.thread.resolved).any(|((a, on_view), r)| {
            let items = r.items.or(a.on.item().map(|i| (i, 1)));
            let picked = items.is_some_and(|(first, count)| {
                selection.items().iter().any(|i| {
                    i.run == first.run
                        && i.track == first.track
                        && (first.ordinal..first.ordinal.saturating_add(count)).contains(&i.ordinal)
                })
            });
            let covered = a.on.track().is_none_or(|t| selection.covers(t));
            let met = selection.range().zip(*on_view).is_some_and(|(r, s)| r.start() <= s.end() && s.start() <= r.end());
            picked || (covered && met)
        })
    }
}

/// Why a comment action did nothing.
#[derive(Debug)]
pub enum CommentError {
    /// The view shows no thread with this root.
    NoThread(EntryRef),
    /// No thread that way, or no placed anchor that way.
    NoMark,
    /// No thread is focused.
    NoFocus,
    /// Nothing selected, hovered or under the cursor to anchor a new thread to.
    NothingToAnchor,
    /// This item's track or span does not read.
    Unknown(ItemRef),
    /// The range does not map onto this track's clock.
    NoMap(TrackId),
    /// No draft is open.
    NoDraft,
    /// The draft is past a limit of the project.
    Limit(CommentLimit),
    /// The editor made no call: a conflict, a refusal or a veto.
    Edit(EditError),
    /// The store did not read.
    Store(StoreError),
    /// The view refused the window a jump asked for.
    Window(WindowError),
}

impl fmt::Display for CommentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoThread(r) => write!(f, "no comment thread or post {r:?}"),
            Self::NoMark => write!(f, "no comment that way"),
            Self::NoFocus => write!(f, "no thread is focused"),
            Self::NothingToAnchor => write!(f, "nothing selected, hovered or under the cursor to comment on"),
            Self::Unknown(i) => write!(f, "item {} of track {} does not read", i.ordinal, i.track.0),
            Self::NoMap(t) => write!(f, "track {} has no clock map to the view's clock", t.0),
            Self::NoDraft => write!(f, "no comment is being written"),
            Self::Limit(l) => write!(f, "{l}"),
            Self::Edit(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Window(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for CommentError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Edit(e) => Some(e),
            Self::Store(e) => Some(e),
            Self::Window(e) => Some(e),
            _ => None,
        }
    }
}

impl From<EditError> for CommentError {
    fn from(e: EditError) -> Self {
        Self::Edit(e)
    }
}

impl From<StoreError> for CommentError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<WindowError> for CommentError {
    fn from(e: WindowError) -> Self {
        Self::Window(e)
    }
}

/// A view's comments between frames: the threads as last read, the filter, the focused thread and the draft.
#[derive(Debug, Clone)]
pub struct CommentView {
    /// The view's reference clock, which threads are placed on.
    clock: ClockKey,
    filter: CommentFilter,
    /// The project's version the threads were read at, and the names of its clocks then; none to read again.
    read: Option<(u64, Arc<ClockNames>)>,
    /// In order of their hulls' starts, threads without a hull last, each order kept by root.
    threads: Vec<ShownThread>,
    focus: Option<focus::Focus>,
    /// The draft open in the composer.
    draft: Option<Draft>,
    /// A draft closed without posting, reopened by the next compose of the same thing.
    kept: Option<Draft>,
}

impl CommentView {
    /// An empty view of comments placed on `clock`, the view's reference clock; the first refresh reads them.
    pub fn new(clock: ClockKey) -> Self {
        Self {
            clock,
            filter: CommentFilter::default(),
            read: None,
            threads: Vec::new(),
            focus: None,
            draft: None,
            kept: None,
        }
    }

    /// The clock threads are placed on.
    pub fn clock(&self) -> ClockKey {
        self.clock
    }

    /// Places threads on `clock` from the next refresh on: the view's reference clock changed.
    pub fn set_clock(&mut self, clock: ClockKey) {
        if self.clock != clock {
            self.clock = clock;
            self.read = None;
        }
    }

    /// The filter.
    pub fn filter(&self) -> &CommentFilter {
        &self.filter
    }

    /// Shows the threads `filter` passes from the next refresh on.
    pub fn set_filter(&mut self, filter: CommentFilter) {
        if self.filter != filter {
            self.filter = filter;
            self.read = None;
        }
    }

    /// Reads the threads again at the next refresh, though the project did not change: runs or clock maps did.
    pub fn invalidate(&mut self) {
        self.read = None;
    }

    /// Reads the threads again when the project, the filter or the clock changed since the last read; true when it
    /// read. `view` is the view's clock and the clock paths the host knows: an anchor with no path to it is listed,
    /// not placed. A focus on a thread no longer shown goes.
    ///
    /// # Errors
    ///
    /// The store did not read; the threads stay as they were.
    pub fn refresh(&mut self, store: &Store, view: Option<ViewClock<'_>>, env: &dyn AnchorEnv) -> Result<bool, StoreError> {
        let version = store.project().version();
        let names = store.clock_names();
        if self.read.as_ref().is_some_and(|(v, n)| *v == version && Arc::ptr_eq(n, &names)) {
            return Ok(false);
        }
        let read = store.threads(&self.filter.threads, view)?;
        let mut threads: Vec<ShownThread> = read.into_iter().map(|t| self.placed(t, &names, env)).collect();
        if let Some(sel) = &self.filter.selection {
            threads.retain(|t| t.on_selection(sel));
        }
        threads.sort_by_key(|t| (t.hull.is_none(), t.hull.map(TickSpan::start), t.root()));
        self.threads = threads;
        self.read = Some((version, names));
        if let Some(f) = &self.focus
            && self.index(f.root).is_none()
        {
            self.focus = None;
        }
        Ok(true)
    }

    /// `thread` with each anchor placed on the view's clock, the clocks named by `names`.
    fn placed(&self, thread: ResolvedThread, names: &ClockNames, env: &dyn AnchorEnv) -> ShownThread {
        let on_view: Vec<Option<TickSpan>> = thread
            .thread
            .anchors
            .iter()
            .zip(&thread.resolved)
            .map(|(a, r)| {
                let (span, clock) = (r.span?, names.of_anchor(a)?);
                match r.state {
                    eventfull_store::AnchorState::NoMap | eventfull_store::AnchorState::Unknown => None,
                    _ if clock == self.clock => Some(span),
                    _ => env.map(span, clock, self.clock),
                }
            })
            .collect();
        let hull = on_view.iter().flatten().copied().reduce(TickSpan::hull);
        ShownThread { thread, on_view, hull }
    }

    /// The threads the filter passes, as last read: in order of their hulls' starts, threads without one last.
    pub fn threads(&self) -> &[ShownThread] {
        &self.threads
    }

    /// The thread whose root is `root`, as last read.
    pub fn thread(&self, root: EntryRef) -> Option<&ShownThread> {
        self.threads.iter().find(|t| t.root() == root)
    }

    fn index(&self, root: EntryRef) -> Option<usize> {
        self.threads.iter().position(|t| t.root() == root)
    }

    /// The threads not placed on the lane: about the whole project, or with no anchor mapping to the view's clock.
    pub fn unplaced(&self) -> impl Iterator<Item = &ShownThread> {
        self.threads.iter().filter(|t| t.hull.is_none())
    }

    /// Undoes the newest change of the writer's actor; the threads read again at the next refresh.
    ///
    /// # Errors
    ///
    /// The writer refused: nothing to undo.
    pub fn undo(&mut self, writer: &mut dyn CommentWriter, store: &Store) -> Result<Written, CommentError> {
        self.write(writer, store, CommentWrite::Undo)
    }

    /// Redoes the newest undo of the writer's actor; the threads read again at the next refresh.
    ///
    /// # Errors
    ///
    /// The writer refused: nothing to redo.
    pub fn redo(&mut self, writer: &mut dyn CommentWriter, store: &Store) -> Result<Written, CommentError> {
        self.write(writer, store, CommentWrite::Redo)
    }
}
