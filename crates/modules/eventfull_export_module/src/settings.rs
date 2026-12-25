//! The settings groups that formats share, and groups of a module's own.
//!
//! A format names the groups it reads in its `FormatInfo::settings` and gets them with [read]. A person who sets the
//! decimal sign once has set it for every format that names [TextSettings].

use eventfull_export_api::{ExportErrorOwned, RequestOwned};
use eventfull_module_api::{GroupValueOwned, SettingsGroupOwned};
use shrink_wrap::prelude::*;

/// Most decimals [ValueSettings::decimals] may ask for.
pub const DECIMALS_MAX: u8 = 17;

/// A group of settings: one struct with an id.
pub trait Group: SerializeShrinkWrapOwned + DeserializeShrinkWrapOwned + Default {
    /// Its id. That of a module's own group is the module's id, or starts with it and a dot.
    const ID: &'static str;
    /// Its name in a window.
    const LABEL: &'static str;
    /// Its fields and their docs, from which an app builds the form: `ww_api::type_bundle!(crate::MySettings)`, in a crate
    /// whose manifest has `[package.metadata.wire_weaver]` with its `wire` version.
    const MODEL: &'static [u8];

    /// Checks what the types cannot say.
    ///
    /// # Errors
    ///
    /// The field that cannot be used, and why, as a sentence.
    fn check(&self) -> Result<(), (&'static str, String)> {
        Ok(())
    }
}

/// The group as a module's shape describes it, with its defaults.
///
/// # Errors
///
/// Defaults that cannot be written as bytes: a fault of the group.
pub fn describe<G: Group>() -> Result<SettingsGroupOwned, shrink_wrap::Error> {
    Ok(SettingsGroupOwned {
        id: G::ID.to_owned(),
        label: G::LABEL.to_owned(),
        model: G::MODEL.to_vec(),
        initial: G::default().to_ww_bytes_owned()?,
    })
}

/// `group` as a request holds it.
///
/// # Errors
///
/// Values that cannot be written as bytes.
pub fn value<G: Group>(group: &G) -> Result<GroupValueOwned, shrink_wrap::Error> {
    Ok(GroupValueOwned { group: G::ID.to_owned(), value: group.to_ww_bytes_owned()? })
}

/// The group `G` of `request`, checked. A host sends every group the format names.
///
/// # Errors
///
/// A group that was not sent, bytes that are no such group, or a field that cannot be used.
pub fn read<G: Group>(request: &RequestOwned) -> crate::Result<G> {
    let Some(given) = request.settings.iter().find(|given| given.group == G::ID) else {
        return Err(refused::<G>("", "The settings were not sent."));
    };
    let group = G::from_ww_bytes_owned(&given.value).map_err(|e| refused::<G>("", format!("The settings cannot be read: {e:?}.")))?;
    group.check().map_err(|(field, reason)| refused::<G>(field, reason))?;
    Ok(group)
}

/// A field of `G` that cannot be used; `reason` is a sentence.
pub fn refused<G: Group>(field: &str, reason: impl Into<String>) -> ExportErrorOwned {
    ExportErrorOwned::Setting {
        group: G::ID.to_owned(),
        field: field.to_owned(),
        reason: reason.into(),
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
