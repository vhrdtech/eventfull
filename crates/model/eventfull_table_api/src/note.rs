//! What a module tells the person beside its numbers.

use shrink_wrap::prelude::*;

use crate::ColumnAt;

/// A sentence for the person.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Note<'i> {
    /// How serious it is.
    pub level: NoteLevel,
    /// What it is about.
    pub place: Place,
    /// The sentence. At most [SENTENCE_MAX](crate::SENTENCE_MAX).
    pub text: &'i str,
}

/// How serious a note is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum NoteLevel {
    /// Worth knowing: the history a file holds, how many cells were changed.
    Told,
    /// The numbers are there, and the person should look at them before they rely on them.
    Doubtful,
    /// What was asked for could not be done at this place. The rest holds.
    Failed,
}

/// What a note, a figure or an error is about.
///
/// The places count in the tables a module describes for a note or a figure, and in those of the request for an error.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Place {
    /// All of it.
    All,
    /// A table.
    Table(u16),
    /// A column.
    Column(ColumnAt),
    /// A band a step gave, by its place in the list.
    Band(u16),
}
