//! Reads that wait and can be called back: [ReadWait].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::view::{Missed, ReadsFor};
use crate::marks::Marks;
use crate::sync::Mutex;

/// Reads that wait for bytes of another PC until they are called back, such as those of a player: a seek, a pause or its
/// end does not sit behind a read that waits.
///
/// Its clones are the same one. Files of this PC never wait, and never touch it.
#[derive(Clone)]
pub struct ReadWait(Arc<Waited>);

/// What the clones of a [ReadWait] share.
struct Waited {
    told: Arc<dyn Fn() + Send + Sync>,
    ended: AtomicBool,
    /// Once ended, no read of a file inside gives bytes, those that are here neither ([ReadWait::stopping])
    stops: bool,
    /// Reads that lack bytes now
    lacking: AtomicUsize,
    /// The worst since the last [ReadWait::take_missed]
    missed: Mutex<Option<Missed>>,
}

impl ReadWait {
    /// `told` is called when a read inside starts to lack bytes and when it no longer does, on the thread that reads. The
    /// files hold no lock then, but the reader may hold one of its own: `told` is short and reads nothing.
    pub fn new(told: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::made(told, false)
    }

    /// One that tells nobody, whose reads of files stop at [Self::end], also of bytes that are here: work of many reads is
    /// called back between two of them.
    pub(crate) fn stopping() -> Self {
        Self::made(Arc::new(|| {}), true)
    }

    fn made(told: Arc<dyn Fn() + Send + Sync>, stops: bool) -> Self {
        Self(Arc::new(Waited {
            told,
            stops,
            ended: AtomicBool::new(false),
            lacking: AtomicUsize::new(0),
            missed: Mutex::new(Marks::Off.lock("wait.missed"), Default::default()),
        }))
    }

    /// Run `f`, whose reads on this thread wait for bytes that are not here, also inside
    /// [ReadView::read](super::ReadView::read), until [Self::end].
    pub fn read<R>(&self, f: impl FnOnce() -> R) -> R {
        ReadsFor::Wait(self.clone()).run(f)
    }

    /// The read that waits inside now, and every later one, gives [NotHere](super::NotHere) instead of waiting, until
    /// [Self::again]. A read whose bytes are here gives them as ever; the bytes a read called back lacked are not fetched for
    /// it any more.
    pub fn end(&self) {
        self.0.ended.store(true, Ordering::Release);
    }

    /// Reads inside wait again after [Self::end].
    pub fn again(&self) {
        self.0.ended.store(false, Ordering::Release);
    }

    /// Whether reads inside don't wait now ([Self::end]). What an implementation of [StoreFiles](super::StoreFiles) asks
    /// again and again while a read waits.
    pub fn is_ended(&self) -> bool {
        self.0.ended.load(Ordering::Acquire)
    }

    /// Whether both are clones of one.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Whether this thread reads for one made by [Self::stopping] that ended.
    pub(crate) fn is_stopped_here() -> bool {
        ReadsFor::is_waited_by(|wait| wait.0.stops && wait.is_ended())
    }

    /// Whether a read inside lacks bytes now.
    pub fn is_waiting(&self) -> bool {
        self.0.lacking.load(Ordering::Acquire) > 0
    }

    /// What the reads of this thread wait by; None outside of [Self::read], and inside a
    /// [ReadView::read](super::ReadView::read) within it.
    pub fn current() -> Option<Self> {
        match ReadsFor::current()? {
            ReadsFor::Wait(wait) => Some(wait),
            ReadsFor::View(_) => None,
        }
    }

    /// The worst answer about bytes that are away a read inside got since the last call, those [Self::end] called back
    /// among them; None when every byte came. As [ReadView::take_missed](super::ReadView::take_missed).
    pub fn take_missed(&self) -> Option<Missed> {
        self.0.missed.held("no panic holds what a wait missed").take()
    }

    pub(super) fn note_missed(&self, missed: Missed) {
        let mut worst = self.0.missed.held("no panic holds what a wait missed");
        *worst = (*worst).max(Some(missed));
    }

    /// A read inside lacks bytes until the answer is dropped. What an implementation of
    /// [StoreFiles](super::StoreFiles) says when a read starts to wait.
    pub fn lacking(&self) -> Lacking {
        if self.0.lacking.fetch_add(1, Ordering::AcqRel) == 0 {
            (self.0.told)();
        }
        Lacking(self.clone())
    }
}

impl Default for ReadWait {
    /// One that tells nobody.
    fn default() -> Self {
        Self::new(Arc::new(|| {}))
    }
}

impl core::fmt::Debug for ReadWait {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ReadWait")
            .field("ended", &self.is_ended())
            .field("waiting", &self.is_waiting())
            .finish_non_exhaustive()
    }
}

/// A read of a [ReadWait] that lacks bytes ([ReadWait::lacking]).
#[derive(Debug)]
pub struct Lacking(ReadWait);

impl Drop for Lacking {
    fn drop(&mut self) {
        if self.0.0.lacking.fetch_sub(1, Ordering::AcqRel) == 1 {
            (self.0.0.told)();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{NotHere, ReadView};

    /// The innermost of a view and a wait holds, and the one around it again after.
    #[test]
    fn a_wait_and_a_view_take_turns() {
        let (view, wait) = (ReadView::new(), ReadWait::default());
        view.read(|| {
            wait.read(|| {
                assert!(ReadWait::current().is_some());
                assert!(ReadView::current().is_none(), "reads wait inside a view");
                ReadView::waiting(|| assert!(ReadWait::current().is_some(), "still called back"));
                view.read(|| assert!(ReadWait::current().is_none()));
            });
            assert!(ReadWait::current().is_none());
            assert!(ReadView::current().is_some());
        });
    }

    /// Told once when the first read starts to lack bytes and once when the last one ends.
    #[test]
    fn a_wait_tells_when_it_starts_and_stops() {
        let told = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&told);
        let wait = ReadWait::new(Arc::new(move || _ = counted.fetch_add(1, Ordering::Relaxed)));
        let (a, b) = (wait.lacking(), wait.clone().lacking());
        assert!(wait.is_waiting());
        assert_eq!(told.load(Ordering::Relaxed), 1);
        drop(a);
        assert!(wait.is_waiting());
        drop(b);
        assert!(!wait.is_waiting());
        assert_eq!(told.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_wait_says_what_it_missed() {
        let wait = ReadWait::default();
        wait.read(|| drop(std::io::Error::from(NotHere { path: "a".into(), range: 0..1 })));
        assert_eq!(wait.clone().take_missed(), Some(Missed::NotHere));
        assert_eq!(wait.take_missed(), None, "told once");
    }
}
