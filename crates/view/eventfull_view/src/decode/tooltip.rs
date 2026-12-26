//! A tooltip's rows per item, in one kept buffer: a title, then name and value in groups under headings, each value
//! with its unit and [Mark] (TL-144). [TooltipItem::quick] picks what a card shows at a glance (TL-55).

use std::fmt;
use std::ops::Range;

use eventfull_time::Tick;

use crate::card::{CARD_FIELDS_MAX, KeyValue, LastOfKind, Mark, QuickCard, Row, Tone};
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
    place: Place,
}

/// Where a [QuickCard] says a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Place {
    /// Among its fields, while there is room.
    #[default]
    Field,
    /// Among its fields, before the others.
    Main,
    /// In the title's own words.
    Title,
    /// At the title's right.
    Key(Tone),
    /// Wrapped, in the fields' place.
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    ordinal: u64,
    title: Option<(Text, Mark)>,
    /// The last item of its kind: the kind, and where that item shows.
    last: Option<(Text, Tick)>,
    lines: Range<usize>,
}

/// One item of a [Tooltip] and its rows.
#[derive(Debug, Clone, Copy)]
pub struct TooltipItem<'a> {
    tooltip: &'a Tooltip,
    ordinal: u64,
    title: Option<(Text, Mark)>,
    last: Option<(Text, Tick)>,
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

    /// The last item of its kind before it, where one was found ([Tooltip::set_last]).
    pub fn last(&self) -> Option<LastOfKind<'a>> {
        let t = self.tooltip;
        self.last.map(|(kind, at)| LastOfKind { kind: t.texts.get(kind), at })
    }

    /// Its lines, name and value, in the order added.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = (&'a str, &'a str)> + 'a {
        let t = self.tooltip;
        self.lines.iter().map(move |l| (t.texts.get(l.name), t.texts.get(l.value)))
    }

    /// Its rows, in the order added, each with its heading, unit and mark.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = Row<'a>> + use<'a> {
        let t = self.tooltip;
        self.lines.iter().map(move |l| Row {
            heading: l.heading.map(|h| t.texts.get(h)),
            name: t.texts.get(l.name),
            value: t.texts.get(l.value),
            unit: l.unit.map_or("", |u| t.texts.get(u)),
            mark: l.mark,
        })
    }

    /// What a card says of the item at a glance: its title, key value, the last item of its
    /// kind, and its text or first [CARD_FIELDS_MAX] fields, the main ones ([RowMut::main]) first.
    ///
    /// Nothing is said twice: the key value ([RowMut::key]), a row the title holds ([RowMut::in_title]) and one whose
    /// value is the title are no fields. Without a title of the decoder's, the first row gives it: its value, or its
    /// name when the value has a unit, the value then the key value unless another row is.
    pub fn quick(&self) -> QuickCard<'a> {
        let said = self.said();
        let mut card = QuickCard {
            mark: said.mark,
            title: said.title,
            last: self.last(),
            ..QuickCard::default()
        };
        if let Some((at, tone)) = said.key {
            card.key = self.rows().nth(at).map(|r| KeyValue { value: r.value, unit: r.unit, tone });
        }
        card.text = said.text.and_then(|at| self.rows().nth(at)).map(|r| r.value);
        if card.text.is_none() {
            for (slot, row) in card.fields.iter_mut().zip(self.unsaid(said.rows())) {
                *slot = Some(Row { heading: None, ..row });
            }
        }
        card
    }

    /// The rows [Self::quick] has no room for, in its order: what a card with all fields shows more.
    pub fn left_out(&self) -> impl Iterator<Item = Row<'a>> + use<'a> {
        let said = self.said();
        let shown = if said.text.is_some() { 0 } else { CARD_FIELDS_MAX };
        self.unsaid(said.rows()).skip(shown)
    }

    /// The rows but those the title holds and those at `gone`: the main ones, then the others, each in the order added.
    fn unsaid(&self, gone: [Option<usize>; 3]) -> impl Iterator<Item = Row<'a>> + use<'a> {
        let item = *self;
        [true, false].into_iter().flat_map(move |main| {
            let rows = item.rows().enumerate().zip(item.lines);
            rows.filter(move |((at, _), l)| l.place != Place::Title && (l.place == Place::Main) == main && !gone.contains(&Some(*at)))
                .map(|((_, row), _)| row)
        })
    }

    /// Which rows the title, the key value and the text say.
    fn said(&self) -> Said<'a> {
        let marked = self.lines.iter().enumerate().find_map(|(at, l)| match l.place {
            Place::Key(tone) => Some((at, tone)),
            Place::Field | Place::Main | Place::Title | Place::Text => None,
        });
        let text = self.lines.iter().position(|l| l.place == Place::Text);
        if let Some((title, mark)) = self.title() {
            let row = self.rows().position(|r| r.value == title && r.unit.is_empty());
            return Said { title, mark, row, key: marked, text };
        }
        let first = self.rows().enumerate().find(|(at, _)| Some(*at) != text && Some(*at) != marked.map(|(m, _)| m));
        match first {
            None => Said { title: "item", mark: Mark::None, row: None, key: marked, text },
            Some((at, r)) if r.unit.is_empty() => Said { title: r.value, mark: r.mark, row: Some(at), key: marked, text },
            Some((at, r)) => Said {
                title: r.name,
                mark: r.mark,
                row: None,
                key: marked.or(Some((at, Tone::Plain))),
                text,
            },
        }
    }
}

