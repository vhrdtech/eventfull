//! The steps or readers of a module nobody vouches for: what the checks of both lists share.

use core::fmt;

use eventfull_module_api::{ABOUT_MAX, Contract, GROUPS_MAX, ID_MAX, LABEL_MAX, Shape, is_id};
use shrink_wrap::prelude::*;

use crate::{
    COLUMNS_MAX, ENTRIES_MAX, ENTRY_ABOUT_MAX, INPUTS_MAX, InputInfo, KindNeeded, NEEDS_MAX, Need, RoleNeeded, TABLES_MAX, is_text,
};

/// A part of what a module says about a step or a reader, as an error names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EntryPart {
    /// Its id.
    Id,
    /// Its name.
    Label,
    /// Its sentence about itself.
    About,
    /// The settings groups it names.
    Settings,
    /// A step's place in a menu.
    Menu,
    /// The tables a step takes and the columns it needs, or the tracks a pipeline takes.
    Inputs,
    /// The tracks a pipeline gives.
    Outputs,
    /// The settings a person draws.
    Drawn,
    /// The file extensions of a reader.
    Extensions,
    /// The first bytes a reader knows.
    Signatures,
    /// What a chart is, and what it asks to be offered.
    Offered,
    /// What a live source has the app open for it.
    Source,
}

impl fmt::Display for EntryPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Id => "id",
            Self::Label => "label",
            Self::About => "description",
            Self::Settings => "settings groups",
            Self::Menu => "place in the menu",
            Self::Inputs => "inputs",
            Self::Outputs => "outputs",
            Self::Drawn => "drawn settings",
            Self::Extensions => "file extensions",
            Self::Signatures => "first bytes",
            Self::Offered => "kind or what it asks for",
            Self::Source => "list of what the app opens",
        })
    }
}

/// Why the steps or readers of a module are refused. No variant holds text of the module, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntriesError {
    /// The shape does not serve the contract, on this wire line.
    NotServed,
    /// The bytes are no list of this wire version.
    Malformed(shrink_wrap::Error),
    /// There is none, or more than [ENTRIES_MAX].
    Number {
        /// How many there are.
        len: usize,
    },
    /// A part of an entry is missing, too long, or not in its form.
    Entry {
        /// The entry's place in the list.
        at: usize,
        /// Which part.
        part: EntryPart,
    },
    /// Two entries have the same id.
    Twice {
        /// The place of the second.
        at: usize,
    },
}

impl fmt::Display for EntriesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotServed => f.write_str("the module does not serve this contract"),
            Self::Malformed(_) => f.write_str("the bytes are not what a module of this contract says about itself"),
            Self::Number { len } => write!(f, "the module names {len} entries, not 1 to {ENTRIES_MAX}"),
            Self::Entry { at, part } => write!(f, "the {part} of entry {} cannot be used", at.saturating_add(1)),
            Self::Twice { at } => write!(f, "entry {} has the id of an earlier one", at.saturating_add(1)),
        }
    }
}

impl core::error::Error for EntriesError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            // shrink_wrap's error is an `Error` only with std
            #[cfg(feature = "std")]
            Self::Malformed(cause) => Some(cause),
            _ => None,
        }
    }
}

impl From<shrink_wrap::Error> for EntriesError {
    fn from(cause: shrink_wrap::Error) -> Self {
        Self::Malformed(cause)
    }
}

/// What every step and every reader says about itself.
#[derive(Debug, Clone, Copy)]
pub struct Entry<'a, 'i> {
    /// Its id.
    pub id: &'i str,
    /// Its name.
    pub label: &'i str,
    /// Its sentence about itself.
    pub about: &'i str,
    /// The settings groups it names.
    pub settings: &'a RefVec<'i, &'i str>,
}

impl Entry<'_, '_> {
    /// Whether the entry at `at` has an id, texts and settings groups in their forms.
    ///
    /// # Errors
    ///
    /// The part that has not.
    pub fn check(&self, at: usize) -> Result<(), EntriesError> {
        ensure(is_entry_id(self.id), at, EntryPart::Id)?;
        ensure(is_text(self.label, LABEL_MAX), at, EntryPart::Label)?;
        ensure(is_text(self.about, ENTRY_ABOUT_MAX), at, EntryPart::About)?;
        check_group_ids(self.settings, at)
    }

    /// Whether `shape` has every settings group the entry at `at` names.
    ///
    /// # Errors
    ///
    /// A group is not there.
    pub fn check_groups(&self, at: usize, shape: &Shape<'_>) -> Result<(), EntriesError> {
        check_groups_there(self.settings, at, shape)
    }
}

