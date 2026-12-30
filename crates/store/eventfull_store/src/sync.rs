//! Locks taken one way: a lock that a panic poisoned panics again, and the unit restarts clean; a wait for one that was
//! long is a mark.
//!
//! Each call names its lock in `why`, and the panic points at the caller, so a poisoned lock is told apart from the
//! others. A lock is first tried: a free one costs nothing more. One that another thread holds is waited for, and a
//! wait of [WAIT_MARKED_MIN] or longer is a span `store.lock.wait` with the lock's name, unless its store's marks are
//! off ([Marks]).

use std::fmt;
use std::sync::{LockResult, MutexGuard, PoisonError, RwLockReadGuard, RwLockWriteGuard, TryLockError, TryLockResult};

use exact_units::Nanos;
use logweaver_marks::{ArgKind, Callsite, Field, Level, Privacy};

use crate::marks::Marks;

/// The shortest wait for a lock that is a mark: 10 us.
const WAIT_MARKED_MIN: Nanos<u64> = Nanos::new(10_000);

static WAIT: Callsite = Callsite::span("store.lock.wait")
    .with_level(Level::Debug)
    .with_fields(&[Field::new("lock", ArgKind::Str).with_privacy(Privacy::Plain)])
    .at(module_path!(), file!(), line!());

/// What a wait for a lock is marked with: the lock's name, and whether its store's marks are on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Site {
    name: &'static str,
    marks: Marks,
}

impl Marks {
    /// The site of the lock named `name` of a store with these marks.
    pub(crate) const fn lock(self, name: &'static str) -> Site {
        Site { name, marks: self }
    }
}

impl Site {
    /// The guard `free` gives at once, or the one `wait` waits for.
    #[inline]
    #[track_caller]
    fn take<G>(self, why: &str, free: TryLockResult<G>, wait: impl FnOnce() -> LockResult<G>) -> G {
        match free {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => self.waited(why, wait),
            Err(TryLockError::Poisoned(p)) => poisoned(why, &p),
        }
    }

    /// Waits for a lock another thread holds, and marks a long wait.
    #[cold]
    #[track_caller]
    fn waited<G>(self, why: &str, wait: impl FnOnce() -> LockResult<G>) -> G {
        let since = self.marks.is_on().then(|| logweaver_marks::since(&WAIT));
        let taken = wait();
        if let Some(since) = since {
            since.end_past(WAIT_MARKED_MIN, |span| {
                span.str(0, self.name);
            });
        }
        match taken {
            Ok(guard) => guard,
            Err(p) => poisoned(why, &p),
        }
    }
}

#[cold]
#[track_caller]
fn poisoned<G>(why: &str, p: &PoisonError<G>) -> ! {
    // spirit-level: allow(panic-in-library) a poisoned lock panics, as the assertion policy says; the unit restarts clean
    panic!("{why}: {p}")
}

/// A [std::sync::Mutex] whose long waits are marks; one poisoned by a panic panics.
pub(crate) struct Mutex<T: ?Sized> {
    site: Site,
    inner: std::sync::Mutex<T>,
}

impl<T> Mutex<T> {
    pub(crate) const fn new(site: Site, value: T) -> Self {
        Self { site, inner: std::sync::Mutex::new(value) }
    }
}

impl<T: ?Sized> Mutex<T> {
    /// The guard of the lock.
    #[inline]
    #[track_caller]
    pub(crate) fn held(&self, why: &str) -> MutexGuard<'_, T> {
        self.site.take(why, self.inner.try_lock(), || self.inner.lock())
    }

    /// The guard of a lock that stores share, taken for one with `marks`.
    #[inline]
    #[track_caller]
    pub(crate) fn held_for(&self, marks: Marks, why: &str) -> MutexGuard<'_, T> {
        marks.lock(self.site.name).take(why, self.inner.try_lock(), || self.inner.lock())
    }

    /// The guard of the lock, waited for; None where a panic poisoned it: for a drop, which must not panic.
    pub(crate) fn held_unless_poisoned(&self) -> Option<MutexGuard<'_, T>> {
        self.inner.lock().ok()
    }

    /// The guard if nobody holds the lock.
    pub(crate) fn try_lock(&self) -> TryLockResult<MutexGuard<'_, T>> {
        self.inner.try_lock()
    }

    /// Whether the waits for it are marks: what is made beside it takes the same.
    pub(crate) const fn marks(&self) -> Marks {
        self.site.marks
    }

    /// The value, which nobody else reaches meanwhile.
    pub(crate) fn get_mut(&mut self) -> LockResult<&mut T> {
        self.inner.get_mut()
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for Mutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt(f)
    }
}

