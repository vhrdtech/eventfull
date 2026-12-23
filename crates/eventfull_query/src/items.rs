//! The items or samples of a range, decoded.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use eventfull_core::RunId;
use eventfull_store::NumberBufs;
use eventfull_time::TickSpan;
use eventfull_view::decode::{CellValue, Cells, DecoderKind, RunAt, TrackDecoder};
use eventfull_view::series::value_name;
use serde::{Deserialize, Serialize};
use ww_tape::{ItemsOwned, TrackKindOwned};

use crate::error::QueryError;
use crate::names::TrackName;
use crate::page::{Rows, limit};
use crate::range::{Span, range};
use crate::read::{element, events, not_sealed, series};
use crate::source::{Chosen, View, holds};
use crate::text;

/// Bytes shown of an item no decoder reads.
const BYTES_SHOWN_MAX: usize = 64;
/// The most values shown of one sample.
const VALUES_MAX: usize = 64;

/// Which items.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ItemsArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
    /// The most items.
    pub limit: Option<u32>,
    /// Where to go on.
    pub cursor: Option<String>,
}

/// The answer to the question `items`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemsAnswer {
    /// The track.
    pub track: TrackName,
    /// The name of its clock.
    pub clock: String,
    /// Whether a decoder read the fields; else an item is its bytes.
    pub decoded: bool,
    /// The items in order of their start.
    pub items: Rows<ItemRow>,
    /// What the answer lacks, a sentence each.
    pub trouble: Vec<String>,
}

/// An item or a sample.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemRow {
    /// Its number in its run; none while it is not in the file yet.
    pub number: Option<u64>,
    /// When it is.
    pub at: Span,
    /// The run it is from, as short as it can be typed.
    pub run: String,
    /// Its fields, or a sample's values.
    pub fields: Vec<Field>,
    /// Fields not shown.
    pub fields_left: u64,
    /// Its flags as a number.
    pub flags: u32,
    /// Whether it is from a damaged block and may be wrong.
    pub suspect: bool,
}

/// A field of an item.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Field {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: FieldValue,
    /// Its unit; empty for none.
    pub unit: String,
}

/// The value of a field.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum FieldValue {
    /// A whole number.
    Int(i64),
    /// A number.
    Number(f64),
    /// True or false.
    Flag(bool),
    /// Anything else, as text.
    Text(String),
}

/// The decoders of a track, one per run: a run may define it otherwise.
pub(crate) struct RunDecoders<'a> {
    view: &'a View<'a>,
    chosen: &'a Chosen,
    kept: BTreeMap<RunId, Option<TrackDecoder>>,
}

impl<'a> RunDecoders<'a> {
    pub(crate) fn new(view: &'a View<'a>, chosen: &'a Chosen) -> Self {
        Self { view, chosen, kept: BTreeMap::new() }
    }

    /// The decoder of the items of `run`; none where its definitions do not read.
    pub(crate) fn of(&mut self, run: RunId) -> Option<&TrackDecoder> {
        let (view, chosen) = (self.view, self.chosen);
        self.kept.entry(run).or_insert_with(|| decoder(view, chosen, run)).as_ref()
    }

    /// Whether the fields of the items are read.
    pub(crate) fn decodes(&mut self) -> bool {
        self.of(self.chosen.run).is_some_and(|d| d.kind() != DecoderKind::Bytes)
    }
}

fn decoder(view: &View<'_>, chosen: &Chosen, run: RunId) -> Option<TrackDecoder> {
    match view {
        View::Project(p) => {
            let reader = p.store.read_run(run).ok()?;
            let def = reader.events.described().track_by_id(chosen.id)?.clone();
            Some(p.decoders.for_run_track(&def.items, RunAt::new(run, &reader)))
        }
        View::Tape(t) => Some(t.decoders.for_described_track(&chosen.def.items, &t.described)),
    }
}

