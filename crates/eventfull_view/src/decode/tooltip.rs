//! A tooltip's rows per item, in one kept buffer: a title, then name and value in groups under headings, each value
//! with its unit and [Mark] (TL-144).

use std::fmt;
use std::ops::Range;

use crate::card::{Mark, Row};
use crate::texts::{Text, Texts};

/// The rows of a tooltip over one item or a group's first items, kept across frames: [Tooltip::clear] keeps the
/// room.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tooltip {
    texts: Texts,
    lines: Vec<Line>,
    items: Vec<Item>,
    /// The heading the next line starts its group under.
    heading: Option<Text>,
    more: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    heading: Option<Text>,
    name: Text,
    value: Text,
    unit: Option<Text>,
    mark: Mark,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    ordinal: u64,
    title: Option<(Text, Mark)>,
    lines: Range<usize>,
}

/// One item of a [Tooltip] and its rows.
#[derive(Debug, Clone, Copy)]
pub struct TooltipItem<'a> {
    tooltip: &'a Tooltip,
    ordinal: u64,
    title: Option<(Text, Mark)>,
    lines: &'a [Line],
}

impl<'a> TooltipItem<'a> {
    /// The item's ordinal in its track.
    pub fn ordinal(&self) -> u64 {
        self.ordinal
    }

    /// Its title and the mark beside it, as its decoder gave them ([Tooltip::title]).
    pub fn title(&self) -> Option<(&'a str, Mark)> {
        let t = self.tooltip;
        self.title.map(|(text, mark)| (t.texts.get(text), mark))
    }

    /// Its lines, name and value, in the order added.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = (&'a str, &'a str)> + 'a {
        let t = self.tooltip;
        self.lines.iter().map(move |l| (t.texts.get(l.name), t.texts.get(l.value)))
    }

    /// Its rows, in the order added, each with its heading, unit and mark.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = Row<'a>> + 'a {
        let t = self.tooltip;
        self.lines.iter().map(move |l| Row {
            heading: l.heading.map(|h| t.texts.get(h)),
            name: t.texts.get(l.name),
            value: t.texts.get(l.value),
            unit: l.unit.map_or("", |u| t.texts.get(u)),
            mark: l.mark,
        })
    }
}

/// The row [Tooltip::row] added, to give a unit or a mark.
pub struct RowMut<'t> {
    tooltip: &'t mut Tooltip,
}

impl RowMut<'_> {
    /// Gives the row's value the unit `unit`, drawn dimmer after it.
    pub fn unit(self, unit: impl fmt::Display) -> Self {
        let u = self.tooltip.texts.push_fmt(format_args!("{unit}"));
        if let Some(l) = self.tooltip.lines.last_mut() {
            l.unit = Some(u);
        }
        self
    }

    /// Shows `mark` beside the row's value.
    pub fn mark(self, mark: Mark) -> Self {
        if let Some(l) = self.tooltip.lines.last_mut() {
            l.mark = mark;
        }
        self
    }
}

impl Tooltip {
    /// Drops every line, keeping the room.
    pub fn clear(&mut self) {
        self.texts.clear();
        self.lines.clear();
        self.items.clear();
        self.heading = None;
        self.more = 0;
    }

    /// Starts the lines of item `ordinal`; lines added before any item go to an item numbered 0.
    pub fn item(&mut self, ordinal: u64) {
        let at = self.lines.len();
        self.items.push(Item { ordinal, title: None, lines: at..at });
        self.heading = None;
    }

    /// Gives the current item the title `title`, with `mark` beside it: what the item is, `IDR frame`.
    pub fn title(&mut self, title: fmt::Arguments<'_>, mark: Mark) {
        let t = self.texts.push_fmt(title);
        if self.items.is_empty() {
            self.item(0);
        }
        if let Some(last) = self.items.last_mut() {
            last.title = Some((t, mark));
        }
    }

    /// Starts a group of the current item under the heading `name`: the next line is its first.
    pub fn heading(&mut self, name: &str) {
        self.heading = Some(self.texts.push(name));
    }

    /// Adds a line to the current item: `name` and the value `value` formats.
    pub fn line(&mut self, name: &str, value: fmt::Arguments<'_>) {
        self.row(name, value);
    }

    /// Adds a line to the current item whose name `name` formats.
    pub fn line_fmt(&mut self, name: fmt::Arguments<'_>, value: fmt::Arguments<'_>) {
        let n = self.texts.push_fmt(name);
        let v = self.texts.push_fmt(value);
        self.push(n, v);
    }

    /// Adds a line to the current item, as [Tooltip::line], and gives it to set a unit or a mark.
    pub fn row(&mut self, name: &str, value: fmt::Arguments<'_>) -> RowMut<'_> {
        let n = self.texts.push(name);
        let v = self.texts.push_fmt(value);
        self.push(n, v);
        RowMut { tooltip: self }
    }

    fn push(&mut self, name: Text, value: Text) {
        if self.items.is_empty() {
            self.item(0);
        }
        let heading = self.heading.take();
        self.lines.push(Line { heading, name, value, unit: None, mark: Mark::None });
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
            title: i.title,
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
