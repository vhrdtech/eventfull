//! The settings groups that formats share, and groups of a module's own.
//!
//! A format names the groups it reads in its `FormatInfo::settings` and gets them with [read]. A person who sets the
//! decimal sign once has set it for every format that names [TextSettings].

use eventfull_export_api::{ExportErrorOwned, RequestOwned};
use eventfull_module_api::SettingsGroupOwned;
use eventfull_module_kit::Refused;
use shrink_wrap::prelude::*;

pub use eventfull_module_kit::{Group, describe, value};

/// Most decimals [ValueSettings::decimals] may ask for.
pub const DECIMALS_MAX: u8 = 17;

/// The group `G` of `request`, checked. A host sends every group the format names.
///
/// # Errors
///
/// A group that was not sent, bytes that are no such group, or a field that cannot be used.
pub fn read<G: Group>(request: &RequestOwned) -> crate::Result<G> {
    eventfull_module_kit::read(&request.settings).map_err(error)
}

/// A field of `G` that cannot be used; `reason` is a sentence.
pub fn refused<G: Group>(field: &str, reason: impl Into<String>) -> ExportErrorOwned {
    error(Refused::of::<G>(field, reason))
}

fn error(refused: Refused) -> ExportErrorOwned {
    ExportErrorOwned::Setting {
        group: refused.group.to_owned(),
        field: refused.field,
        reason: refused.reason,
    }
}

/// Why a choice this version does not know is refused.
fn unknown() -> String {
    "This version does not know the choice.".to_owned()
}

/// Settings of CSV files.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct CsvSettings {
    /// What stands between two cells of a line.
    pub separator: Separator,
}

/// What stands between two cells of a line.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum Separator {
    /// A comma.
    #[default]
    Comma,
    /// A semicolon, which spreadsheets expect where the decimal sign is a comma.
    Semicolon,
    /// A tab.
    Tab,
}

impl Separator {
    /// The character.
    pub const fn char(self) -> char {
        match self {
            Self::Comma | Self::Unknown(_) => ',',
            Self::Semicolon => ';',
            Self::Tab => '\t',
        }
    }
}

impl Group for CsvSettings {
    const ID: &'static str = "eventfull.csv";
    const LABEL: &'static str = "CSV";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::settings::CsvSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        match self.separator {
            Separator::Unknown(_) => Err(("separator", unknown())),
            _ => Ok(()),
        }
    }
}

/// Settings of every text file with numbers.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct TextSettings {
    /// The sign before a number's decimals.
    pub decimal_sign: DecimalSign,
    /// How a line ends.
    pub line_end: LineEnd,
}

/// The sign before a number's decimals.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum DecimalSign {
    /// `1.5`
    #[default]
    Point,
    /// `1,5`
    Comma,
}

/// How a line ends.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum LineEnd {
    /// A line feed, as on Linux and macOS.
    #[default]
    Lf,
    /// A carriage return and a line feed, as on Windows.
    CrLf,
}

impl LineEnd {
    /// The characters.
    pub const fn text(self) -> &'static str {
        match self {
            Self::Lf | Self::Unknown(_) => "\n",
            Self::CrLf => "\r\n",
        }
    }
}

impl Group for TextSettings {
    const ID: &'static str = "eventfull.text";
    const LABEL: &'static str = "Text";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::settings::TextSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        match (self.decimal_sign, self.line_end) {
            (DecimalSign::Unknown(_), _) => Err(("decimal_sign", unknown())),
            (_, LineEnd::Unknown(_)) => Err(("line_end", unknown())),
            _ => Ok(()),
        }
    }
}

/// Settings of every table: how its values are written.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default))]
pub struct ValueSettings {
    /// Where the unit of a column is written.
    pub units: Units,
    /// How a time is written.
    pub time: TimeForm,
    /// Decimals of a number that is not whole, at most 17. Without it a number keeps every digit.
    pub decimals: Option<u8>,
}

/// Where the unit of a column is written.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum Units {
    /// Behind the name: `Frequency (Hz)`.
    #[default]
    Header,
    /// In a row of their own under the names.
    Row,
    /// Nowhere.
    None,
}

/// How a time is written.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq, Default), ww_repr = unib32)]
pub enum TimeForm {
    /// Seconds from the start of the export.
    #[default]
    Relative,
    /// A UTC date and time.
    Absolute,
    /// The clock's own ticks.
    Ticks,
}

impl Group for ValueSettings {
    const ID: &'static str = "eventfull.values";
    const LABEL: &'static str = "Values";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::settings::ValueSettings);

    fn check(&self) -> Result<(), (&'static str, String)> {
        match self {
            Self { units: Units::Unknown(_), .. } => Err(("units", unknown())),
            Self { time: TimeForm::Unknown(_), .. } => Err(("time", unknown())),
            Self { decimals: Some(n), .. } if *n > DECIMALS_MAX => Err(("decimals", format!("At most {DECIMALS_MAX} decimals."))),
            _ => Ok(()),
        }
    }
}

/// Settings of every format with a place for where the data is from.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct OriginSettings {
    /// Whether the facts are written: where the data is from and how it was made.
    pub facts: bool,
}

impl Default for OriginSettings {
    fn default() -> Self {
        Self { facts: true }
    }
}

impl Group for OriginSettings {
    const ID: &'static str = "eventfull.origin";
    const LABEL: &'static str = "Origin";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::settings::OriginSettings);
}

/// Every group of this crate, with its description.
pub(crate) fn shared(id: &str) -> Option<Result<SettingsGroupOwned, shrink_wrap::Error>> {
    match id {
        CsvSettings::ID => Some(describe::<CsvSettings>()),
        TextSettings::ID => Some(describe::<TextSettings>()),
        ValueSettings::ID => Some(describe::<ValueSettings>()),
        OriginSettings::ID => Some(describe::<OriginSettings>()),
        _ => None,
    }
}
