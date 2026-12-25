//! The host's say over the calls made through a project: a [CallHook] sees each before it is applied and accepts,
//! adjusts or vetoes it.

use eventfull_core::{Actor, CallOwned, ProjectState};

/// What a [CallHook] says of a call.
#[derive(Debug, Clone, PartialEq)]
pub enum HookVerdict {
    /// Make the call as it is.
    Accept,
    /// Make this call instead: a marker snapped to an edge, a span kept inside a range. The project checks it as any
    /// call; the hook does not see it again.
    Adjust(Box<CallOwned>),
    /// Make no call, and why: refused as [Refused::Vetoed](crate::Refused::Vetoed).
    Veto(&'static str),
}

/// A host's check of the edits a person or an agent makes.
///
/// It sees the calls made through [ProjectFile::call](crate::ProjectFile::call),
/// [ProjectFile::undo](crate::ProjectFile::undo) and [ProjectFile::redo](crate::ProjectFile::redo). The calls a run's
/// writer makes itself (began, closed, its entries at a close or a recovery) don't pass it.
///
/// It runs under the project's lock, with the state the call meets: it must not call into the project.
pub trait CallHook: Send + Sync {
    /// What to do with `call`, made by `actor`, on the project as it is now.
    fn check(&self, call: &CallOwned, actor: Actor, state: &ProjectState) -> HookVerdict;
}