/// A [std::sync::RwLock] whose long waits are marks; one poisoned by a panic panics.
pub(crate) struct RwLock<T: ?Sized> {
    site: Site,
    inner: std::sync::RwLock<T>,
}

impl<T> RwLock<T> {
    pub(crate) const fn new(site: Site, value: T) -> Self {
        Self { site, inner: std::sync::RwLock::new(value) }
    }
}

impl<T: ?Sized> RwLock<T> {
    /// Whether the waits for it are marks.
    pub(crate) const fn marks(&self) -> Marks {
        self.site.marks
    }

    /// A guard for reading.
    #[inline]
    #[track_caller]
    pub(crate) fn reading(&self, why: &str) -> RwLockReadGuard<'_, T> {
        self.site.take(why, self.inner.try_read(), || self.inner.read())
    }

    /// The guard for writing.
    #[inline]
    #[track_caller]
    pub(crate) fn writing(&self, why: &str) -> RwLockWriteGuard<'_, T> {
        self.site.take(why, self.inner.try_write(), || self.inner.write())
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for RwLock<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use logweaver_marks::fakes::{Collect, Owned};
    use logweaver_marks::{Filter, Level};

    use super::{Mutex, RwLock, WAIT_MARKED_MIN};
    use crate::marks::Marks;

    /// The text of the panic `f` raises.
    fn panic_text(f: impl FnOnce()) -> String {
        let p = catch_unwind(AssertUnwindSafe(f)).expect_err("a panic");
        p.downcast_ref::<String>().cloned().expect("a formatted panic message")
    }

    #[test]
    fn a_poisoned_lock_panics_with_its_own_message() {
        let m = Mutex::new(Marks::On.lock("counter"), 0);
        catch_unwind(AssertUnwindSafe(|| {
            let _g = m.held("never poisoned yet");
            panic!("poisons it");
        }))
        .expect_err("the panic poisons the lock");
        assert!(panic_text(|| drop(m.held("the counter"))).starts_with("the counter: "));
        let r = RwLock::new(Marks::On.lock("table"), 0);
        catch_unwind(AssertUnwindSafe(|| {
            let _g = r.writing("never poisoned yet");
            panic!("poisons it");
        }))
        .expect_err("the panic poisons the lock");
        assert!(panic_text(|| drop(r.reading("the table, read"))).starts_with("the table, read: "));
        assert!(panic_text(|| drop(r.writing("the table, written"))).starts_with("the table, written: "));
    }

    /// A lock found held is waited for, here until its holder lets go after more than the shortest marked wait.
    fn waits_on(marks: Marks) -> Vec<logweaver_marks::fakes::Kept> {
        let m = Mutex::new(marks.lock("counter"), 0);
        let holder = m.held("not poisoned");
        let taken = m.site.take("not poisoned", m.try_lock(), || {
            let began = std::time::Instant::now();
            while began.elapsed() < std::time::Duration::from_nanos(2 * WAIT_MARKED_MIN.get()) {
                std::hint::spin_loop();
            }
            drop(holder);
            m.inner.lock()
        });
        drop(taken);
        let mut sink = Collect::default();
        logweaver_marks::Drain::new().drain(&mut sink);
        sink.marks
    }

    #[test]
    fn a_long_wait_is_a_mark_and_a_free_lock_none() {
        logweaver_marks::set_filter(Filter::up_to(Level::Trace));
        drop(Mutex::new(Marks::On.lock("free"), 0).held("not poisoned"));
        assert_eq!(waits_on(Marks::Off).len(), 0, "a store with marks off, and a free lock before it");
        let [wait] = waits_on(Marks::On).try_into().expect("one mark");
        assert_eq!(wait.args, [(0, Owned::Str("counter".to_owned()))]);
        assert!(wait.end.get() - wait.start.get() >= WAIT_MARKED_MIN.get(), "{wait:?}");
    }
}
