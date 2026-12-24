//! The settings of a group over their layers, field by field: this use over the project over the program over the
//! module's defaults.

use std::collections::BTreeMap;
use std::fmt;

use ww_json::toml_edit::Table;
use ww_self::ValueOwned;

use crate::GroupModel;

/// Where a field's value is from, the weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// The module's own default.
    Module,
    /// The program's settings.
    Program,
    /// The project.
    Project,
    /// This one use.
    Use,
}

/// The fields one layer sets of a group. A field it does not name comes from the layer below.
#[derive(Debug, Clone, Copy)]
pub struct Layer<'a> {
    /// Which layer.
    pub source: Source,
    /// Its text.
    pub text: LayerText<'a>,
}

/// The text of a layer.
#[derive(Debug, Clone, Copy)]
pub enum LayerText<'a> {
    /// A table of the program's settings file.
    Toml(&'a Table),
    /// A JSON object, in a project or a command.
    Json(&'a str),
}

/// The settings of a group with every layer taken in.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Merged {
    /// The value.
    pub value: ValueOwned,
    /// Its wire bytes, as a request to the module carries them.
    pub bytes: Vec<u8>,
    /// Where each field is from, by its path: `limits.rows`. A field without an entry has the module's default.
    pub from: BTreeMap<String, Source>,
    /// The fields a layer names that did not count.
    pub dropped: Vec<Dropped>,
}

/// A field a layer names that the module does not have, or whose value it does not take. It stays in its text until
/// the person changes the group there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The layer.
    pub source: Source,
    /// The field's path.
    pub field: String,
    /// What is wrong, for the person.
    pub why: String,
}

impl GroupModel {
    /// The settings of the group with `layers` over the module's defaults, given weakest first.
    ///
    /// # Errors
    ///
    /// A layer that is not an object of fields, or layers out of order. A single wrong field is [Dropped] instead.
    pub fn merge(&self, layers: &[Layer<'_>]) -> Result<Merged, LayerError> {
        // TODO(MOD-6): the whole of it
        let _ = layers;
        let bytes = self
            .defaults()
            .ser_shrink_wrap_dyn(self.ty(), self.bundle())
            .map_err(|cause| LayerError::Encode(cause.to_string()))?;
        Ok(Merged {
            value: self.defaults().clone(),
            bytes,
            from: BTreeMap::new(),
            dropped: vec![],
        })
    }

    /// Changes `table`, the group's in the program's settings file, so that it gives `value` over `below`. Comments
    /// and fields that don't change stay as written. Fields the module no longer has are removed.
    ///
    /// # Errors
    ///
    /// A `value` that is not of the group.
    pub fn write_toml(&self, table: &mut Table, below: &ValueOwned, value: &ValueOwned) -> Result<(), LayerError> {
        // TODO(MOD-6): Codec::write_onto
        let _ = (table, below, value);
        Ok(())
    }

    /// The JSON object that gives `value` over `below`: only the fields that differ. `None`: none does.
    ///
    /// # Errors
    ///
    /// A `value` that is not of the group.
    pub fn write_json(&self, below: &ValueOwned, value: &ValueOwned) -> Result<Option<String>, LayerError> {
        // TODO(MOD-6): the whole of it
        let _ = (below, value);
        Ok(None)
    }
}

/// The groups' settings a project keeps: a JSON object by group id. The text of a group whose module is not installed
/// stays as it is, byte for byte.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupTexts {
    /// The JSON text of each group.
    texts: BTreeMap<String, String>,
}

impl GroupTexts {
    /// The groups of the JSON object `text`.
    ///
    /// # Errors
    ///
    /// A text that is not a JSON object of objects.
    pub fn parse(text: &str) -> Result<Self, GroupTextsError> {
        // TODO(MOD-6): the whole of it
        if text.is_empty() {
            Ok(Self::default())
        } else {
            Err(GroupTextsError { why: "not read yet".into() })
        }
    }

    /// The text [Self::parse] reads.
    pub fn to_text(&self) -> String {
        // TODO(MOD-6): the whole of it
        "{}".into()
    }

    /// The text of `group`.
    pub fn get(&self, group: &str) -> Option<&str> {
        self.texts.get(group).map(String::as_str)
    }

    /// Sets the text of `group`, or removes it.
    pub fn set(&mut self, group: &str, text: Option<String>) {
        match text {
            Some(text) => self.texts.insert(group.to_owned(), text),
            None => self.texts.remove(group),
        };
    }
}

/// Why the layers of a group could not be merged or written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerError {
    /// A layer is not an object of fields.
    NotFields {
        /// The layer.
        source: Source,
        /// What is wrong.
        why: String,
    },
    /// A layer is given after a stronger one, or twice.
    Order {
        /// The layer.
        source: Source,
    },
    /// The value is not one of the group, with what is wrong.
    Encode(String),
}

impl fmt::Display for LayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFields { source, why } => write!(f, "the settings of the {source} can't be read: {why}"),
            Self::Order { source } => write!(f, "the settings of the {source} are out of order"),
            Self::Encode(why) => write!(f, "the settings don't fit their group: {why}"),
        }
    }
}

impl std::error::Error for LayerError {}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Module => "module",
            Self::Program => "program",
            Self::Project => "project",
            Self::Use => "command",
        })
    }
}

/// A text that is not the settings of groups. Nothing of it is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupTextsError {
    /// What is wrong, with its place.
    pub why: String,
}

impl fmt::Display for GroupTextsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the settings of the modules can't be read: {}", self.why)
    }
}

impl std::error::Error for GroupTextsError {}
