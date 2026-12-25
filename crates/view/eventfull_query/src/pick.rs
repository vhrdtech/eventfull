//! One value of each item or sample: a field, the length, the interval, or a channel.

use eventfull_view::decode::{CellValue, Cells, DecoderKind};
use serde::Serialize;

use crate::error::QueryError;
use crate::items::{Field, RunDecoders, field, value_names};
use crate::moments::real;
use crate::read::{Event, element};
use crate::source::{Chosen, View};
use crate::text;

/// The length of an item, from its start to its end.
pub(crate) const LENGTH: &str = "(length)";
/// The time from the start of the item before to an item's own.
pub(crate) const INTERVAL: &str = "(interval)";
/// Bytes shown of an item no decoder reads.
const BYTES_SHOWN_MAX: usize = 64;
/// Fields an error names.
const FIELDS_NAMED_MAX: usize = 32;

/// The fields of the items of a track, one item at a time; its bytes where no decoder reads it.
pub(crate) struct ItemCells<'a> {
    decoders: RunDecoders<'a>,
    cells: Cells,
    bytes: Option<String>,
}

/// A field as it is read: its name, value and unit.
pub(crate) type CellRead<'c> = (&'c str, CellValue<'c>, &'c str);

impl<'a> ItemCells<'a> {
    pub(crate) fn new(view: &'a View<'a>, chosen: &'a Chosen) -> Self {
        Self {
            decoders: RunDecoders::new(view, chosen),
            cells: Cells::default(),
            bytes: None,
        }
    }

    /// Whether the fields of the items are read.
    pub(crate) fn decodes(&mut self) -> bool {
        self.decoders.decodes()
    }

    pub(crate) fn read(&mut self, e: &Event<'_>) {
        match self.decoders.of(e.run).filter(|d| d.kind() != DecoderKind::Bytes) {
            Some(decoder) => {
                self.bytes = None;
                decoder.cells(e.payload, e.flags, &mut self.cells);
            }
            None => self.bytes = Some(text::hex(e.payload, BYTES_SHOWN_MAX)),
        }
    }

    /// The fields of the item read last.
    pub(crate) fn iter(&self) -> impl Iterator<Item = CellRead<'_>> {
        let decoded = if self.bytes.is_none() { usize::MAX } else { 0 };
        let bytes = self.bytes.iter().map(|b| ("bytes", CellValue::Text(b), ""));
        bytes.chain(self.cells.iter().take(decoded).map(|c| (c.name, c.value, c.unit)))
    }

    /// The same as an answer has them, and how many are left out.
    pub(crate) fn fields(&self) -> (Vec<Field>, u64) {
        let left = if self.bytes.is_none() { self.cells.dropped() as u64 } else { 0 };
        (self.iter().map(|(name, value, unit)| field(name, value, unit)).collect(), left)
    }
}

/// `value` as a number: true is 1. None for a text.
pub(crate) fn number(value: CellValue<'_>) -> Option<f64> {
    match value {
        #[expect(clippy::cast_precision_loss, reason = "a number to count")]
        CellValue::Int(x) => Some(x as f64),
        CellValue::Number(x) => Some(x),
        CellValue::Flag(b) => Some(f64::from(u8::from(b))),
        CellValue::Text(_) => None,
    }
}

/// What 1 tick of the clock of `chosen` is worth, and in what unit.
pub(crate) fn tick_worth(chosen: &Chosen) -> (f64, &'static str) {
    // a clock that counts places has no seconds either
    chosen
        .clock
        .as_ref()
        .and_then(eventfull_time::Clock::ticks_per_second)
        .map_or((1.0, "ticks"), |rate| {
            let (ticks, seconds) = rate.parts();
            (real(seconds) / real(ticks), "s")
        })
}

enum What {
    Length,
    Interval,
    Field(String),
}

/// One field of each item, by its name.
pub(crate) struct Picked<'a> {
    what: What,
    pub items: ItemCells<'a>,
    /// Where the item before starts; what an interval counts from
    pub previous: Option<i64>,
    tick: (f64, &'static str),
    time: Option<f64>,
    /// Where the field is among those of the item read last
    at: Option<usize>,
    unit: String,
    found: bool,
    numbers: bool,
    /// Fields seen while the one asked for was not
    others: Vec<String>,
}

