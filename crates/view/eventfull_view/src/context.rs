//! The shared view context (API-1): what linked views, the host and agents read and write together.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_store::StoreError;
use eventfull_time::{ClockKey, Moment, Tick};

use crate::events::EventLayers;
use crate::moments::Exact;
use crate::running::{Playhead, RunningPlay};
use crate::selection::Selection;
use crate::window::{Window, WindowError};

/// One view linked to a context, numbered by the context when it links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(u64);

/// The item under the pointer and the view it is under; none for the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hover {
    /// The hovered item.
    pub item: ItemRef,
    /// The view whose pointer is on it: only that view's leaving clears it.
    pub by: Option<ViewId>,
}

/// The time under the pointer (the skimmer, IX-1) and the view it is in; none for the host.
///
/// A view the pointer is over says where in time it points, so linked views show that instant: the XY view
/// (TL-150) marks the path's point there, the timeline a line across its lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skim {
    /// The tick under the pointer, on the context's clock.
    pub at: Tick,
    /// The view whose pointer is there: only that view's leaving clears it.
    pub by: Option<ViewId>,
}

/// Items of one track marked in every linked view: the events of a histogram's selected bins (AX-2). A timeline outlines
/// the marks holding any of them; a table may list them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlight {
    /// The run of the track, as an [ItemRef] names it.
    pub run: RunId,
    /// The track.
    pub track: TrackId,
    /// The items' ordinals, as an [ItemRef] of the track names them, ascending.
    ordinals: Arc<[u64]>,
    /// Late items of the track: each backfill run that holds some, and their ordinals there, ascending.
    late: Arc<[(RunId, Vec<u64>)]>,
}

impl Highlight {
    /// The items `ordinals` of `track` of `run`, in any order.
    pub fn new((run, track): (RunId, TrackId), mut ordinals: Vec<u64>) -> Self {
        ordinals.sort_unstable();
        ordinals.dedup();
        Self { run, track, ordinals: ordinals.into(), late: Arc::default() }
    }

    /// The items `items` of `track`, each by the run that holds it, in any order: those of `run` and late ones of its
    /// backfill runs.
    pub fn of_items((run, track): (RunId, TrackId), items: impl IntoIterator<Item = (RunId, u64)>) -> Self {
        let mut own = Vec::new();
        let mut late: BTreeMap<RunId, Vec<u64>> = BTreeMap::new();
        for (r, ordinal) in items {
            if r == run {
                own.push(ordinal);
            } else {
                late.entry(r).or_default().push(ordinal);
            }
        }
        for ordinals in late.values_mut() {
            ordinals.sort_unstable();
            ordinals.dedup();
        }
        Self { late: late.into_iter().collect(), ..Self::new((run, track), own) }
    }

    /// The late items marked: each backfill run that holds some, and their ordinals there, ascending.
    pub fn late(&self) -> &[(RunId, Vec<u64>)] {
        &self.late
    }

    /// The same items by the numbers a lane of `layers` gives them, those it does not show left out.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn on_lane(&self, layers: EventLayers<'_, '_>) -> Result<Self, StoreError> {
        let own = self.ordinals.iter().map(|&o| (self.run, o));
        let late = self.late.iter().flat_map(|(run, ordinals)| ordinals.iter().map(|&o| (*run, o)));
        let mut ordinals = Vec::with_capacity(self.ordinals.len());
        for (run, ordinal) in own.chain(late) {
            ordinals.extend(layers.ordinal_of(run, ordinal)?);
        }
        Ok(Self::new((self.run, self.track), ordinals))
    }

    /// The items' ordinals, ascending.
    pub fn ordinals(&self) -> &[u64] {
        &self.ordinals
    }

    /// Whether it marks any of the items `ordinals` of its track.
    pub fn holds_any(&self, ordinals: &core::ops::Range<u64>) -> bool {
        let at = self.ordinals.partition_point(|&o| o < ordinals.start);
        self.ordinals.get(at).is_some_and(|&o| o < ordinals.end)
    }
}

