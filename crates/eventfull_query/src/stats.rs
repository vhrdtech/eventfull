//! Statistics of a range: count, least, most, mean and percentiles of each field or channel.

use std::ops::ControlFlow;

use eventfull_spread::{Counter, Error as CountError, Lanes, Open, Spread, What};
use eventfull_store::{ChainReader, NumberBufs, PieceSources};
use eventfull_time::TickSpan;
use eventfull_view::decode::{CellValue, Cells};
use serde::{Deserialize, Serialize};
use ww_tape::TrackKindOwned;

use crate::error::QueryError;
use crate::items::{RunDecoders, first_tick, value_names};
use crate::names::TrackName;
use crate::range::{Span, range};
use crate::read::{element, events, not_sealed, series};
use crate::source::{Chosen, View};
use crate::text;

/// The most items decoded for one answer.
pub const ITEMS_READ_MAX: u64 = 2_000_000;
/// The most values read for one answer.
pub const VALUES_READ_MAX: u64 = 50_000_000;
/// The most fields counted.
const FIELDS_MAX: usize = 64;
/// Samples read at once.
const SAMPLES_PIECE: u64 = 1 << 16;
/// The percentiles told, in thousandths.
const QUANTILES: [u32; 5] = [10, 100, 500, 900, 990];

/// Which range of which track.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StatsArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
}

/// The answer to the question `stats`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatsAnswer {
    /// The track.
    pub track: TrackName,
    /// The range asked for.
    pub range: Span,
    /// Items, samples or cells counted.
    pub count: u64,
    /// What was counted: `items`, `samples` or `cells`.
    pub of: &'static str,
    /// A row for each number field, or each channel.
    pub fields: Vec<FieldStats>,
    /// Where counting stopped at the limit on data read: ask again with it as `from`. None when all was counted.
    pub cut_at: Option<i64>,
    /// What the answer lacks, a sentence each.
    pub trouble: Vec<String>,
}

/// The numbers of one field or channel.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldStats {
    /// Its name.
    pub name: String,
    /// Its unit; empty for none.
    pub unit: String,
    /// Numbers counted.
    pub count: u64,
    /// The least.
    pub least: Option<f64>,
    /// The most.
    pub most: Option<f64>,
    /// The mean.
    pub mean: Option<f64>,
    /// The percentiles.
    pub percentiles: Vec<Percentile>,
    /// Values that are no number (NaN), left out.
    pub nan: u64,
}

/// The value this share of the numbers does not pass.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Percentile {
    /// The share, in percent.
    pub percent: f64,
    /// The value.
    pub value: f64,
    /// Whether it is exact; else it is near.
    pub exact: bool,
}

fn row(name: String, unit: String, spread: &Spread, worth: f64) -> FieldStats {
    let of = |x: f64| x * worth;
    let percentile = |per_mille: u32| {
        let near = spread.quantile(per_mille)?;
        Some(Percentile {
            percent: f64::from(per_mille) / 10.0,
            value: of(near.value()),
            exact: near.is_exact(),
        })
    };
    FieldStats {
        name,
        unit,
        count: spread.count(),
        least: spread.least().map(of),
        most: spread.most().map(of),
        mean: spread.mean().map(of),
        percentiles: QUANTILES.into_iter().filter_map(percentile).collect(),
        nan: spread.nan(),
    }
}

/// What was counted.
#[derive(Default)]
struct Counted {
    count: u64,
    fields: Vec<FieldStats>,
    cut_at: Option<i64>,
    trouble: Vec<String>,
}

pub(crate) fn answer(view: &View<'_>, args: &StatsArgs) -> Result<StatsAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let clock = chosen.clock.as_ref();
    let bounded = args.from.is_some() || args.to.is_some();
    let first = if bounded { first_tick(view, &chosen) } else { None };
    let asked = range(clock, first, (args.from.as_deref(), args.to.as_deref()))?;
    let (of, mut counted) = match &chosen.def.kind {
        TrackKindOwned::Events(_) => ("items", of_events(view, &chosen, asked)?),
        TrackKindOwned::Series(g) if g.axes.is_empty() => ("samples", of_series(view, &chosen, asked)?),
        TrackKindOwned::Series(_) if bounded => {
            return Err(QueryError::Nothing("a grid is counted whole; ask without \"from\" and \"to\"".to_owned()));
        }
        TrackKindOwned::Series(_) => ("cells", of_grid(view, &chosen)?),
        _ => return Err(QueryError::Nothing("the track's kind holds no numbers this program reads".to_owned())),
    };
    counted.trouble.extend(not_sealed(view, &chosen));
    Ok(StatsAnswer {
        range: Span::of(clock, asked),
        count: counted.count,
        of,
        fields: counted.fields,
        cut_at: counted.cut_at,
        trouble: counted.trouble,
        track: chosen.name,
    })
}