/// What a [QuickCard] says besides its fields, and by which rows.
struct Said<'a> {
    title: &'a str,
    mark: Mark,
    /// The row whose value is the title.
    row: Option<usize>,
    /// The row whose value is the key value.
    key: Option<(usize, Tone)>,
    /// The row whose value is the text.
    text: Option<usize>,
}

impl Said<'_> {
    /// The rows it says.
    fn rows(&self) -> [Option<usize>; 3] {
        [self.row, self.key.map(|(at, _)| at), self.text]
    }
}

/// The row [Tooltip::row] added, to give a unit, a mark or its place in a [QuickCard].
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

    /// Makes the row's value the card's key value, at the title's right: a size, a level. An item's first one counts.
    pub fn key(self) -> Self {
        self.outcome(Tone::Plain)
    }

    /// Makes the row's value the card's key value, as [Self::key], read as `tone`: how a call ended.
    pub fn outcome(self, tone: Tone) -> Self {
        self.place(Place::Key(tone))
    }

    /// Says the title holds the row's value already: `IDR` of an `IDR frame`.
    pub fn in_title(self) -> Self {
        self.place(Place::Title)
    }

    /// Makes the row one of the card's main fields, which come before the others: what the item is looked up for.
    pub fn main(self) -> Self {
        self.place(Place::Main)
    }

    /// Wraps the row's value in the place of the card's fields: a log line, a note.
    pub fn text(self) -> Self {
        self.place(Place::Text)
    }

    fn place(self, place: Place) -> Self {
        if let Some(l) = self.tooltip.lines.last_mut() {
            l.place = place;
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
        self.items.push(Item { ordinal, title: None, last: None, lines: at..at });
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

    /// Gives the current item the last one of its kind before it: `kind` as people name it, and where that item shows.
    pub fn set_last(&mut self, kind: &str, at: Tick) {
        let kind = self.texts.push(kind);
        if let Some(last) = self.items.last_mut() {
            last.last = Some((kind, at));
        }
    }

    /// Moves where the last items of a kind show to the clock `to` answers ticks of; one it has no tick for is dropped.
    pub fn place_last(&mut self, to: impl Fn(Tick) -> Option<Tick>) {
        for item in &mut self.items {
            item.last = item.last.and_then(|(kind, at)| Some((kind, to(at)?)));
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
        self.lines.push(Line {
            heading,
            name,
            value,
            unit: None,
            mark: Mark::None,
            place: Place::Field,
        });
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
            last: i.last,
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
