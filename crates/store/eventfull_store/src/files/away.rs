//! Bytes a read did not get though nothing is wrong with them: [NotHere] and [LinkError].
//!
//! Files of another PC give one of the two inside the [io::Error] of a read. The store then answers
//! [StoreError::NotHere](crate::StoreError::NotHere) or [StoreError::Link](crate::StoreError::Link), keeps neither as a
//! fact about the file, and finds the bytes at the next read once they are there. [NotHere::of] and [LinkError::of] find
//! them in the error of any crate above that names its cause.

use std::any::Any;
use std::cell::RefCell;
use std::error::Error;
use std::io;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::RunId;
use ww_tape::ReadError;
use ww_tape_fs::FsError;

use super::view::{Missed, ReadsFor};
use crate::error::StoreError;
use crate::sources::PieceError;

/// Bytes of a file that are not on this PC yet, met by a read that does not wait
/// ([ReadView::read](super::ReadView::read)).
///
/// They were asked for, and the same read succeeds once they came. A read that waited gives it too, when it is called back
/// ([ReadWait::end](super::ReadWait::end)). It is neither damage nor a fault of the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotHere {
    /// The file, as the store names it.
    pub path: PathBuf,
    /// The bytes of the file, from the first one missing to past the last.
    pub range: Range<u64>,
}

/// The other PC gave nothing: it is not reached, it refuses, it no longer has these bytes, or they came too late for a
/// read that waited.
///
/// It says nothing of the file's bytes, so nothing is kept of it: the next read asks again.
#[derive(Debug, Clone)]
pub struct LinkError {
    /// The file or folder, as the store names it.
    pub path: PathBuf,
    /// The bytes the read waited for; None when it asked for no bytes, or for a file whose bytes are refused.
    pub range: Option<Range<u64>>,
    /// Why, as the files' own implementation says.
    pub cause: Arc<dyn Error + Send + Sync>,
}

