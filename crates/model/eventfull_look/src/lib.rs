//! How the items of a type are shown, as data.
//!
//! A module states a [Look] for each kind of item it makes. An app shows the items by it without code of the module, also
//! years later from the file alone. An item without a [Look] is shown field by field.
//!
//! A text names a field of the item by its path in braces, as `{address}` or `{status.code:x}`. `{{` and `}}` are the
//! braces themselves. After the colon stands how a number is written: `x` in hex, `b` in binary, a digit for the
//! decimals. A unit comes from the type of the field.
//! In hex and in binary a quantity is its stored number, without a unit.
#![cfg_attr(not(feature = "std"), no_std)]

mod check;
#[cfg(feature = "std")]
mod find;
#[cfg(feature = "std")]
mod make;
mod run_look;
#[cfg(feature = "std")]
mod show;

use shrink_wrap::prelude::*;

pub use check::{LookError, LookPart, PATH_MAX, ROWS_MAX, TEXT_MAX, TextPart, VALUES_MAX, parts};
#[cfg(feature = "std")]
pub use find::find_stored;
#[cfg(feature = "std")]
pub use run_look::RunLookOwned;
pub use run_look::{CRATE, FLAG_ERROR, FLAG_WARNING, RUN_LOOK_PATH, RunLook, is_run_look};
#[cfg(feature = "std")]
pub use show::{ShowError, Shower, Shown, ShownField, ShownRow, ShownValue};

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

// SNAPSHOT_BUNDLE and SNAPSHOT_API_HASH: the bundle a run carries, so that its looks read without this crate
ww_api::own_snapshot!();

/// How the items of one type are shown. Each text but [line](Self::line) may be empty: then nothing is said.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Look<'i> {
    /// What a lane of the items holds, in a word or three: `CAN frames`.
    pub holds: &'i str,
    /// The same in a sentence, on hover.
    pub about: &'i str,
    /// An item in one line.
    pub line: &'i str,
    /// An item where the line does not fit.
    pub label: &'i str,
    /// What the item is, over its details.
    pub title: &'i str,
    /// The kind of item it is among those of its track: `{address:x}`. Items with the same text are alike.
    pub like: &'i str,
    /// What tells an item among those at the same time: a comment finds the item by it once a result is made again.
    pub key: &'i str,
    /// The class of an item, which a lane colours it by. The first that fits counts, none is class 0.
    pub classes: RefVec<'i, ClassOf<'i>>,
    /// How bad an item is. The first that fits counts, none is [Severity::Normal]. Only this makes an item red.
    pub severities: RefVec<'i, SeverityOf<'i>>,
    /// The rows of its details, in order. None shows every field.
    pub rows: RefVec<'i, LookRow<'i>>,
    /// What its fields measure, for a table's columns.
    pub fields: RefVec<'i, LookField<'i>>,
}

/// The items of which one field has one value are of one class.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ClassOf<'i> {
    /// The path of the field.
    pub field: &'i str,
    /// Its value as text: the name of a variant, `true`, `7`.
    pub value: &'i str,
    /// The class, 1 and up.
    pub class: u8,
}

/// The items of which one field has one value are this bad.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct SeverityOf<'i> {
    /// The path of the field.
    pub field: &'i str,
    /// Its value as text: the name of a variant, `true`, `7`.
    pub value: &'i str,
    /// How bad.
    pub severity: Severity,
}

/// How bad an item is.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash),
    ww_repr = unib32
)]
pub enum Severity {
    /// As it should be.
    Normal,
    /// Worth a look.
    Warning,
    /// An error.
    Error,
}

/// A row of an item's details.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct LookRow<'i> {
    /// Its name.
    pub name: &'i str,
    /// What stands there, a text with fields. A row whose only field is absent is left out.
    pub text: &'i str,
}

/// What a field measures.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct LookField<'i> {
    /// Its path.
    pub path: &'i str,
    /// Its name over a column.
    pub name: &'i str,
    /// What it measures, in plain words.
    pub about: &'i str,
}