/// Whether the settings groups `named` by the entry at `at` are at most [GROUPS_MAX], each there once and an id.
///
/// # Errors
///
/// They are not.
pub fn check_group_ids(named: &RefVec<'_, &str>, at: usize) -> Result<(), EntriesError> {
    ensure(named.len() <= GROUPS_MAX, at, EntryPart::Settings)?;
    for (n, group) in named.iter().enumerate() {
        let group = group?;
        let new = !named.iter().take(n).any(|g| g == Ok(group));
        ensure(is_id(group) && new, at, EntryPart::Settings)?;
    }
    Ok(())
}

/// Whether `shape` has every settings group `named` by the entry at `at`.
///
/// # Errors
///
/// A group is not there.
pub fn check_groups_there(named: &RefVec<'_, &str>, at: usize, shape: &Shape<'_>) -> Result<(), EntriesError> {
    for group in named.iter() {
        let group = group?;
        let known = shape.groups.iter().any(|g| g.is_ok_and(|g| g.id == group));
        ensure(known, at, EntryPart::Settings)?;
    }
    Ok(())
}

/// Whether the `inputs` of the entry at `at` are at most [INPUTS_MAX], each one right: texts, counts and kinds.
///
/// # Errors
///
/// They are not.
pub fn check_inputs(inputs: &RefVec<'_, InputInfo<'_>>, at: usize) -> Result<(), EntriesError> {
    ensure(inputs.len() <= INPUTS_MAX, at, EntryPart::Inputs)?;
    let mut tables = 0_usize;
    for input in inputs.iter() {
        let input = input?;
        tables = tables.saturating_add(usize::from(input.tables_max));
        ensure(input.is_right()?, at, EntryPart::Inputs)?;
    }
    ensure(tables <= TABLES_MAX, at, EntryPart::Inputs)
}

impl InputInfo<'_> {
    fn is_right(&self) -> Result<bool, EntriesError> {
        let mut right = is_text(self.label, LABEL_MAX)
            && self.tables_max > 0
            && self.tables_min <= self.tables_max
            && (1..=NEEDS_MAX).contains(&self.needs.len());
        for need in self.needs.iter() {
            right = right && need?.is_right();
        }
        Ok(right)
    }
}

impl Need<'_> {
    fn is_right(&self) -> bool {
        is_text(self.label, LABEL_MAX)
            && !matches!(self.kind, KindNeeded::Unknown(_))
            && !matches!(self.role, RoleNeeded::Unknown(_))
            && self.columns_max > 0
            && self.columns_min <= self.columns_max
            && usize::from(self.columns_max) <= COLUMNS_MAX
    }
}

/// The bytes with which a module's checked `shape` describes itself for `contract`.
///
/// # Errors
///
/// It does not serve the contract on this wire line.
pub fn about<'i>(shape: &Shape<'i>, contract: &Contract) -> Result<&'i [u8], EntriesError> {
    for served in shape.serves.iter() {
        let served = served?;
        if served.contract.crate_id == contract.id && served.wire.same_line(&contract.wire) {
            return Ok(whole(&served.about)?);
        }
    }
    Err(EntriesError::NotServed)
}

/// Whether a list in `bytes` with `len` entries is within the limits.
///
/// # Errors
///
/// Too many bytes, no entry, or too many.
pub fn check_size(bytes: &[u8], len: usize) -> Result<(), EntriesError> {
    if bytes.len() > ABOUT_MAX {
        return Err(EntriesError::Malformed(shrink_wrap::Error::LenTooLong));
    }
    if len == 0 || len > ENTRIES_MAX {
        return Err(EntriesError::Number { len });
    }
    Ok(())
}

/// The error of `part` of the entry at `at` unless it is `right`.
///
/// # Errors
///
/// It is not.
pub fn ensure(right: bool, at: usize, part: EntryPart) -> Result<(), EntriesError> {
    if right { Ok(()) } else { Err(EntriesError::Entry { at, part }) }
}

/// Whether `id` has the form of a step's or a reader's id: lower-case letters, digits, `-` and `_` with a letter first.
pub fn is_entry_id(id: &str) -> bool {
    id.len() <= ID_MAX
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// The bytes of a list for as long as the message lives. `as_slice` lends them only for as long as the list.
fn whole<'i>(bytes: &RefVec<'i, u8>) -> Result<&'i [u8], shrink_wrap::Error> {
    match bytes {
        RefVec::Slice { slice } => Ok(slice),
        RefVec::Buf(list) => list.reader().read_raw_slice(list.elements_count()),
    }
}
