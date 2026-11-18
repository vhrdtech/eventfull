//! The shared view context (API-1): what linked views, the host and agents read and write together.

use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_core::ItemRef;
use eventfull_time::{ClockKey, Tick};

use crate::state::Selection;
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

/// The state views linked to one [ViewContext] share, all on its clock.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shared {
    /// The cursor (playhead).
    pub cursor: Option<Tick>,
    /// The item under the pointer in any linked view.
    pub hover: Option<Hover>,
    /// The selected items and range.
    pub selection: Selection,
    /// The window unpinned views show; none until a view or the host sets one.
    pub window: Option<Window>,
}

/// A shared, versioned [Shared] on one reference clock; clones point at the same state.
///
/// Each change that alters the state raises [ViewContext::version] by one, so a view repaints only when it moved.
///
/// It is `Send` and `Sync`: views on several threads, the host and agents may share clones. Every call takes one
/// lock for its own duration only; [ViewContext::update] runs the caller's closure under that lock, so the closure
/// must not call this context (or a clone of it), or the thread deadlocks.
#[derive(Debug, Clone)]
pub struct ViewContext {
    clock: ClockKey,
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug, Default)]
struct Inner {
    version: u64,
    shared: Shared,
    /// Views linked so far, for the next [ViewId].
    views: u64,
}

impl ViewContext {
    /// An empty context on `clock`, at version 0.
    pub fn new(clock: ClockKey) -> ViewContext {
        ViewContext { clock, inner: Arc::new(Mutex::new(Inner::default())) }
    }

    /// The reference clock every tick and window here counts.
    pub fn clock(&self) -> ClockKey {
        self.clock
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
    /// `f` runs under the context's lock: it must not call this context or a clone of it, which would deadlock.
    pub fn update(&self, f: impl FnOnce(&mut Shared)) -> Result<u64, WindowError> {
        let mut g = self.lock();
        let mut next = g.shared.clone();
        f(&mut next);
        if let Some(w) = &next.window
            && w.clock() != self.clock
        {
            return Err(WindowError::ClockMismatch { expected: self.clock, got: w.clock() });
        }
        if next != g.shared {
            g.shared = next;
            g.version += 1;
        }
        Ok(g.version)
    }

    /// The state and its version when the version moved past `seen`; nothing is copied when it did not.
    pub(crate) fn since(&self, seen: u64) -> Option<(u64, Shared)> {
        let g = self.lock();
        (g.version != seen).then(|| (g.version, g.shared.clone()))
    }

    /// A number for a view linking now.
    pub(crate) fn join(&self) -> ViewId {
        let mut g = self.lock();
        g.views += 1;
        ViewId(g.views)
    }

    /// Whether `other` is this context, not a copy of its state.
    pub fn same(&self, other: &ViewContext) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// A view's change by `f`, the view last synced at `seen`: the version after, and whether `seen` was current, so
    /// the view knows it has missed nothing else.
    pub(crate) fn push(&self, seen: u64, f: impl FnOnce(&mut Shared)) -> (u64, bool) {
        let mut g = self.lock();
        let current = g.version == seen;
        let before = g.shared.clone();
        f(&mut g.shared);
        if g.shared != before {
            g.version += 1;
        }
        (g.version, current)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // spirit-level: allow(lock-unwrap) the context's only lock, taken here alone; a poisoned lock panics by policy
        self.inner.lock().expect("a view context's lock is never held across a panic")
    }
}

const _: () = {
    const fn shareable<T: Send + Sync>() {}
    shareable::<ViewContext>();
};
