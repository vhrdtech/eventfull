//! What the items of a source say of a message: who, what it is called, whether it asks, what went wrong.

use std::collections::BTreeMap;

use eventfull_field::{Field, Reading};
use eventfull_store::{ChainReader, PieceSources};
use ww_self::signature::Resolve;
use ww_tape::TrackDefOwned;

use crate::Error;

/// Partners of an exchange at most.
pub const PARTNERS_MAX: usize = 64;

/// Bytes of a name or a fault at most; a longer one is cut there.
pub const TEXT_LEN_MAX: usize = 200;

/// How a number is written where it stands for a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Digits {
    /// `26`.
    #[default]
    Decimal,
    /// `0x1A`, as addresses and message ids are written.
    Hex,
}

/// Words that name something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Words {
    /// These, for every item.
    Always(String),
    /// Those at a path of the item ([Field::in_words]): a text, an enum's variant or a number.
    Field {
        /// The path; empty: the item itself, an enum.
        path: String,
        /// How a number is written.
        digits: Digits,
        /// Names in place of what the item says: an address as written by `digits`, and who has it.
        names: Vec<(String, String)>,
    },
    /// The first of these that the item holds: an address of 7 bits or one of 10, each a variant of its own.
    First(Vec<Self>),
}

/// Who sends or gets a message.
pub type Party = Words;

/// Which items something holds for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    /// None.
    Never,
    /// All.
    Always,
    /// Those whose number or bool at this path is not 0.
    Field(String),
    /// Those of these names.
    Named(Vec<String>),
}

/// Where an item says what went wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// The path of a text, an enum, a number or a bool. An empty text, a 0, a false and an option without a value are no
    /// fault; a true is one without words.
    pub path: String,
    /// What the item says when nothing went wrong, as a variant `Ok`.
    pub fine: Vec<String>,
}

/// What a fault without words of its own is called.
const FAULT: &str = "error";

/// The fields of one track opened by path.
pub(crate) struct Open<'a, 'r, 'b, P: PieceSources> {
    pub reader: &'a ChainReader<P>,
    pub def: &'a TrackDefOwned,
    pub resolve: Resolve<'r, 'b>,
}

impl<P: PieceSources> Open<'_, '_, '_, P> {
    pub(crate) fn number(&self, path: &str) -> Result<Field, Error> {
        Field::new(self.def, &self.reader.described().bundles, path, self.resolve).map_err(|e| Error::Field(path.to_owned(), e))
    }

    pub(crate) fn words(&self, path: &str) -> Result<Field, Error> {
        Field::in_words(self.def, &self.reader.described().bundles, path, self.resolve).map_err(|e| Error::Field(path.to_owned(), e))
    }
}

/// [Words] ready to read items by.
pub(crate) enum WordsAt {
    Always(String),
    Field {
        field: Box<Field>,
        digits: Digits,
        names: BTreeMap<String, String>,
    },
    First(Vec<Self>),
}

impl WordsAt {
    pub(crate) fn of<P: PieceSources>(words: &Words, open: &Open<'_, '_, '_, P>) -> Result<Self, Error> {
        Ok(match words {
            Words::Always(words) => Self::Always(cut(words.clone())),
            Words::Field { path, digits, names } => Self::Field {
                field: Box::new(open.words(path)?),
                digits: *digits,
                names: names.iter().cloned().collect(),
            },
            Words::First(each) => Self::First(each.iter().map(|words| Self::of(words, open)).collect::<Result<_, _>>()?),
        })
    }

    /// The words of an item; None where it holds none.
    pub(crate) fn read(&self, payload: &[u8]) -> Option<String> {
        match self {
            Self::Always(words) => Some(words.clone()),
            Self::Field { field, digits, names } => {
                let said = written(field, payload, *digits)?;
                Some(cut(names.get(&said).cloned().unwrap_or(said)))
            }
            Self::First(each) => each.iter().find_map(|words| words.read(payload)),
        }
    }
}

/// What `payload` holds at `field`, a whole number written as `digits` say.
fn written(field: &Field, payload: &[u8], digits: Digits) -> Option<String> {
    let said = field.read_text(payload)?;
    // a text of digits is a name, not a number: the field's own reading tells
    if digits == Digits::Hex
        && let Reading::Number(_) = field.read(payload)
        && let Ok(number) = said.parse::<u64>()
    {
        return Some(format!("{number:#X}").replacen("0X", "0x", 1));
    }
    Some(said)
}

/// `text` within [TEXT_LEN_MAX], cut between two characters.
fn cut(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(TEXT_LEN_MAX));
    text
}

/// [When] ready to read items by.
pub(crate) enum WhenAt {
    Never,
    Always,
    Field(Box<Field>),
    Named(Vec<String>),
}

impl WhenAt {
    pub(crate) fn of<P: PieceSources>(when: &When, open: &Open<'_, '_, '_, P>) -> Result<Self, Error> {
        Ok(match when {
            When::Never => Self::Never,
            When::Always => Self::Always,
            When::Field(path) => Self::Field(Box::new(open.number(path)?)),
            When::Named(names) => Self::Named(names.clone()),
        })
    }

    /// Whether it holds for an item called `name`.
    pub(crate) fn holds(&self, name: &str, payload: &[u8]) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::Field(field) => matches!(field.read(payload), Reading::Number(number) if number != 0.0),
            Self::Named(names) => names.iter().any(|one| one == name),
        }
    }
}

/// [Fault] ready to read items by.
pub(crate) struct FaultAt {
    field: Field,
    fine: Vec<String>,
}

impl FaultAt {
    pub(crate) fn of<P: PieceSources>(fault: &Fault, open: &Open<'_, '_, '_, P>) -> Result<Self, Error> {
        Ok(Self { field: open.words(&fault.path)?, fine: fault.fine.clone() })
    }

    /// What went wrong with an item.
    pub(crate) fn read(&self, payload: &[u8]) -> Option<String> {
        let said = self.field.read_text(payload)?;
        if self.fine.contains(&said) {
            return None;
        }
        match said.as_str() {
            "" | "0" | "false" => None,
            "true" => Some(FAULT.to_owned()),
            _ => Some(cut(said)),
        }
    }
}

/// Names in the order they were first seen, each once.
#[derive(Debug, Clone)]
pub(crate) struct Names {
    list: Vec<String>,
    rows: BTreeMap<String, usize>,
    max: usize,
}

impl Names {
    pub(crate) fn new(max: usize) -> Self {
        Self { list: Vec::new(), rows: BTreeMap::new(), max }
    }

    /// The place of `name`, added when it is new.
    pub(crate) fn place(&mut self, name: String) -> Result<usize, Error> {
        if let Some(at) = self.rows.get(&name) {
            return Ok(*at);
        }
        let at = self.list.len();
        if at == self.max {
            return Err(Error::TooManyNames(self.max));
        }
        self.list.push(name.clone());
        self.rows.insert(name, at);
        Ok(at)
    }

    pub(crate) fn list(&self) -> &[String] {
        &self.list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_between_characters() {
        let long = "a".repeat(TEXT_LEN_MAX - 1) + "\u{e9}";
        assert_eq!(cut(long).len(), TEXT_LEN_MAX - 1, "the last one takes two bytes and one is left");
        assert_eq!(cut("short".into()), "short");
    }
}
