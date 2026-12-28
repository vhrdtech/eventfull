//! Marks of the store's own operations (CORE-32), recorded with [logweaver_marks] while a filter selects them.
//!
//! Each span and instant is declared where the work is done, named `store.` and what it is: `store.read`,
//! `store.parse`, `store.seal`, `store.cache.hit`. Openings and waits for another PC are at the info level, single
//! reads, parses, seals and waits at debug, hits at trace. No mark names a file: a path is private, so a piece is its
//! number.
//!
//! A project whose options turn its marks off ([Marks::Off]) records none, whichever thread works for it: a trace kept
//! in a store and read while it grows would mark its own reads.

use logweaver_marks::{FieldValue, Span, Suppressed, kind, span};

/// Whether a store marks its own operations ([ProjectOptions::marks](crate::ProjectOptions::marks)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Marks {
    /// Its reads, parses, waits and seals are marks of the crate `eventfull_store`, recorded while the process's
    /// filter selects them. Not selected, a mark costs one relaxed load.
    #[default]
    On,
    /// It records none, whatever the filter says: for the store that holds the marks.
    Off,
}

impl Marks {
    /// The span `open` opens; none while the store's marks are off.
    #[inline]
    pub(crate) fn span(self, open: impl FnOnce() -> Span) -> Marked {
        Marked(self.is_on().then(open))
    }

    /// Makes the instant `mark` marks; none while the store's marks are off.
    #[inline]
    pub(crate) fn note(self, mark: impl FnOnce()) {
        if self.is_on() {
            mark();
        }
    }

    /// Held around work for the store in code that knows nothing of this choice, and for life by a thread of the
    /// store's own: with the marks off, the thread records none.
    pub(crate) fn hush(self) -> Option<Suppressed> {
        (!self.is_on()).then(logweaver_marks::suppress)
    }

    /// The span of a project's opening.
    pub(crate) fn opening(self) -> Marked {
        self.span(|| span!("store.project.open"))
    }

    pub(crate) const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

/// An open span of a store's operation, ended when it drops; nothing for a store whose marks are off.
#[derive(Debug)]
#[must_use = "the span ends when it drops"]
pub(crate) struct Marked(Option<Span>);

impl Marked {
    /// Sets the field `name`, declared as `_`, to `value`.
    #[inline]
    pub(crate) fn set<V: FieldValue<kind::U64>>(&mut self, name: &'static str, value: V) {
        if let Some(span) = &mut self.0 {
            span.field::<kind::U64, _>(name, &value);
        }
    }
}