impl NotHere {
    /// The [NotHere] that `error` is or was caused by.
    pub fn of<'e>(error: &'e (dyn Error + 'static)) -> Option<&'e Self> {
        cause_of(error)
    }
}

impl LinkError {
    /// The [LinkError] that `error` is or was caused by.
    pub fn of<'e>(error: &'e (dyn Error + 'static)) -> Option<&'e Self> {
        cause_of(error)
    }

    /// It as the error of a read, of kind `kind`. The [ReadView](super::ReadView) the thread reads for notes it.
    pub fn into_io(self, kind: io::ErrorKind) -> io::Error {
        note(|| Away::Link(self.clone()), Missed::Link);
        io::Error::new(kind, self)
    }
}

impl From<NotHere> for io::Error {
    /// Of kind [io::ErrorKind::WouldBlock], which a follower takes for bytes on their way. The
    /// [ReadView](super::ReadView) the thread reads for notes it.
    fn from(e: NotHere) -> Self {
        note(|| Away::NotHere(e.clone()), Missed::NotHere);
        Self::new(io::ErrorKind::WouldBlock, e)
    }
}

/// Why bytes are away.
#[derive(Debug, Clone)]
enum Away {
    NotHere(NotHere),
    Link(LinkError),
    /// A run that a thread of the store opens now
    Opening(RunId),
}

impl From<Away> for StoreError {
    fn from(e: Away) -> Self {
        match e {
            Away::NotHere(e) => Self::NotHere(e),
            Away::Link(e) => Self::Link(e),
            Away::Opening(run) => Self::Opening { run },
        }
    }
}

/// What the thread's reads met of bytes that are away.
///
/// A reader takes a file it cannot read for damaged and goes on without it, which is right for a disk and wrong for
/// bytes that come later. What keeps an answer made so asks here first ([whole]) and keeps none.
#[derive(Default)]
struct Met {
    /// The first one since the innermost [met] began
    first: Option<Away>,
    worst: Option<Missed>,
    /// Inside [unsaid]
    quiet: bool,
}

// What the thread's reads met; taken by [met] alone, and never outlives the read it is asked around
thread_local! {
    static MET: RefCell<Met> = const { RefCell::new(Met { first: None, worst: None, quiet: false }) };
}

/// Keep that a read on this thread met bytes that are away.
fn note(away: impl FnOnce() -> Away, missed: Missed) {
    let said = MET.with_borrow_mut(|m| {
        if !m.quiet {
            m.worst = m.worst.max(Some(missed));
            m.first.get_or_insert_with(away);
        }
        !m.quiet
    });
    if said && let Some(reads) = ReadsFor::current() {
        reads.note_missed(missed);
    }
}

/// Puts back what the thread met before, and with it what it met since, also when a read panics.
struct Outer(Met);

impl Outer {
    fn start(quiet: bool) -> Self {
        Self(MET.replace(Met { quiet, ..Met::default() }))
    }
}

impl Drop for Outer {
    fn drop(&mut self) {
        let before = std::mem::take(&mut self.0);
        // a quiet read noted nothing
        let inside = MET.take();
        MET.set(Met {
            first: before.first.or(inside.first),
            worst: before.worst.max(inside.worst),
            ..before
        });
    }
}

/// What `f` gives, and the first answer about bytes that are away its reads on this thread met, whether `f` says so or
/// went on without them.
pub(crate) fn met<R>(f: impl FnOnce() -> R) -> (R, Option<StoreError>) {
    let _outer = Outer::start(false);
    let out = f();
    let first = MET.with_borrow(|m| m.first.clone());
    (out, first.map(StoreError::from))
}

/// The answer of `f`, and the worst its reads lacked: what is kept of them is read again once that came.
pub(crate) fn lacking<R>(f: impl FnOnce() -> R) -> (R, Option<Missed>) {
    let _outer = Outer::start(false);
    let out = f();
    let worst = MET.with_borrow(|m| m.worst);
    (out, worst)
}

/// [lacking], for a part of an answer that says itself what it lacks: what is made of the rest is whole without it.
pub(crate) fn apart<R>(f: impl FnOnce() -> R) -> (R, Option<Missed>) {
    let _outer = Outer::start(false);
    let out = f();
    (out, MET.take().worst)
}

/// That run `run` is still being opened, noted as bytes that are away are.
pub(crate) fn opening(run: RunId) -> StoreError {
    note(|| Away::Opening(run), Missed::Opening);
    StoreError::Opening { run }
}

/// That what was read of a run is older than what is being opened: the view alone is told, for the answer is whole.
pub(crate) fn older() {
    if let Some(reads) = ReadsFor::current() {
        reads.note_missed(Missed::Opening);
    }
}

/// `why`, an answer about bytes that are away, given once more and noted as the first time; as a read that failed for any
/// other.
pub(crate) fn said(why: &Arc<StoreError>) -> StoreError {
    match &**why {
        StoreError::NotHere(e) => {
            note(|| Away::NotHere(e.clone()), Missed::NotHere);
            StoreError::NotHere(e.clone())
        }
        StoreError::Link(e) => {
            note(|| Away::Link(e.clone()), Missed::Link);
            StoreError::Link(e.clone())
        }
        _ => StoreError::Read(Box::new(Arc::clone(why))),
    }
}

/// What `f` gives when every byte its reads on this thread asked for was here, else why one was not: an answer made
/// without it is not to be kept, nor to be taken for damage.
pub(crate) fn whole<T>(f: impl FnOnce() -> Result<T, StoreError>) -> Result<T, StoreError> {
    match met(f) {
        (Err(e), _) if e.is_away() => Err(e),
        (_, Some(away)) => Err(away),
        (out, None) => out,
    }
}

/// What `f` gives, a read of a file's bytes made ahead of their use: bytes away are no loss to it, the read that needs
/// them says so.
pub(crate) fn unsaid<R>(f: impl FnOnce() -> R) -> R {
    let _outer = Outer::start(true);
    f()
}

/// The first error of type `T` among `error` and its causes.
fn cause_of<'e, T: Error + 'static>(error: &'e (dyn Error + 'static)) -> Option<&'e T> {
    let mut next = Some(error);
    while let Some(e) = next {
        if let Some(found) = e.downcast_ref::<T>() {
            return Some(found);
        }
        // a tape's error does not name its source as its cause
        if let Some(tape) = e.downcast_ref::<ReadError<FsError>>() {
            next = source_of(tape);
            continue;
        }
        if let Some(tape) = e.downcast_ref::<ReadError<PieceError>>() {
            next = source_of(tape);
            continue;
        }
        // an io::Error gives its cause's own cause as its source: the cause itself is asked for
        let inside = e.downcast_ref::<io::Error>().and_then(io::Error::get_ref);
        next = match inside {
            Some(inner) => {
                let inner: &'e (dyn Error + 'static) = inner;
                Some(inner)
            }
            None => e.source(),
        };
    }
    None
}

