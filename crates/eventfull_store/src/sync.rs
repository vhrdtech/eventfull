//! Locks taken one way: a lock that a panic poisoned panics again, and the unit restarts clean.

use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Takes a [Mutex]; one poisoned by a panic panics.
pub(crate) trait Guarded<T: ?Sized> {
    /// The guard of the lock.
    fn held(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Guarded<T> for Mutex<T> {
    fn held(&self) -> MutexGuard<'_, T> {
        // spirit-level: allow(panic-in-library) a poisoned lock panics, as the assertion policy says; the unit restarts clean
        self.lock().unwrap_or_else(|p| panic!("a panic poisoned this lock: {p}"))
    }
}

/// Takes an [RwLock]; one poisoned by a panic panics.
pub(crate) trait Shared<T: ?Sized> {
    /// A guard for reading.
    fn reading(&self) -> RwLockReadGuard<'_, T>;
    /// The guard for writing.
    fn writing(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> Shared<T> for RwLock<T> {
    fn reading(&self) -> RwLockReadGuard<'_, T> {
        // spirit-level: allow(panic-in-library) a poisoned lock panics, as the assertion policy says; the unit restarts clean
        self.read().unwrap_or_else(|p| panic!("a panic poisoned this lock: {p}"))
    }

    fn writing(&self) -> RwLockWriteGuard<'_, T> {
        // spirit-level: allow(panic-in-library) a poisoned lock panics, as the assertion policy says; the unit restarts clean
        self.write().unwrap_or_else(|p| panic!("a panic poisoned this lock: {p}"))
    }
}