/// The state views linked to one [ViewContext] share, all on its clock.
///
/// The cursor and the skim stand here twice: as the whole tick every reader knows, and exactly where they lie between two
/// ticks (TL-396). The exact one counts only while it belongs to the tick beside it ([Exact::tick]): a host that writes
/// [Self::cursor] alone, to another tick or to none, puts the cursor on that tick, and the exact place goes. Writing the
/// tick it stands on already changes nothing, so the exact place stays; [Self::set_cursor_moment] puts it on the tick
/// itself.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shared {
    /// The cursor (playhead), where the view that plays last put it: [Self::playhead] says where it stands now.
    pub cursor: Option<Tick>,
    /// The cursor's exact place, where that is not its tick itself: read by [Self::cursor_moment].
    pub cursor_exact: Option<Exact>,
    /// The play under way in the view that moves the cursor; none while nothing plays. A cursor put by another view or
    /// the host ends it, until the view that plays goes on from there.
    pub play: Option<RunningPlay>,
    /// The item under the pointer in any linked view.
    pub hover: Option<Hover>,
    /// The time under the pointer in any linked view.
    pub skim: Option<Skim>,
    /// Its exact place, where that is not its tick itself: read by [Self::skim_moment].
    pub skim_exact: Option<Exact>,
    /// The selected items and range.
    pub selection: Selection,
    /// The window unpinned views show; none until a view or the host sets one.
    pub window: Option<Window>,
    /// Items marked in every view.
    pub highlight: Option<Highlight>,
    /// The view in a place of its own ([ViewState::set_own_place](crate::ViewState::set_own_place)) whose cursor and
    /// window these are: what sets either here moves that view alone.
    pub lead: Option<ViewId>,
    /// Whether the views in places of their own show one window all the same, for comparing side by side.
    pub windows_linked: bool,
}

impl Shared {
    /// Where the playhead stands now: by the play under way, else the cursor. A view that shows it asks each frame, and
    /// draws again while it moves.
    pub fn playhead(&self) -> Playhead {
        match self.held_play() {
            Some(play) => play.now(),
            None => Playhead { at: self.cursor, moves: false },
        }
    }

    /// Where the playhead stands now, exactly: as [Self::playhead].
    pub fn playhead_moment(&self) -> Option<Moment> {
        match self.held_play() {
            Some(play) => play.place().0,
            None => self.cursor_place(),
        }
        .map(Exact::moment)
    }

    /// The play under way, while the cursor is still its.
    fn held_play(&self) -> Option<&RunningPlay> {
        self.play.as_ref().filter(|p| p.holds(self.cursor_place()))
    }

    /// The cursor's exact place.
    pub fn cursor_moment(&self) -> Option<Moment> {
        self.cursor_place().map(Exact::moment)
    }

    /// Puts the cursor at an exact place, its tick beside it.
    pub fn set_cursor_moment(&mut self, at: Option<Moment>) {
        self.put_cursor(at.map(Exact::from));
    }

    /// The exact place of the time under the pointer.
    pub fn skim_moment(&self) -> Option<Moment> {
        self.skim_place().map(Exact::moment)
    }

    /// The cursor as a tick and exactly.
    pub(crate) fn cursor_place(&self) -> Option<Exact> {
        place(self.cursor, self.cursor_exact)
    }

    /// The skim as a tick and exactly, and the view it is in.
    pub(crate) fn skimmed(&self) -> Option<(Exact, Option<ViewId>)> {
        self.skim_place().zip(self.skim).map(|(at, s)| (at, s.by))
    }

    /// The skim as a tick and exactly.
    fn skim_place(&self) -> Option<Exact> {
        place(self.skim.map(|s| s.at), self.skim_exact)
    }

    pub(crate) fn put_cursor(&mut self, at: Option<Exact>) {
        self.cursor = at.map(Exact::tick);
        self.cursor_exact = at.filter(|e| !e.is_whole());
    }

    pub(crate) fn put_skim(&mut self, skim: Option<(Exact, Option<ViewId>)>) {
        self.skim = skim.map(|(e, by)| Skim { at: e.tick(), by });
        self.skim_exact = skim.map(|(e, _)| e).filter(|e| !e.is_whole());
    }

    /// Lets an exact place go that belongs to another tick than the one beside it, so that it never counts again once
    /// the tick comes back.
    fn settle(&mut self) {
        let (cursor, skim) = (self.cursor, self.skim.map(|s| s.at));
        self.cursor_exact = self.cursor_exact.filter(|e| Some(e.tick()) == cursor);
        self.skim_exact = self.skim_exact.filter(|e| Some(e.tick()) == skim);
    }

    /// Drops the selected and the hovered item `keep` refuses; true when anything went.
    pub fn retain_items(&mut self, mut keep: impl FnMut(&ItemRef) -> bool) -> bool {
        let mut changed = self.selection.retain(&mut keep);
        if self.hover.is_some_and(|h| !keep(&h.item)) {
            self.hover = None;
            changed = true;
        }
        changed
    }
}

/// `tick` with its `exact` place, where that belongs to it; the tick itself else.
fn place(tick: Option<Tick>, exact: Option<Exact>) -> Option<Exact> {
    tick.map(|t| exact.filter(|e| e.tick() == t).unwrap_or_else(|| t.into()))
}