fn field(name: &str, value: CellValue<'_>, unit: &str) -> Field {
    Field {
        name: text::name(name),
        value: match value {
            CellValue::Int(x) => FieldValue::Int(x),
            CellValue::Number(x) => FieldValue::Number(x),
            CellValue::Flag(b) => FieldValue::Flag(b),
            CellValue::Text(t) => FieldValue::Text(text::line(t)),
        },
        unit: text::name(unit),
    }
}

/// Where a page starts: `1200+3` is the item after 3 that start at tick 1200.
fn resume(cursor: Option<&str>, asked: TickSpan) -> Result<(TickSpan, u64), QueryError> {
    let Some(cursor) = cursor else { return Ok((asked, 0)) };
    let wrong = || QueryError::Argument { name: "cursor", why: "not one of an answer".to_owned() };
    let (tick, skip) = cursor.split_once('+').ok_or_else(wrong)?;
    let tick: i64 = tick.parse().ok().ok_or_else(wrong)?;
    let skip: u64 = skip.parse().ok().ok_or_else(wrong)?;
    let start = tick.max(asked.start().0);
    let span = TickSpan::new(eventfull_time::Tick(start), asked.end()).ok_or_else(wrong)?;
    Ok((span, skip))
}

/// Where the data of `chosen` starts, as far as it is known cheaply.
pub(crate) fn first_tick(view: &View<'_>, chosen: &Chosen) -> Option<eventfull_time::Tick> {
    let held = match (view, chosen.asked) {
        (View::Project(p), None) => {
            let track = p.timeline.track(chosen.id).ok()?;
            return track.layers.iter().filter_map(|l| l.reach).map(|r| r.start()).min();
        }
        (View::Project(p), Some(run)) => p.holds(run, chosen.id),
        (View::Tape(t), _) => holds(&t.chain, chosen.id, &chosen.def),
    };
    held?.ticks.map(|t| eventfull_time::Tick(t.0))
}

pub(crate) fn answer(view: &View<'_>, args: &ItemsArgs) -> Result<ItemsAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let first = if args.from.is_some() || args.to.is_some() {
        first_tick(view, &chosen)
    } else {
        None
    };
    let asked = range(chosen.clock.as_ref(), first, (args.from.as_deref(), args.to.as_deref()))?;
    let at = resume(args.cursor.as_deref(), asked)?;
    let limit = limit(args.limit)?;
    let (items, decoded) = match &chosen.def.kind {
        TrackKindOwned::Events(_) => {
            let mut decoders = RunDecoders::new(view, &chosen);
            let decoded = decoders.decodes();
            (event_rows(view, &chosen, at, (limit, &mut decoders))?, decoded)
        }
        TrackKindOwned::Series(g) if g.axes.is_empty() => (sample_rows(view, &chosen, at.0, limit)?, true),
        TrackKindOwned::Series(_) => {
            return Err(QueryError::Nothing("a grid's cells are not listed; ask \"stats\" for what they hold".to_owned()));
        }
        _ => return Err(QueryError::Nothing("the track's kind holds no items this program reads".to_owned())),
    };
    Ok(ItemsAnswer {
        clock: chosen.clock.as_ref().map_or_else(String::new, |c| text::name(c.label())),
        decoded,
        items,
        trouble: not_sealed(view, &chosen).into_iter().collect(),
        track: chosen.name,
    })
}

