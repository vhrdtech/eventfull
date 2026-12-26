//! The [Look] of a module nobody vouches for.

use core::fmt;

use eventfull_module_api::misleads;

use crate::{Look, Severity};

/// The bytes of a text.
pub const TEXT_MAX: usize = 512;
/// The bytes of the path of a field.
pub const PATH_MAX: usize = 256;
/// The rows of the details, and the fields that are told.
pub const ROWS_MAX: usize = 256;
/// The values that have a class or a severity.
pub const VALUES_MAX: usize = 256;

/// A part of a [Look], as an error names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LookPart {
    /// What a lane holds.
    Holds,
    /// The line of an item.
    Line,
    /// The short text of an item.
    Label,
    /// The title over the details.
    Title,
    /// What items of a kind share.
    Like,
    /// What tells an item among those at the same time.
    Key,
    /// The classes.
    Classes,
    /// The severities.
    Severities,
    /// The rows of the details.
    Rows,
    /// What the fields measure.
    Fields,
}

/// Why a [Look] cannot be used. It holds no text of the module, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LookError {
    /// It does not read.
    Malformed(shrink_wrap::Error),
    /// A part is missing, too long, or not in its form.
    Part(LookPart),
}

impl fmt::Display for LookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let part = match self {
            Self::Malformed(_) => return f.write_str("how the items are shown does not read"),
            Self::Part(part) => part,
        };
        let part = match part {
            LookPart::Holds => "what a lane holds",
            LookPart::Line => "the line of an item",
            LookPart::Label => "the short text of an item",
            LookPart::Title => "the title",
            LookPart::Like => "what like items share",
            LookPart::Key => "the key of an item",
            LookPart::Classes => "the classes",
            LookPart::Severities => "the severities",
            LookPart::Rows => "the rows",
            LookPart::Fields => "the fields",
        };
        write!(f, "{part} cannot be used")
    }
}

impl core::error::Error for LookError {}

impl From<shrink_wrap::Error> for LookError {
    fn from(cause: shrink_wrap::Error) -> Self {
        Self::Malformed(cause)
    }
}

/// A piece of a text with fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPart<'a> {
    /// As it stands.
    Text(&'a str),
    /// The value of a field.
    Field {
        /// The path of the field.
        path: &'a str,
        /// How it is written, empty for the usual way.
        format: &'a str,
    },
}

/// The pieces of `text`, in order. None in place of a piece ends them: a brace without its other one, or a path that is none.
pub fn parts(text: &str) -> impl Iterator<Item = Option<TextPart<'_>>> {
    let mut rest = text;
    core::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let part = next(rest);
        rest = part.map_or("", |(_, rest)| rest);
        Some(part.map(|(part, _)| part))
    })
}

/// The first piece of `text`, which is not empty, and what follows it.
fn next(text: &str) -> Option<(TextPart<'_>, &str)> {
    let Some(at) = text.find(['{', '}']) else {
        return Some((TextPart::Text(text), ""));
    };
    if at > 0 {
        let (before, rest) = text.split_at(at);
        return Some((TextPart::Text(before), rest));
    }
    for (twice, once) in [("{{", "{"), ("}}", "}")] {
        if let Some(rest) = text.strip_prefix(twice) {
            return Some((TextPart::Text(once), rest));
        }
    }
    let (field, rest) = text.strip_prefix('{')?.split_once('}')?;
    let (path, format) = field.split_once(':').unwrap_or((field, ""));
    (is_path(path) && is_format(format)).then_some((TextPart::Field { path, format }, rest))
}

/// Whether `path` names a field: names and places in a list, dots between them.
fn is_path(path: &str) -> bool {
    let is_step = |step: &str| !step.is_empty() && step.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    path.len() <= PATH_MAX && path.split('.').all(is_step)
}

fn is_format(format: &str) -> bool {
    matches!(format, "" | "x" | "b") || (format.len() == 1 && format.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `text` is safe to show. It may be empty.
fn is_shown(text: &str) -> bool {
    text.len() <= TEXT_MAX && !text.chars().any(misleads)
}

/// Whether `text` is safe to show and its fields are named rightly.
fn is_right(text: &str) -> bool {
    is_shown(text) && parts(text).all(|part| part.is_some())
}

fn ensure(right: bool, part: LookPart) -> Result<(), LookError> {
    if right { Ok(()) } else { Err(LookError::Part(part)) }
}

impl Look<'_> {
    /// Whether an app can show items by it: counts and lengths are within the limits, texts are safe to show and name
    /// their fields rightly. Whether the item type has the fields is not asked: a `Shower` does,
    /// and shows the item field by field where one is missing.
    ///
    /// # Errors
    ///
    /// The first part that is wrong.
    pub fn check(&self) -> Result<(), LookError> {
        ensure(is_shown(self.holds) && is_shown(self.about), LookPart::Holds)?;
        ensure(is_right(self.line) && !self.line.trim().is_empty(), LookPart::Line)?;
        ensure(is_right(self.label), LookPart::Label)?;
        ensure(is_right(self.title), LookPart::Title)?;
        ensure(is_right(self.like), LookPart::Like)?;
        ensure(is_right(self.key), LookPart::Key)?;
        ensure(self.classes.len() <= VALUES_MAX, LookPart::Classes)?;
        for class in self.classes.iter() {
            let class = class?;
            ensure(is_path(class.field) && is_shown(class.value) && class.class > 0, LookPart::Classes)?;
        }
        ensure(self.severities.len() <= VALUES_MAX, LookPart::Severities)?;
        for of in self.severities.iter() {
            let of = of?;
            let known = !matches!(of.severity, Severity::Unknown(_));
            ensure(is_path(of.field) && is_shown(of.value) && known, LookPart::Severities)?;
        }
        ensure(self.rows.len() <= ROWS_MAX, LookPart::Rows)?;
        for row in self.rows.iter() {
            let row = row?;
            ensure(is_shown(row.name) && !row.name.trim().is_empty() && is_right(row.text), LookPart::Rows)?;
        }
        ensure(self.fields.len() <= ROWS_MAX, LookPart::Fields)?;
        for field in self.fields.iter() {
            let field = field?;
            let named = is_shown(field.name) && !field.name.trim().is_empty();
            ensure(is_path(field.path) && named && is_shown(field.about), LookPart::Fields)?;
        }
        Ok(())
    }
}
