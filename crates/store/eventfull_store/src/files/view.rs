//! Whether a read waits for bytes that are not on this PC: [ReadView].
//!
//! A read waits by default: an opening, a player and an export do, each on a thread that may wait. What draws reads
//! inside [ReadView::read] instead. Every read of the store on that thread then answers at once, whichever reader, cache or
//! timeline it goes through, and gives [NotHere](super::NotHere) for bytes that are not here. They are asked for in the
//! background, for that view.
//!
//! The choice goes with the thread and not with a reader, because the readers of a store share the runs they opened: one
//! run's index serves a lane that must not wait and an export that does. Files of this PC answer from the disk either way.
//! What waits and must be free to stop waiting, such as a player at a seek, reads inside [ReadWait::read].

use std::any::Any;
use std::cell::RefCell;
use std::sync::Arc;

use super::wait::ReadWait;
use crate::marks::Marks;
use crate::sync::Mutex;

/// A part of the screen that reads without waiting, such as a lane.
///
/// Its clones are the same view. What it asked for is fetched before what a waiting read needs, and no longer once the
/// last clone is dropped.
#[derive(Clone)]
pub struct ReadView(Arc<Viewed>);

/// What the clones of a [ReadView] share.
struct Viewed {
    /// By the number of the files
    asked: Mutex<Vec<(u64, Arc<dyn SourceView>)>>,
    /// The worst since the last [ReadView::take_missed]
    missed: Mutex<Option<Missed>>,
}

/// What a read inside a [ReadView] lacked: the later one is the worse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Missed {
    /// A run that is still being opened ([RunOpener](crate::RunOpener)).
    Opening,
    /// Bytes that are on their way ([NotHere](super::NotHere)).
    NotHere,
    /// Bytes the other PC does not give now ([LinkError](super::LinkError)).
    Link,
}

/// What an implementation of [StoreFiles](super::StoreFiles) keeps of a [ReadView]: what the view asked its files for.
pub trait SourceView: Any + Send + Sync {
    /// The view shows something else now ([ReadView::renew]).
    fn renew(&self);

    /// [ReadView::answered] of these files.
    fn answered(&self) -> u64;
}

/// For whom a thread reads.
#[derive(Clone)]
pub(super) enum ReadsFor {
    View(ReadView),
    Wait(ReadWait),
}

// For whom the thread reads; set by [ReadsFor::run] and [ReadView::waiting] alone, for as long as they run
thread_local! {
    static READS_FOR: RefCell<Option<ReadsFor>> = const { RefCell::new(None) };
}

impl ReadsFor {
    /// Run `f`, whose reads on this thread are for `self`.
    pub(super) fn run<R>(self, f: impl FnOnce() -> R) -> R {
        let _before = Before(READS_FOR.replace(Some(self)));
        f()
    }

    pub(super) fn current() -> Option<Self> {
        READS_FOR.with_borrow(Clone::clone)
    }

    /// Whether the thread reads for a wait that `is` says so of.
    pub(super) fn is_waited_by(is: impl FnOnce(&ReadWait) -> bool) -> bool {
        READS_FOR.with_borrow(|reads| matches!(reads, Some(Self::Wait(wait)) if is(wait)))
    }

    /// Keep that a read lacked bytes.
    pub(super) fn note_missed(&self, missed: Missed) {
        match self {
            Self::View(view) => view.note_missed(missed),
            Self::Wait(wait) => wait.note_missed(missed),
        }
    }
}

/// Puts back what the thread read for before, also when a read panics.
struct Before(Option<ReadsFor>);

impl Drop for Before {
    fn drop(&mut self) {
        READS_FOR.set(self.0.take());
    }
}

impl Default for ReadView {
    fn default() -> Self {
        Self::new()
    }
}

impl ReadView {
    /// A view that asked for nothing yet.
    pub fn new() -> Self {
        // of no store: neither lock is held for longer than a list takes a value
        Self(Arc::new(Viewed {
            asked: Mutex::new(Marks::Off.lock("view.asked"), Vec::new()),
            missed: Mutex::new(Marks::Off.lock("view.missed"), None),
        }))
    }

    /// Run `f`, whose reads on this thread never wait for another PC.
    ///
    /// A read of bytes that are not here gives [StoreError::NotHere](crate::StoreError::NotHere) and asks for them. Reads
    /// that `f` makes on other threads wait as ever.
    pub fn read<R>(&self, f: impl FnOnce() -> R) -> R {
        ReadsFor::View(self.clone()).run(f)
    }

    /// Run `f`, whose reads on this thread wait, also inside [Self::read]. Those of a [ReadWait] can still be called back.
    pub(crate) fn waiting<R>(f: impl FnOnce() -> R) -> R {
        if Self::current().is_none() {
            return f();
        }
        let _before = Before(READS_FOR.replace(None));
        f()
    }

