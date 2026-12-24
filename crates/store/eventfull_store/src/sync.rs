//! Locks taken one way: a lock that a panic poisoned panics again, and the unit restarts clean.
//!
//! Each call names its lock in `why`, and the panic points at the caller, so a poisoned lock is told apart from the
//! others.

use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Takes a [Mutex]; one poisoned by a panic panics with `why`.
pub(crate) trait Guarded<T: ?Sized> {
    /// The guard of the lock.
    fn held(&self, why: &str) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Guarded<T> for Mutex<T> {
    #[track_caller]
    fn held(&self, why: &str) -> MutexGuard<'_, T> {
        // spirit-level: allow(panic-in-library) a poisoned lock panics, as the assertion policy says; the unit restarts clean
        match self.lock() {
            Ok(guard) => guard,
            Err(p) => panic!("{why}: {p}"),
        }
    }
}

/// Takes an [RwLock]; one poisoned by a panic panics with `why`.
pub(crate) trait Shared<T: ?Sized> {
    /// A guard for reading.
    fn reading(&self, why: &str) -> RwLockReadGuard<'_, T>;
    /// The guard for writing.
    fn writing(&self, why: &str) -> RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> Shared<T> for RwLock<T> {
    #[track_caller]
    fn reading(&self, why: &str) -> RwLockReadGuard<'_, T> {
        // spirit-level: allow(panic-in-library) a poisoned lock panics, as the assertion policy says; the unit restarts clean
        match self.read() {
            Ok(guard) => guard,
            Err(p) => panic!("{why}: {p}"),
        }
    }

    #[track_caller]
    fn writing(&self, why: &str) -> RwLockWriteGuard<'_, T> {
        // spirit-level: allow(panic-in-library) a poisoned lock panics, as the assertion policy says; the unit restarts clean
        match self.write() {
            Ok(guard) => guard,
            Err(p) => panic!("{why}: {p}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Mutex, RwLock};

    use super::{Guarded, Shared};

    /// The text of the panic `f` raises.
    fn panic_text(f: impl FnOnce()) -> String {
        let p = catch_unwind(AssertUnwindSafe(f)).expect_err("a panic");
        p.downcast_ref::<String>().cloned().expect("a formatted panic message")
    }

    #[test]
    fn a_poisoned_lock_panics_with_its_own_message() {
        let m = Mutex::new(0);
        catch_unwind(AssertUnwindSafe(|| {
            let _g = m.held("never poisoned yet");
            panic!("poisons it");
        }))
        .expect_err("the panic poisons the lock");
        assert!(panic_text(|| drop(m.held("the counter"))).starts_with("the counter: "));
        let r = RwLock::new(0);
        catch_unwind(AssertUnwindSafe(|| {
            let _g = r.writing("never poisoned yet");
            panic!("poisons it");
        }))
        .expect_err("the panic poisons the lock");
        assert!(panic_text(|| drop(r.reading("the table, read"))).starts_with("the table, read: "));
        assert!(panic_text(|| drop(r.writing("the table, written"))).starts_with("the table, written: "));
    }
}