/// The error of the bytes' source, when that is why a tape doesn't read.
fn source_of<E: Error + 'static>(e: &ReadError<E>) -> Option<&(dyn Error + 'static)> {
    match e {
        ReadError::Source(source) => Some(source),
        _ => None,
    }
}

/// `e` as an error, when it is one a piece of a store gives.
pub(crate) fn as_error(e: &dyn Any) -> Option<&(dyn Error + 'static)> {
    if let Some(e) = e.downcast_ref::<FsError>() {
        return Some(e);
    }
    let e: &(dyn Error + 'static) = e.downcast_ref::<PieceError>()?;
    Some(e)
}

impl core::fmt::Display for NotHere {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}: bytes {} to {} are not here yet", self.path.display(), self.range.start, self.range.end)
    }
}

impl Error for NotHere {}

impl core::fmt::Display for LinkError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}: the other PC gave nothing: {}", self.path.display(), self.cause)
    }
}

impl Error for LinkError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        let cause: &(dyn Error + 'static) = &*self.cause;
        Some(cause)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ReadView, StoreError};

    fn not_here() -> NotHere {
        NotHere { path: "a.wwt".into(), range: 3..9 }
    }

    /// Found through every layer that carries it: an io::Error, the file layer's error, the store's.
    #[test]
    fn it_is_found_in_the_errors_around_it() {
        let io: io::Error = not_here().into();
        assert_eq!(io.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(NotHere::of(&io), Some(&not_here()));
        let fs = FsError::Io { what: "reading", path: "a.wwt".into(), error: io };
        assert_eq!(NotHere::of(&fs), Some(&not_here()));
        assert!(LinkError::of(&fs).is_none());
        let tape = ww_tape::ReadError::Source(fs);
        assert_eq!(NotHere::of(&tape), Some(&not_here()));
        let store = StoreError::read(tape);
        assert!(matches!(&store, StoreError::NotHere(n) if *n == not_here()), "{store:?}");
        assert_eq!(NotHere::of(&store), Some(&not_here()));
    }

    /// An error of the link is neither missing bytes nor a failed read of a disk.
    #[test]
    fn an_error_of_the_link_is_an_answer_of_its_own() {
        let link = LinkError {
            path: "a.wwt".into(),
            range: Some(3..9),
            cause: Arc::new(io::Error::other("down")),
        };
        let e = StoreError::read(link.into_io(io::ErrorKind::NotConnected));
        assert!(matches!(&e, StoreError::Link(l) if l.range == Some(3..9)), "{e:?}");
        assert!(e.is_away() && NotHere::of(&e).is_none());
        let disk = StoreError::read(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(matches!(disk, StoreError::Read(_)) && !disk.is_away());
    }

    /// A read that went on without bytes that are away is not whole, whatever it says, and what it met reaches the reads
    /// around it.
    #[test]
    fn a_read_that_went_on_without_bytes_is_not_whole() {
        let swallowed = || drop(io::Error::from(not_here()));
        let (kept, outer) = met(|| {
            whole(|| {
                swallowed();
                Ok(3)
            })
        });
        assert!(matches!(kept, Err(StoreError::NotHere(n)) if n == not_here()));
        assert!(matches!(outer, Some(StoreError::NotHere(_))), "{outer:?}");
        let refused: Result<(), _> = whole(|| {
            swallowed();
            Err(StoreError::NoLongerHeld { piece: 1 })
        });
        assert!(matches!(refused, Err(StoreError::NotHere(_))), "the refusal came of it: {refused:?}");
        assert!(matches!(whole(|| Ok(4)), Ok(4)), "nothing of a read before");
        let own: Result<(), _> = whole(|| Err(StoreError::NoLongerHeld { piece: 1 }));
        assert!(matches!(own, Err(StoreError::NoLongerHeld { piece: 1 })), "{own:?}");
    }

    /// A read ahead of its use says nothing, also to the view, and leaves what was met before.
    #[test]
    fn a_read_ahead_says_nothing() {
        let view = ReadView::new();
        let ((), said) = view.read(|| met(|| unsaid(|| drop(io::Error::from(not_here())))));
        assert!(said.is_none(), "{said:?}");
        assert_eq!(view.take_missed(), None);
        let ((), said) = met(|| {
            drop(io::Error::from(not_here()));
            unsaid(|| ());
        });
        assert!(matches!(said, Some(StoreError::NotHere(_))), "{said:?}");
    }
}
