//! How often each value comes: bins of numbers, and the most common values of a field.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use eventfull_spread::{Scale, Spread};
use eventfull_time::TickSpan;
use eventfull_view::decode::CellValue;
use serde::{Deserialize, Serialize};
use ww_tape::TrackKindOwned;

use crate::error::QueryError;
use crate::items::FieldValue;
use crate::names::TrackName;
use crate::page::up_to;
use crate::pick::{Picked, channel, number};
use crate::range::Span;
use crate::read::{Holding, events_within, not_sealed, samples};
use crate::source::{Chosen, View};
use crate::stats::grid_cells;
use crate::text;
use crate::times::Times;

/// Bins unless the question says how many, and the most.
const BINS: (u32, u32) = (20, 512);
/// Different values of a field that are told apart.
const VALUES_APART_MAX: usize = 4096;
/// The most common values listed.
const COMMON_MAX: usize = 20;

/// Which field of which range.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistogramArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
    /// The clock of the range and of the answer's times. Without it that of the source
    /// ([Source::on_clock](crate::Source::on_clock)), else the track's own.
    pub clock: Option<String>,
    /// The field or channel; the first channel of samples unless given.
    pub field: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
    /// The most bins.
    pub bins: Option<u32>,
    /// Bins of one ratio instead of one width.
    pub log: bool,
}

/// The answer to the question `histogram`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistogramAnswer {
    /// The track.
    pub track: TrackName,
    /// The field or channel.
    pub field: String,
    /// Its unit; empty for none.
    pub unit: String,
    /// The clock its times are on.
    pub clock: String,
    /// The range asked for.
    pub range: Span,
    /// Items, samples or cells read.
    pub count: u64,
    /// What was read: `items`, `samples` or `cells`.
    pub of: &'static str,
    /// The bins of the numbers in order, the empty ones too; none for a field of texts.
    pub bins: Vec<BinRow>,
    /// Numbers at or under 0, which have no place in bins of one ratio.
    pub not_positive: u64,
    /// Values of minus infinity, in no bin.
    pub below: u64,
    /// Values of infinity, in no bin.
    pub above: u64,
    /// Values that are no number (NaN), in no bin.
    pub nan: u64,
    /// The most common values of a field of whole numbers, flags or texts, the most common first.
    pub common: Vec<CommonValue>,
    /// Different values not listed.
    pub common_left: u64,
    /// Where reading stopped at its limit: ask again with it as `from`. None when all was read.
    pub cut_at: Option<i64>,
    /// What the answer lacks, a sentence each.
    pub trouble: Vec<String>,
}

/// The numbers from `least` up to and without `end`; one value alone has both the same.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BinRow {
    /// Where it starts.
    pub least: f64,
    /// Where it ends.
    pub end: f64,
    /// Numbers in it.
    pub count: u64,
}

/// A value and how often it comes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommonValue {
    /// The value.
    pub value: FieldValue,
    /// How often it comes.
    pub count: u64,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Exact {
    Int(i64),
    Flag(bool),
    Text(String),
}

/// The values of a field that can be told apart, each with its count.
#[derive(Default)]
struct Common {
    counts: BTreeMap<Exact, u64>,
    over: bool,
}

impl Common {
    fn add(&mut self, value: CellValue<'_>) {
        let value = match value {
            CellValue::Int(x) => Exact::Int(x),
            CellValue::Flag(b) => Exact::Flag(b),
            CellValue::Text(t) => Exact::Text(text::name(t)),
            CellValue::Number(_) => return,
        };
        if let Some(count) = self.counts.get_mut(&value) {
            *count += 1;
        } else if self.counts.len() < VALUES_APART_MAX {
            self.counts.insert(value, 1);
        } else {
            self.over = true;
        }
    }

    fn rows(self) -> (Vec<CommonValue>, u64) {
        let mut all: Vec<_> = self.counts.into_iter().collect();
        // a stable sort: equal counts stay in the order of their values
        all.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let left = all.len().saturating_sub(COMMON_MAX) as u64;
        let rows = all.into_iter().take(COMMON_MAX).map(|(value, count)| CommonValue {
            value: match value {
                Exact::Int(x) => FieldValue::Int(x),
                Exact::Flag(b) => FieldValue::Flag(b),
                Exact::Text(t) => FieldValue::Text(t),
            },
            count,
        });
        (rows.collect(), left)
    }
}

/// What was counted.
struct Counted {
    field: String,
    unit: String,
    count: u64,
    spread: Spread,
    worth: f64,
    common: Common,
    cut: Option<i64>,
    trouble: Vec<String>,
}