impl<'a> Picked<'a> {
    pub(crate) fn new(view: &'a View<'a>, chosen: &'a Chosen, field: &str) -> Self {
        let what = match field.trim() {
            LENGTH => What::Length,
            INTERVAL => What::Interval,
            name => What::Field(name.to_owned()),
        };
        let tick = tick_worth(chosen);
        let unit = if matches!(what, What::Field(_)) { "" } else { tick.1 };
        Self {
            what,
            items: ItemCells::new(view, chosen),
            previous: None,
            tick,
            time: None,
            at: None,
            unit: unit.to_owned(),
            found: false,
            numbers: false,
            others: Vec::new(),
        }
    }

    /// Whether an item's value counts from the item before.
    pub(crate) fn is_interval(&self) -> bool {
        matches!(self.what, What::Interval)
    }

    pub(crate) fn name(&self) -> String {
        match &self.what {
            What::Length => LENGTH.to_owned(),
            What::Interval => INTERVAL.to_owned(),
            What::Field(name) => text::name(name),
        }
    }

    pub(crate) fn unit(&self) -> &str {
        &self.unit
    }

    pub(crate) fn read(&mut self, e: &Event<'_>) {
        let since = self.previous.replace(e.start).map(|p| e.start.abs_diff(p));
        match &self.what {
            What::Length => self.time = Some(real(e.end.max(e.start).abs_diff(e.start)) * self.tick.0),
            What::Interval => self.time = since.map(|t| real(t) * self.tick.0),
            What::Field(asked) => {
                self.items.read(e);
                self.at = self.items.iter().position(|(name, ..)| name == asked);
                if let Some((_, value, unit)) = self.at.and_then(|i| self.items.iter().nth(i)) {
                    if !self.found {
                        self.unit = text::name(unit);
                    }
                    self.found = true;
                    self.numbers |= number(value).is_some();
                } else if !self.found {
                    for (name, ..) in self.items.iter() {
                        if self.others.len() < FIELDS_NAMED_MAX && !self.others.iter().any(|o| o == name) {
                            self.others.push(name.to_owned());
                        }
                    }
                }
                return;
            }
        }
        self.found |= self.time.is_some();
        self.numbers |= self.time.is_some();
    }

    /// The field of the item read last; none where it has none.
    pub(crate) fn value(&self) -> Option<CellValue<'_>> {
        match self.what {
            What::Field(_) => self.items.iter().nth(self.at?).map(|(_, value, _)| value),
            What::Length | What::Interval => self.time.map(CellValue::Number),
        }
    }

    /// Refuses a field that none of the items read had.
    pub(crate) fn is_there(&self, items: u64) -> Result<(), QueryError> {
        if self.found || items == 0 || self.is_interval() {
            return Ok(());
        }
        let mut near: Vec<String> = self.others.iter().map(|o| text::name(o)).collect();
        near.extend([LENGTH.to_owned(), INTERVAL.to_owned()]);
        Err(QueryError::NotFound { what: "field", typed: self.name(), near })
    }

    /// As [Self::is_there], and refuses a field that holds no numbers.
    pub(crate) fn has_numbers(&self, items: u64) -> Result<(), QueryError> {
        self.is_there(items)?;
        if self.found && !self.numbers {
            return Err(QueryError::Nothing(format!("field \"{}\" holds texts, no numbers", self.name())));
        }
        Ok(())
    }
}

/// One channel of a series.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Channel {
    pub name: String,
    pub unit: String,
    /// Where its value is in a sample of this many
    pub index: usize,
    pub width: usize,
    /// Whether a value and the one after it are the two parts of a complex number
    pub complex: bool,
}

/// The channel of series `chosen` typed as `asked`; its first one unless given.
pub(crate) fn channel(chosen: &Chosen, asked: Option<&str>) -> Result<Channel, QueryError> {
    let (_, channels, parts) = element(chosen)?;
    let (names, unit) = value_names(chosen)?;
    let index = match asked {
        None => 0,
        Some(asked) => names.iter().position(|n| n == asked.trim()).ok_or_else(|| QueryError::NotFound {
            what: "channel",
            typed: text::name(asked),
            near: names.clone(),
        })?,
    };
    Ok(Channel {
        name: names.get(index).cloned().unwrap_or_default(),
        unit,
        index,
        width: channels.saturating_mul(parts).max(1),
        complex: parts == 2,
    })
}

impl Channel {
    /// The channel's values of the samples `numbers`, as stored.
    pub(crate) fn of<'n>(&self, numbers: &'n [f64]) -> impl Iterator<Item = f64> + 'n {
        numbers.iter().skip(self.index).step_by(self.width).copied()
    }
}
