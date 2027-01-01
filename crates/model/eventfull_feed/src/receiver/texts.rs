//! Texts of a module, before a person sees them.
//!
//! Only what comes out of a module is looked at. An input may come from any recording, and is shown as such.

use std::error::Error;
use std::fmt;

use eventfull_feed_api::{HowOwned, REASON_MAX};
use eventfull_module_api::{misleads, one_line};
use ww_tape::TrackKindOwned;
use ww_tape::bank::LevelsDefOwned;
use ww_tape::{DescribeOwned, FullVersionOwned, ItemsOwned, RELATION_NAME_MAX, TrackDefOwned, TypeRefOwned};

/// The label of a clock or a track and the value of a dimension, in bytes: a few lines of a window, far over any name.
const LABEL_MAX: usize = 1024;
/// The name of a dimension, in bytes: a word or a few.
const DIMENSION_NAME_MAX: usize = 256;
/// The path of a type in its crate, in bytes: modules many deep, with long names.
const PATH_MAX: usize = 1024;
/// A text of a bank of signals, in bytes: the name of a signal or a scope, its kind, the name of a value.
const SIGNAL_TEXT_MAX: usize = 1024;
/// The name of a crate and the further parts of its version, in bytes each: a registry takes names of up to 64.
const CRATE_MAX: usize = 256;

/// A text of a definition that is not fit to be shown.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// It could read as something it is not.
    Misleads {
        /// Which text.
        text: &'static str,
        /// The first character in it that misleads.
        found: char,
    },
    /// It would fill what shows it, or take long to lay out.
    TooLong {
        /// Which text.
        text: &'static str,
        /// Its length in bytes.
        len: usize,
        /// The most it may have.
        at_most: usize,
    },
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Misleads { text, found } => write!(f, "{text} has a character that misleads: U+{:04X}", u32::from(*found)),
            Self::TooLong { text, len, at_most } => write!(f, "{text} has {len} bytes, at most {at_most} are taken"),
        }
    }
}

impl Error for Unfit {}

/// Refuses `definition` for a text that misleads or is too long. It is not cleaned: its bytes are what it is known by.
///
/// The name of a foreign format and a media type are not looked at here: a tape takes them short and in plain ASCII only.
/// The bytes of a bundle or a schema are not either: who decodes them checks the names in them.
pub(crate) fn check(definition: &DescribeOwned) -> Result<(), Unfit> {
    match definition {
        DescribeOwned::Clock(clock) => plain("the label of a clock", &clock.label, LABEL_MAX),
        DescribeOwned::Track(def) => track(def),
        _ => Ok(()),
    }
}

fn track(def: &TrackDefOwned) -> Result<(), Unfit> {
    plain("the label of the track", &def.label, LABEL_MAX)?;
    for d in &def.dimensions {
        plain("the name of a dimension", &d.name, DIMENSION_NAME_MAX)?;
        plain("the value of a dimension", &d.value, LABEL_MAX)?;
    }
    for r in &def.relations {
        plain("the name of a relation", &r.name, RELATION_NAME_MAX)?;
    }
    if let TrackKindOwned::Levels(bank) = &def.kind {
        signals(bank)?;
    }
    match &def.items {
        ItemsOwned::WireWeaver { api, item, .. } => {
            version("the API of the items", api)?;
            item.as_ref().map_or(Ok(()), |ty| type_ref("the type of the items", ty))
        }
        ItemsOwned::ShrinkWrap(ty) => type_ref("the type of the items", ty),
        ItemsOwned::Numbers { unit, .. } => unit.as_ref().map_or(Ok(()), |ty| type_ref("the unit", ty)),
        ItemsOwned::RawBytes | ItemsOwned::Foreign(_) | ItemsOwned::Unknown(_) => Ok(()),
    }
}

/// The texts of a bank: its signals, the scopes they stand in, and the names of their values.
fn signals(bank: &LevelsDefOwned) -> Result<(), Unfit> {
    let type_names = bank.signals.iter().map(|s| ("the type of a signal", &s.type_name));
    let scopes = bank
        .scopes
        .iter()
        .flat_map(|s| [("the name of a scope", &s.name), ("the kind of a scope", &s.kind)]);
    let names = bank.names.iter().map(|n| ("the name of a signal", &n.name));
    let values = bank.value_names.iter().flat_map(|v| &v.names).map(|v| ("the name of a value", &v.name));
    type_names
        .chain(scopes)
        .chain(names)
        .chain(values)
        .try_for_each(|(text, said)| plain(text, said, SIGNAL_TEXT_MAX))
}

fn type_ref(text: &'static str, ty: &TypeRefOwned) -> Result<(), Unfit> {
    plain(text, &ty.path, PATH_MAX)?;
    version(text, &ty.krate)
}

fn version(text: &'static str, of: &FullVersionOwned) -> Result<(), Unfit> {
    let parts = [Some(&of.crate_id), of.version.pre.as_ref(), of.version.build.as_ref()];
    parts.into_iter().flatten().try_for_each(|part| plain(text, part, CRATE_MAX))
}

/// Refuses `said`, which is `text`, over `at_most` bytes or with a character that misleads.
fn plain(text: &'static str, said: &str, at_most: usize) -> Result<(), Unfit> {
    if said.len() > at_most {
        return Err(Unfit::TooLong { text, len: said.len(), at_most });
    }
    said.chars().find(|c| misleads(*c)).map_or(Ok(()), |found| Err(Unfit::Misleads { text, found }))
}

/// `how` with a reason fit to be shown.
pub(super) fn shown(how: HowOwned) -> HowOwned {
    match how {
        HowOwned::Failed(why) => HowOwned::Failed(one_line(why, REASON_MAX)),
        other => other,
    }
}
