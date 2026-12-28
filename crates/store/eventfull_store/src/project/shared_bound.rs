//! A bound over the pieces of several memory projects together: what a store's unsaved runs may hold (CORE-188).
//!
//! Each memory project bounds its own pieces ([super::memory::Ring]). Projects that join a shared bound are bounded
//! together too: once they hold more than it, the oldest finished piece of the project that joined first goes, then
//! of the next, until they fit or each holds only the piece it writes. A chunk placed in any of them asks for it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use super::ProjectInner;
use crate::error::StoreError;
use crate::marks::Marks;
use crate::sync::Mutex;

/// A bound over the pieces of several memory projects; see the [module docs](self).
#[derive(Debug)]
pub(crate) struct SharedBound {
    bytes_max: AtomicU64,
    /// The projects bounded, in the order they joined: the first is the first to lose its oldest piece
    members: Mutex<Vec<Weak<ProjectInner>>>,
}

impl SharedBound {
    /// A bound of `bytes_max` bytes over no project yet.
    pub(crate) fn new(bytes_max: u64, marks: Marks) -> Arc<Self> {
        Arc::new(Self {
            bytes_max: AtomicU64::new(bytes_max),
            members: Mutex::new(marks.lock("shared_bound.projects"), Vec::new()),
        })
    }

    /// Bound memory project `project` too, after those that joined before it: it shares no other bound now
    /// ([ProjectInner::leave_bound]).
    pub(crate) fn join(self: &Arc<Self>, project: &Arc<ProjectInner>) {
        self.members.held("no panic holds a shared bound's projects").push(Arc::downgrade(project));
        *project.shared_bound.writing("no panic holds the shared bound") = Some(Arc::clone(self));
    }

    /// Bound `project` no more: its pieces neither count nor go.
    pub(crate) fn leave(&self, project: &ProjectInner) {
        let me: *const ProjectInner = project;
        self.members
            .held("no panic holds a shared bound's projects")
            .retain(|w| w.strong_count() > 0 && !std::ptr::eq(w.as_ptr(), me));
    }

    /// The bytes the projects may hold together.
    pub(crate) fn bytes_max(&self) -> u64 {
        self.bytes_max.load(Ordering::Acquire)
    }

    /// Bound the projects by `bytes_max` from now on, the oldest pieces dropped at once past it.
    pub(crate) fn set_bytes_max(&self, bytes_max: u64) -> Result<(), StoreError> {
        self.bytes_max.store(bytes_max, Ordering::Release);
        self.enforce()
    }

    /// The projects bounded now, in the order they joined.
    fn members(&self) -> Vec<Arc<ProjectInner>> {
        let mut members = self.members.held("no panic holds a shared bound's projects");
        members.retain(|w| w.strong_count() > 0);
        members.iter().filter_map(Weak::upgrade).collect()
    }

    /// The bytes the projects' pieces hold together now, the pieces being written too.
    pub(crate) fn held(&self) -> Result<u64, StoreError> {
        let mut held = 0;
        for project in self.members() {
            if let Some(ring) = project.ring() {
                held += ring.held()?.bytes;
            }
        }
        Ok(held)
    }

    /// Drop the oldest finished pieces, of the project that joined first first, while the projects hold more than
    /// the bound; each project's drops written as its entries. One ring's lock is held at a time, none while writing.
    pub(crate) fn enforce(&self) -> Result<(), StoreError> {
        let members = self.members();
        loop {
            let mut held = 0;
            for project in &members {
                if let Some(ring) = project.ring() {
                    held += ring.held()?.bytes;
                }
            }
            if held <= self.bytes_max() {
                return Ok(());
            }
            let mut dropped = None;
            for project in &members {
                if project.ring().map_or(Ok(0), |mut r| r.drop_oldest())? > 0 {
                    dropped = Some(project);
                    break;
                }
            }
            // each holds only the piece it writes: past the bound by less than a piece each
            let Some(project) = dropped else { return Ok(()) };
            project.write_evicted()?;
        }
    }
}