/// A shared, versioned [Shared] on one reference clock; clones point at the same state.
///
/// Each change that alters the state raises [ViewContext::version] by one, so a view repaints only when it moved.
///
/// It is `Send` and `Sync`: views on several threads, the host and agents may share clones. Every call takes one
/// lock for its own duration only; [ViewContext::update] runs the caller's closure under that lock, so the closure
/// must not call this context (or a clone of it), or the thread deadlocks. A closure that panics changes nothing:
/// the state is replaced only after it returns, and the context goes on working for every view.
#[derive(Debug, Clone)]
pub struct ViewContext {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug)]
struct Inner {
    clock: ClockKey,
    version: u64,
    shared: Shared,
    /// Views linked so far, for the next [ViewId].
    views: u64,
}

impl ViewContext {
    /// An empty context on `clock`, at version 0.
    pub fn new(clock: ClockKey) -> Self {
        let inner = Inner { clock, version: 0, shared: Shared::default(), views: 0 };
        Self { inner: Arc::new(Mutex::new(inner)) }
    }

    /// The reference clock every tick and window here counts.
    pub fn clock(&self) -> ClockKey {
        self.lock().clock
    }

    /// The reference clock goes by the name `to` where it went by `from`: the names of the runs' clocks changed, the clock
    /// did not, so the version stays.
    pub(crate) fn rename_clock(&self, from: ClockKey, to: ClockKey) {
        let mut g = self.lock();
        if g.clock == from {
            g.clock = to;
            g.shared.window = g.shared.window.map(|w| w.with_clock(to));
        }
    }

    /// The version: 0 when made, one up per change.
    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// The state and its version.
    pub fn get(&self) -> (u64, Shared) {
        let g = self.lock();
        (g.version, g.shared.clone())
    }

    /// Changes the state by `f`, as the host or an agent does; refuses a window on another clock, changing nothing.
    /// Returns the version after.
    ///
    /// `f` runs under the context's lock on a copy of the state: it must not call this context or a clone of it, which
    /// would deadlock. When `f` panics, the state stays as it was.
    pub fn update(&self, f: impl FnOnce(&mut Shared)) -> Result<u64, WindowError> {
        let mut g = self.lock();
        let mut next = g.shared.clone();
        f(&mut next);
        next.settle();
        if let Some(w) = &next.window
            && w.clock() != g.clock
        {
            return Err(WindowError::ClockMismatch { expected: g.clock, got: w.clock() });
        }
        if next != g.shared {
            g.shared = next;
            g.version += 1;
        }
        Ok(g.version)
    }

    /// Drops the selected and the hovered item `keep` refuses, as the host does after the store dropped items from
    /// memory; linked views take it in by [ViewState::sync](crate::ViewState::sync). True when anything went.
    ///
    /// `keep` runs under the context's lock, as in [ViewContext::update].
    pub fn retain_items(&self, keep: impl FnMut(&ItemRef) -> bool) -> bool {
        let before = self.version();
        // `update` only refuses a window on another clock, which a retain never touches.
        let after = self.update(|s| {
            s.retain_items(keep);
        });
        after.is_ok_and(|v| v != before)
    }

    /// The state and its version when the version moved past `seen`; nothing is copied when it did not.
    fn since(&self, seen: u64) -> Option<(u64, Shared)> {
        let g = self.lock();
        (g.version != seen).then(|| (g.version, g.shared.clone()))
    }

    /// A number for a view linking now, the version and the state it links at.
    fn join(&self) -> (ViewId, u64, Shared) {
        let mut g = self.lock();
        g.views += 1;
        (ViewId(g.views), g.version, g.shared.clone())
    }

    /// The view in a place of its own that leads ([Shared::lead]).
    pub fn lead(&self) -> Option<ViewId> {
        self.lock().shared.lead
    }

    /// Whether views in places of their own show one window ([Shared::windows_linked]).
    pub fn windows_linked(&self) -> bool {
        self.lock().shared.windows_linked
    }

    /// Whether `other` is this context, not a copy of its state.
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// A view's change by `f`, the view last synced at `seen`: the version after, and whether `seen` was current, so
    /// the view knows it has missed nothing else.
    fn push(&self, seen: u64, f: impl FnOnce(&mut Shared)) -> (u64, bool) {
        let mut g = self.lock();
        let current = g.version == seen;
        let mut next = g.shared.clone();
        f(&mut next);
        next.settle();
        if next != g.shared {
            g.shared = next;
            g.version += 1;
        }
        (g.version, current)
    }