pub(crate) fn answer(view: &View<'_>, args: &HistogramArgs) -> Result<HistogramAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let times = Times::new(view, &chosen, args.clock.as_deref())?;
    let asked = times.range(view, &chosen, (args.from.as_deref(), args.to.as_deref()))?;
    let bins_max = up_to("bins", args.bins, BINS)?;
    let field = args.field.as_deref();
    let (of, counted) = match &chosen.def.kind {
        TrackKindOwned::Series(g) if !g.axes.is_empty() => {
            if args.from.is_some() || args.to.is_some() {
                return Err(QueryError::Nothing("a grid is counted whole; ask without \"from\" and \"to\"".to_owned()));
            }
            ("cells", of_grid(view, &chosen)?)
        }
        _ => match Holding::of(&chosen)? {
            Holding::Items => ("items", of_items(view, &chosen, asked, field)?),
            Holding::Samples => ("samples", of_samples(view, &chosen, asked, field)?),
        },
    };
    let scale = if args.log { Scale::Log } else { Scale::Linear };
    let bins = counted.spread.bins(scale, bins_max).into_iter().map(|b| BinRow {
        least: b.least * counted.worth,
        end: b.end * counted.worth,
        count: b.count,
    });
    let mut trouble = counted.trouble;
    if counted.common.over {
        trouble.push(format!(
            "The field has more than {VALUES_APART_MAX} different values; those that came first are counted one by one."
        ));
    }
    trouble.extend(not_sealed(view, &chosen));
    let (common, common_left) = counted.common.rows();
    Ok(HistogramAnswer {
        field: counted.field,
        unit: counted.unit,
        clock: times.name(),
        range: times.span(asked),
        count: counted.count,
        of,
        bins: bins.collect(),
        not_positive: if args.log { counted.spread.not_positive() } else { 0 },
        below: counted.spread.below(),
        above: counted.spread.above(),
        nan: counted.spread.nan(),
        common,
        common_left,
        cut_at: counted.cut.and_then(|t| times.tick(t)),
        trouble,
        track: chosen.name,
    })
}

fn of_grid(view: &View<'_>, chosen: &Chosen) -> Result<Counted, QueryError> {
    let cells = grid_cells(view, chosen)?;
    Ok(Counted {
        field: "value".to_owned(),
        unit: cells.unit,
        count: cells.count,
        spread: cells.spread,
        worth: cells.worth,
        common: Common::default(),
        cut: None,
        trouble: cells.trouble,
    })
}

fn of_items(view: &View<'_>, chosen: &Chosen, asked: TickSpan, field: Option<&str>) -> Result<Counted, QueryError> {
    // without a field none is found, and the refusal names those there are
    let mut picked = Picked::new(view, chosen, field.unwrap_or_default());
    let (mut spread, mut common, mut count) = (Spread::default(), Common::default(), 0);
    let cut = events_within(view, chosen, asked, &mut |e| {
        count += 1;
        picked.read(e);
        if let Some(value) = picked.value() {
            common.add(value);
            if !matches!(value, CellValue::Flag(_))
                && let Some(x) = number(value)
            {
                spread.add(x);
            }
        }
        // the first item says which fields there are
        if field.is_none() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    match (picked.is_there(count), field) {
        (Err(QueryError::NotFound { near, .. }), None) => {
            let why = format!("say which field: {}", near.join(", "));
            return Err(QueryError::Argument { name: "field", why });
        }
        (there, _) => there?,
    }
    Ok(Counted {
        field: picked.name(),
        unit: picked.unit().to_owned(),
        count,
        spread,
        worth: 1.0,
        common,
        cut,
        trouble: Vec::new(),
    })
}

fn of_samples(view: &View<'_>, chosen: &Chosen, asked: TickSpan, field: Option<&str>) -> Result<Counted, QueryError> {
    let channel = channel(chosen, field)?;
    let (mut spread, mut count) = (Spread::default(), 0);
    let cut = samples(view, chosen, (asked, view.budget().samples(channel.width)), &mut |part, _, numbers| {
        for v in channel.of(numbers) {
            spread.add(part.value(v));
            count += 1;
        }
        ControlFlow::Continue(())
    })?;
    Ok(Counted {
        field: channel.name,
        unit: channel.unit,
        count,
        spread,
        worth: 1.0,
        common: Common::default(),
        cut,
        trouble: Vec::new(),
    })
}