    /// The view shows something else now, such as after a jump: what it asked for and did not get is not fetched, unless
    /// it asks again.
    pub fn renew(&self) {
        let asked: Vec<_> = self.0.asked.held("no panic holds a view's files").iter().map(|(_, v)| Arc::clone(v)).collect();
        for view in asked {
            view.renew();
        }
    }

    /// Moves each time a read inside the view that lacked bytes may find more than it did: something the view asked for
    /// came or is not given any more, or the link or the list of files changed. Bytes that came for others alone do not
    /// move it.
    ///
    /// It has moved by the time [StoreFiles::on_arrival](super::StoreFiles::on_arrival) tells. Taken before a read, it says
    /// later whether the read is worth making again; a run that opened does not move it ([Missed::Opening]).
    pub fn answered(&self) -> u64 {
        let asked = self.0.asked.held("no panic holds a view's files");
        asked.iter().fold(0, |sum, (_, v)| sum.wrapping_add(v.answered()))
    }

    /// The view this thread reads for; None where its reads wait. What an implementation of
    /// [StoreFiles](super::StoreFiles) asks at each read.
    pub fn current() -> Option<Self> {
        match ReadsFor::current()? {
            ReadsFor::View(view) => Some(view),
            ReadsFor::Wait(_) => None,
        }
    }

    /// The worst answer about bytes that are away a read inside this view, not one inside another view within it, got
    /// since the last call; None when every byte was here.
    ///
    /// It tells what a result does not: a reader or a cache may go on without the bytes it lacks. What was drawn from such
    /// reads is drawn again after [StoreFiles::arrivals](super::StoreFiles::arrivals) changed. Bytes read ahead of their
    /// use are not told of.
    pub fn take_missed(&self) -> Option<Missed> {
        self.0.missed.held("no panic holds what a view missed").take()
    }

    /// Keep that a read inside this view lacked bytes. [NotHere](super::NotHere) and [LinkError](super::LinkError) do so
    /// when they are made the error of a read.
    pub fn note_missed(&self, missed: Missed) {
        let mut worst = self.0.missed.held("no panic holds what a view missed");
        *worst = (*worst).max(Some(missed));
    }

    /// What the files numbered `files` ([Volume::Other](super::Volume::Other)) keep of this view, made by `make` when
    /// they keep nothing yet.
    pub fn of_files(&self, files: u64, make: impl FnOnce() -> Arc<dyn SourceView>) -> Arc<dyn SourceView> {
        let mut kept = self.0.asked.held("no panic holds a view's files");
        if let Some((_, view)) = kept.iter().find(|(of, _)| *of == files) {
            return Arc::clone(view);
        }
        let view = make();
        kept.push((files, Arc::clone(&view)));
        view
    }
}

impl core::fmt::Debug for ReadView {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ReadView").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{LinkError, NotHere};

    fn same(a: &ReadView, b: Option<&ReadView>) -> bool {
        b.is_some_and(|b| Arc::ptr_eq(&a.0, &b.0))
    }

    /// The view holds for the reads inside, the one around it again after, and no other thread sees it.
    #[test]
    fn a_view_lasts_as_long_as_its_reads() {
        let (outer, inner) = (ReadView::new(), ReadView::new());
        assert!(ReadView::current().is_none());
        outer.read(|| {
            assert!(same(&outer, ReadView::current().as_ref()));
            inner.read(|| assert!(same(&inner, ReadView::current().as_ref())));
            assert!(same(&outer, ReadView::current().as_ref()));
            ReadView::waiting(|| assert!(ReadView::current().is_none()));
            std::thread::scope(|s| {
                s.spawn(|| assert!(ReadView::current().is_none()));
            });
        });
        assert!(ReadView::current().is_none());
    }

    /// The worst of what a view's own reads lacked, told once, by any of its clones.
    #[test]
    fn a_view_says_what_it_missed() {
        let (outer, inner) = (ReadView::new(), ReadView::new());
        let not_here = || drop(std::io::Error::from(NotHere { path: "a".into(), range: 0..1 }));
        let link = || {
            let cause = Arc::new(std::io::Error::other("down"));
            drop(LinkError { path: "a".into(), range: None, cause }.into_io(std::io::ErrorKind::NotConnected));
        };
        outer.read(|| {
            inner.read(|| {
                link();
                not_here();
            });
            not_here();
        });
        assert_eq!(inner.clone().take_missed(), Some(Missed::Link));
        assert_eq!(inner.take_missed(), None, "told once");
        assert_eq!(outer.take_missed(), Some(Missed::NotHere), "not what the view within it missed");
        not_here();
        assert_eq!(outer.take_missed(), None, "read for no view");
    }
}
