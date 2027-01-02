//! What types share, held so that the compiler looks no further into it ([Hidden], [HiddenArc]).
//!
//! A crate that uses a [Store](crate::Store) has the compiler prove that it is `Send` and `Sync`, private field by private field. A
//! store leads to its project, that to the writers of its runs, these back to the project: one proof nested deeper than the
//! `recursion_limit` a crate has by default once the application wraps the store in types of its own (E0275). Behind a trait
//! object that states both, the proof ends. What it holds is proven once, in this crate, where it is hidden.

use std::ops::Deref;
use std::sync::Arc;

/// Gives what is hidden.
trait Holds<T>: Send + Sync {
    fn held(&self) -> &T;
}

impl<T: Send + Sync> Holds<T> for T {
    fn held(&self) -> &T {
        self
    }
}

/// A pointer, an [Arc] or a [Weak](std::sync::Weak), which a proof of `Send` or `Sync` does not look into. Used as the pointer.
pub(crate) struct Hidden<P>(Box<dyn Holds<P>>);

impl<P: Send + Sync + 'static> From<P> for Hidden<P> {
    fn from(held: P) -> Self {
        Self(Box::new(held))
    }
}

impl<P> Deref for Hidden<P> {
    type Target = P;

    fn deref(&self) -> &P {
        (*self.0).held()
    }
}

impl<P: core::fmt::Debug> core::fmt::Debug for Hidden<P> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

/// An [Arc] whose `T` a proof of `Send` or `Sync` does not look into: a clone allocates nothing, and no [Arc] of `T` is given.
pub(crate) struct HiddenArc<T>(Arc<dyn Holds<T>>);

impl<T: Send + Sync + 'static> HiddenArc<T> {
    pub(crate) fn new(held: T) -> Self {
        Self(Arc::new(held))
    }
}

impl<T> Clone for HiddenArc<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: core::fmt::Debug> core::fmt::Debug for HiddenArc<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        (**self).fmt(f)
    }
}

impl<T> Deref for HiddenArc<T> {
    type Target = T;

    fn deref(&self) -> &T {
        (*self.0).held()
    }
}
