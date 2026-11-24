//! A tooltip's lines, name and value, per item, in one kept buffer.

use std::fmt;
use std::ops::Range;

use crate::texts::{Text, Texts};

/// The lines of a tooltip over one item or a group's first items, kept across frames: [Tooltip::clear] keeps the
/// room.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tooltip {
    texts: Texts,
    lines: Vec<(Text, Text)>,
    items: Vec<Item>,
    more: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    ordinal: u64,
    lines: Range<usize>,
}

/// One item of a [Tooltip] and its lines.
#[derive(Debug, Clone, Copy)]
pub struct TooltipItem<'a> {
    tooltip: &'a Tooltip,
    ordinal: u64,
    lines: &'a [(Text, Text)],
}

impl<'a> TooltipItem<'a> {
    /// The item's ordinal in its track.
    pub fn ordinal(&self) -> u64 {
        self.ordinal
    }

    /// Its lines, name and value, in the order added.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = (&'a str, &'a str)> + 'a {
        let t = self.tooltip;
        self.lines.iter().map(move |(n, v)| (t.texts.get(*n), t.texts.get(*v)))
    }
}

impl Tooltip {
    /// Drops every line, keeping the room.
    pub fn clear(&mut self) {
        self.texts.clear();
        self.lines.clear();
        self.items.clear();
        self.more = 0;
    }

    /// Starts the lines of item `ordinal`; lines added before any item go to an item numbered 0.
    pub fn item(&mut self, ordinal: u64) {
        let at = self.lines.len();
        self.items.push(Item { ordinal, lines: at..at });
    }

    /// Adds a line to the current item: `name` and the value `value` formats.
    pub fn line(&mut self, name: &str, value: fmt::Arguments<'_>) {
        let n = self.texts.push(name);
        let v = self.texts.push_fmt(value);
        self.push(n, v);
    }

    /// Adds a line to the current item whose name `name` formats.
    pub fn line_fmt(&mut self, name: fmt::Arguments<'_>, value: fmt::Arguments<'_>) {
        let n = self.texts.push_fmt(name);
        let v = self.texts.push_fmt(value);
        self.push(n, v);
    }

    fn push(&mut self, n: Text, v: Text) {
        if self.items.is_empty() {
            self.item(0);
        }
        self.lines.push((n, v));
        if let Some(last) = self.items.last_mut() {
            last.lines.end = self.lines.len();
        }
    }

    /// Notes `n` more items not listed.
    pub fn set_more(&mut self, n: u64) {
        self.more = n;
    }

    /// The items listed, each with its lines.
    pub fn items(&self) -> impl ExactSizeIterator<Item = TooltipItem<'_>> + '_ {
        self.items.iter().map(move |i| TooltipItem {
            tooltip: self,
            ordinal: i.ordinal,
            lines: self.lines.get(i.lines.clone()).unwrap_or_default(),
        })
    }

    /// How many items of the group are not listed.
    pub fn more(&self) -> u64 {
        self.more
    }

    /// Whether it has no line and no item.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.more == 0
    }
}