fn of_events(view: &View<'_>, chosen: &Chosen, asked: TickSpan) -> Result<Counted, QueryError> {
    let mut decoders = RunDecoders::new(view, chosen);
    let mut out = Counted::default();
    let mut fields: Vec<(String, String, Spread)> = Vec::new();
    let (mut lengths, mut left_out) = (Spread::default(), false);
    let (mut cells, mut last) = (Cells::default(), i64::MIN);
    events(view, chosen, asked, &mut |e| {
        // items of one tick are counted together, so that a next range starts after them
        if out.count >= ITEMS_READ_MAX && e.start > last {
            out.cut_at = Some(e.start);
            return ControlFlow::Break(());
        }
        (last, out.count) = (e.start, out.count + 1);
        if e.end > e.start {
            #[expect(clippy::cast_precision_loss, reason = "a length to count")]
            lengths.add(e.end.abs_diff(e.start) as f64);
        }
        let Some(decoder) = decoders.of(e.run) else {
            return ControlFlow::Continue(());
        };
        decoder.cells(e.payload, e.flags, &mut cells);
        for cell in cells.iter() {
            #[expect(clippy::cast_precision_loss, reason = "a number to count")]
            let x = match cell.value {
                CellValue::Int(x) => x as f64,
                CellValue::Number(x) => x,
                CellValue::Flag(_) | CellValue::Text(_) => continue,
            };
            if let Some(f) = fields.iter_mut().find(|f| f.0 == cell.name) {
                f.2.add(x);
            } else if fields.len() < FIELDS_MAX {
                let mut spread = Spread::default();
                spread.add(x);
                fields.push((cell.name.to_owned(), cell.unit.to_owned(), spread));
            } else {
                left_out = true;
            }
        }
        ControlFlow::Continue(())
    })?;
    out.fields = fields.iter().map(|(name, unit, s)| row(text::name(name), text::name(unit), s, 1.0)).collect();
    if lengths.count() > 0 {
        let (per_second, unit) = chosen.clock.as_ref().map_or((1.0, "ticks"), |c| {
            let (ticks, per) = c.ticks_per_second().parts();
            #[expect(clippy::cast_precision_loss, reason = "a rate to show")]
            let rate = ticks as f64 / per as f64;
            (rate, "s")
        });
        out.fields.insert(0, row("(length)".to_owned(), unit.to_owned(), &lengths, 1.0 / per_second));
    }
    if left_out {
        out.trouble.push(format!("Only the first {FIELDS_MAX} number fields are counted."));
    }
    Ok(out)
}

fn of_series(view: &View<'_>, chosen: &Chosen, asked: TickSpan) -> Result<Counted, QueryError> {
    let (_, channels, parts) = element(chosen)?;
    let width = channels.saturating_mul(parts).max(1);
    let (names, unit) = value_names(chosen)?;
    let mut spreads = vec![Spread::default(); names.len()];
    let samples_max = (VALUES_READ_MAX / width as u64).max(1);
    let mut out = Counted::default();
    let mut bufs = NumberBufs::default();
    series(view, chosen, asked, &mut |stretches| {
        for part in stretches {
            let mut from = part.samples.start;
            while from < part.samples.end {
                if out.count >= samples_max {
                    out.cut_at = part.tick(from);
                    return Ok(());
                }
                let to = part.samples.end.min(from + SAMPLES_PIECE.min(samples_max - out.count));
                part.numbers(chosen.id, from..to, &mut bufs, &mut |_, numbers| {
                    for sample in numbers.chunks_exact(width) {
                        for (spread, v) in spreads.iter_mut().zip(sample) {
                            spread.add((v - part.zero) * part.worth);
                        }
                    }
                })?;
                out.count += to - from;
                from = to;
            }
        }
        Ok(())
    })?;
    out.fields = names.into_iter().zip(&spreads).map(|(name, s)| row(name, unit.clone(), s, 1.0)).collect();
    if width > spreads.len() {
        out.trouble
            .push(format!("Only the first {} of {width} values of a sample are counted.", spreads.len()));
    }
    Ok(out)
}

/// The cells of the run a grid's definition is from.
fn of_grid(view: &View<'_>, chosen: &Chosen) -> Result<Counted, QueryError> {
    match view {
        View::Project(p) => {
            let reader = p.store.read_run(chosen.run)?;
            let mut out = count_grid(reader.chain_of(chosen.id), chosen)?;
            if chosen.asked.is_none() && p.timeline.track(chosen.id)?.layers.len() > 1 {
                let run = p.runs.of(chosen.run).short;
                out.trouble
                    .push(format!("The track is shown from several runs; the cells counted are those of run {run}."));
            }
            Ok(out)
        }
        View::Tape(t) => count_grid(&t.chain, chosen),
    }
}

fn count_grid<P: PieceSources + Sync>(chain: &ChainReader<P>, chosen: &Chosen) -> Result<Counted, QueryError> {
    let refused = |e: CountError| match e {
        CountError::Store(e) => QueryError::from(e),
        other => QueryError::Nothing(text::line(&format!("the cells are not counted: {other}"))),
    };
    let what = What::Numbers(Lanes::These(0..1));
    let mut counter = Counter::new(chain, chosen.id, what, &eventfull_view::inspect::type_tree::no_resolve).map_err(refused)?;
    let mut out = Counted::default();
    let values = |c: &Counter| c.spreads().iter().map(Spread::count).sum::<u64>();
    loop {
        let progress = counter.read_piece(chain, Open::Count).map_err(refused)?;
        if progress.is_whole() {
            break;
        }
        if values(&counter) >= VALUES_READ_MAX {
            out.trouble
                .push(format!("Only the first {} of {} time steps are counted.", progress.passed, progress.held));
            break;
        }
    }
    out.count = values(&counter);
    let worth = counter.worth().to_f64();
    let (_, unit) = value_names(chosen)?;
    out.fields = counter.spreads().iter().map(|s| row("value".to_owned(), unit.clone(), s, worth)).collect();
    Ok(out)
}
