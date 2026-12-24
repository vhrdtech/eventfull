//! An item's fields as table cells (AX-1): a name each, and a number with its unit, a flag or a text, what an
//! instance table sorts and shows.

use std::fmt;

use super::fields::Noted;
use crate::texts::{Text, Texts};

/// Cells one item keeps; a decoder's later ones are counted, not kept.
pub const CELLS_MAX: usize = 64;
/// The most characters of one value kept in full ([Cell::whole]); a longer one is cut and says so.
pub const WHOLE_CHARS_MAX: usize = 65_536;

/// One cell's value as [Cells] holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stored {
    Int(i64),
    Number(f64),
    Flag(bool),
    Text(Text),
}

/// The value of one cell, read back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CellValue<'a> {
    /// An integer, exact.
    Int(i64),
    /// A real number in the cell's unit.
    Number(f64),
    /// A flag.
    Flag(bool),
    /// A text: a name, an enum's variant, a value of no number.
    Text(&'a str),
}

/// One cell of [Cells], read back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell<'a> {
    /// The field's name: `peak`.
    pub name: &'a str,
    /// Its value.
    pub value: CellValue<'a>,
    /// The unit of a number: `s`, `Hz`; empty for none.
    pub unit: &'a str,
    /// The value in full, where `value` rounds or cuts it: a long text, an integer past `i64`.
    pub whole: Option<&'a str>,
    /// Whether `whole` is itself cut, at [WHOLE_CHARS_MAX].
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    name: Text,
    value: Stored,
    unit: Text,
    whole: Option<Text>,
    cut: bool,
}

/// An item's cells, filled by a [Decoder::cells](super::Decoder::cells) and kept across items: [Cells::clear] keeps
/// the room, so a table read allocates nothing per item once it has grown.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cells {
    texts: Texts,
    entries: Vec<Entry>,
    dropped: usize,
    /// Whether the last cell added was kept, so [Cells::in_full] is about it.
    kept: bool,
}

impl Cells {
    /// Empties it for the next item, keeping its room.
    pub fn clear(&mut self) {
        self.texts.clear();
        self.entries.clear();
        self.dropped = 0;
        self.kept = false;
    }

    /// Adds integer `x` as cell `name`.
    pub fn int(&mut self, name: &str, x: i64) {
        self.add(name, Stored::Int(x), "");
    }

    /// Adds number `x` in `unit` (empty for none) as cell `name`.
    pub fn number(&mut self, name: &str, x: f64, unit: &str) {
        self.add(name, Stored::Number(x), unit);
    }

    /// Adds flag `b` as cell `name`.
    pub fn flag(&mut self, name: &str, b: bool) {
        self.add(name, Stored::Flag(b), "");
    }

    /// Adds the text `value` formats as cell `name`.
    pub fn text(&mut self, name: &str, value: fmt::Arguments<'_>) {
        if self.full() {
            return;
        }
        let t = self.texts.push_fmt(value);
        self.add(name, Stored::Text(t), "");
    }

    /// Gives the cell just added its value in full, where its value rounds or cuts it; nothing where that cell was
    /// not kept, or is this very text.
    pub fn in_full(&mut self, value: fmt::Arguments<'_>) {
        if !self.kept {
            return;
        }
        let cut = std::cell::Cell::new(false);
        let whole = self.texts.push_fmt(format_args!("{}", Noted(WHOLE_CHARS_MAX, value, &cut)));
        let Some(e) = self.entries.last_mut() else { return };
        if matches!(e.value, Stored::Text(t) if self.texts.get(t) == self.texts.get(whole)) {
            return;
        }
        e.whole = Some(whole);
        e.cut = cut.get();
    }

    /// Whether it holds [CELLS_MAX] cells: a later one is counted, not kept.
    fn full(&mut self) -> bool {
        if self.entries.len() >= CELLS_MAX {
            self.dropped += 1;
            self.kept = false;
            return true;
        }
        false
    }

    fn add(&mut self, name: &str, value: Stored, unit: &str) {
        if !matches!(value, Stored::Text(_)) && self.full() {
            return;
        }
        let name = self.texts.push(name);
        let unit = self.texts.push(unit);
        self.push(name, value, unit);
    }

    fn push(&mut self, name: Text, value: Stored, unit: Text) {
        self.entries.push(Entry { name, value, unit, whole: None, cut: false });
        self.kept = true;
    }

    /// Adds the first label `labels` lists, the longest, as the text cell `label`; none when it lists none.
    pub(super) fn label(&mut self, labels: impl FnOnce(&mut Texts)) {
        let start = self.texts.list_start();
        labels(&mut self.texts);
        let first = self.texts.list_texts(self.texts.list_since(start)).next();
        if let Some(t) = first
            && !self.full()
        {
            let name = self.texts.push("label");
            self.push(name, Stored::Text(t), Text::EMPTY);
        }
    }

    /// Its cells, in the order added.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = Cell<'_>> + '_ {
        self.entries.iter().map(|e| Cell {
            name: self.texts.get(e.name),
            value: match e.value {
                Stored::Int(x) => CellValue::Int(x),
                Stored::Number(x) => CellValue::Number(x),
                Stored::Flag(b) => CellValue::Flag(b),
                Stored::Text(t) => CellValue::Text(self.texts.get(t)),
            },
            unit: self.texts.get(e.unit),
            whole: e.whole.map(|t| self.texts.get(t)),
            cut: e.cut,
        })
    }

    /// How many cells it holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Cells past [CELLS_MAX], counted and not kept.
    pub fn dropped(&self) -> usize {
        self.dropped
    }
}