    /// Drops the hover and the skim view `id` set and its play, as the view unlinks or goes away.
    fn leave(&self, id: ViewId) {
        let mut g = self.lock();
        let hover = g.shared.hover.is_some_and(|h| h.by == Some(id));
        let skim = g.shared.skim.is_some_and(|s| s.by == Some(id));
        if hover {
            g.shared.hover = None;
        }
        if skim {
            g.shared.put_skim(None);
        }
        let play = g.shared.play.as_ref().is_some_and(|p| p.by() == id);
        if play {
            g.shared.play = None;
        }
        if hover || skim || play {
            g.version += 1;
        }
    }

    /// The lock, poisoned or not: every change is made on a copy and stored after the closure returns, so a panic
    /// under the lock leaves the state whole.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One view's link to a [ViewContext] (API-1): its number there, the version it has taken in, and its changes.
///
/// [ViewState](crate::ViewState) links through one; a view without a time window of its own, such as the XY view
/// (TL-150), holds one itself. A clone is another view with a number of its own, so it never clears what the view it
/// was copied from set. Dropped, it takes the hover and the skim it set and its play with it.
#[derive(Debug)]
pub struct ViewLink {
    ctx: ViewContext,
    /// The context version this view has taken in.
    seen: u64,
    /// This view's number in the context.
    id: ViewId,
}

impl Clone for ViewLink {
    fn clone(&self) -> Self {
        let (id, ..) = self.ctx.join();
        Self { ctx: self.ctx.clone(), seen: self.seen, id }
    }
}

impl Drop for ViewLink {
    fn drop(&mut self) {
        self.ctx.leave(self.id);
    }
}

impl ViewLink {
    /// Links a new view to `ctx`; it has taken in the state as it is now.
    pub fn new(ctx: &ViewContext) -> Self {
        Self::joined(ctx).0
    }

    /// Links a new view to `ctx`: the link, and the version and state it links at.
    pub(crate) fn joined(ctx: &ViewContext) -> (Self, u64, Shared) {
        let (id, seen, shared) = ctx.join();
        (Self { ctx: ctx.clone(), seen, id }, seen, shared)
    }

    /// The context.
    pub fn context(&self) -> &ViewContext {
        &self.ctx
    }

    /// This view's number in the context.
    pub fn id(&self) -> ViewId {
        self.id
    }

    /// The state when it changed since this view last took it in, which it now has; None when nothing changed.
    pub fn take(&mut self) -> Option<Shared> {
        let (version, shared) = self.ctx.since(self.seen)?;
        self.seen = version;
        Some(shared)
    }

    /// Changes the state by `f` as this view does. A view that had taken in every change before keeps up with its own;
    /// else the next [Self::take] still gives what it missed.
    ///
    /// `f` runs under the context's lock, as in [ViewContext::update].
    pub fn push(&mut self, f: impl FnOnce(&mut Shared)) {
        let (version, current) = self.ctx.push(self.seen, f);
        if current {
            self.seen = version;
        }
    }

    /// Sets the hovered item as this view's; `None` clears the shared hover only when this view set it. Returns the
    /// shared hover after.
    pub fn set_hover(&mut self, item: Option<ItemRef>) -> Option<ItemRef> {
        let id = self.id;
        let mut after = item;
        self.push(|s| {
            match item {
                Some(item) => s.hover = Some(Hover { item, by: Some(id) }),
                None if s.hover.is_some_and(|h| h.by == Some(id)) => s.hover = None,
                None => {}
            }
            after = s.hover.map(|h| h.item);
        });
        after
    }

    /// Sets the time under this view's pointer; `None` clears the shared skim only when this view set it. Returns the
    /// shared skim after.
    pub fn set_skim(&mut self, at: Option<Tick>) -> Option<Skim> {
        self.put_skim(at.map(Exact::from)).map(|(e, by)| Skim { at: e.tick(), by })
    }

    /// As [Self::set_skim], at an exact place.
    pub fn set_skim_moment(&mut self, at: Option<Moment>) -> Option<Skim> {
        self.put_skim(at.map(Exact::from)).map(|(e, by)| Skim { at: e.tick(), by })
    }

    /// [Self::set_skim] of a tick and its exact place; the shared skim after, and whose it is.
    pub(crate) fn put_skim(&mut self, at: Option<Exact>) -> Option<(Exact, Option<ViewId>)> {
        let id = self.id;
        let mut after = None;
        self.push(|s| {
            match at {
                Some(at) => s.put_skim(Some((at, Some(id)))),
                None if s.skim.is_some_and(|k| k.by == Some(id)) => s.put_skim(None),
                None => {}
            }
            after = s.skimmed();
        });
        after
    }
}

const _: () = {
    const fn shareable<T: Send + Sync>() {}
    shareable::<ViewContext>();
    shareable::<ViewLink>();
};