/// The items that start in the span of `at`, but for as many at its first tick as it says.
fn event_rows(
    view: &View<'_>,
    chosen: &Chosen,
    (span, skip): (TickSpan, u64),
    (limit, decoders): (usize, &mut RunDecoders<'_>),
) -> Result<Rows<ItemRow>, QueryError> {
    let clock = chosen.clock.as_ref();
    let mut rows: Vec<ItemRow> = Vec::new();
    let mut next = None;
    // the tick of the last item seen and how many were seen there
    let mut seen = (i64::MIN, 0_u64);
    let mut cells = Cells::default();
    events(view, chosen, span, &mut |e| {
        seen = if e.start == seen.0 { (seen.0, seen.1 + 1) } else { (e.start, 1) };
        if e.start == span.start().0 && seen.1 <= skip {
            return ControlFlow::Continue(());
        }
        if rows.len() == limit {
            next = Some(format!("{}+{}", e.start, seen.1 - 1));
            return ControlFlow::Break(());
        }
        let decoder = decoders.of(e.run).filter(|d| d.kind() != DecoderKind::Bytes);
        let (fields, fields_left) = if let Some(decoder) = decoder {
            decoder.cells(e.payload, e.flags, &mut cells);
            (cells.iter().map(|c| field(c.name, c.value, c.unit)).collect(), cells.dropped() as u64)
        } else {
            let hex = FieldValue::Text(text::hex(e.payload, BYTES_SHOWN_MAX));
            (vec![Field { name: "bytes".to_owned(), value: hex, unit: String::new() }], 0)
        };
        let ends = eventfull_time::Tick(e.end.max(e.start));
        rows.push(ItemRow {
            number: e.number,
            at: Span::of(clock, TickSpan::new(eventfull_time::Tick(e.start), ends).unwrap_or(span)),
            run: view.runs().of(e.run).short,
            fields,
            fields_left,
            flags: e.flags,
            suspect: e.suspect,
        });
        ControlFlow::Continue(())
    })?;
    Ok(Rows { left: next.is_none().then_some(0), next, rows })
}

/// The names of the values of a sample of `chosen`, and their unit.
pub(crate) fn value_names(chosen: &Chosen) -> Result<(Vec<String>, String), QueryError> {
    let (_, channels, parts) = element(chosen)?;
    let names = (0..channels.saturating_mul(parts)).take(VALUES_MAX);
    let names = names.map(|i| {
        let only = channels == 1 && parts != 2;
        value_name(i, (channels, parts), only.then_some("value")).to_string()
    });
    let unit = match &chosen.def.items {
        ItemsOwned::Numbers { unit: Some(unit), .. } => eventfull_view::inspect::words::unit_symbol(unit),
        _ => String::new(),
    };
    Ok((names.collect(), text::name(&unit)))
}

fn sample_rows(view: &View<'_>, chosen: &Chosen, span: TickSpan, limit: usize) -> Result<Rows<ItemRow>, QueryError> {
    let clock = chosen.clock.as_ref();
    let (_, channels, parts) = element(chosen)?;
    let width = channels.saturating_mul(parts).max(1);
    let (names, unit) = value_names(chosen)?;
    let mut rows: Vec<ItemRow> = Vec::new();
    let (mut next, mut left) = (None, 0_u64);
    let mut bufs = NumberBufs::default();
    series(view, chosen, span, &mut |stretches| {
        for part in stretches {
            let room = (limit - rows.len()) as u64;
            let end = part.samples.end.min(part.samples.start.saturating_add(room));
            if end < part.samples.end && next.is_none() {
                next = part.tick(end).map(|t| format!("{t}+0"));
            }
            left += part.samples.end - end;
            if end == part.samples.start {
                continue;
            }
            let run = view.runs().of(part.run).short;
            part.numbers(chosen.id, part.samples.start..end, &mut bufs, &mut |first, numbers| {
                for (i, sample) in (first..).zip(numbers.chunks_exact(width)) {
                    let Some(at) = part.tick(i).and_then(|t| TickSpan::instant(eventfull_time::Tick(t)).into()) else {
                        continue;
                    };
                    let value = |(name, v): (&String, &f64)| Field {
                        name: name.clone(),
                        value: FieldValue::Number((v - part.zero) * part.worth),
                        unit: unit.clone(),
                    };
                    rows.push(ItemRow {
                        number: Some(i),
                        at: Span::of(clock, at),
                        run: run.clone(),
                        fields: names.iter().zip(sample).map(value).collect(),
                        fields_left: width.saturating_sub(names.len()) as u64,
                        flags: 0,
                        suspect: false,
                    });
                }
            })?;
        }
        Ok(())
    })?;
    Ok(Rows { rows, left: Some(left), next })
}
