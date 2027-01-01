//! Statistics of a range: count, least, most, mean, RMS, deviation and percentiles of each field or channel.

use std::ops::ControlFlow;

use eventfull_spread::{Counter, Error as CountError, Lanes, Open, Spread, What};
use eventfull_store::{ChainReader, PieceSources};
use eventfull_time::TickSpan;
use eventfull_view::decode::CellValue;
use serde::{Deserialize, Serialize};
use ww_tape::TrackKindOwned;

use crate::budget::Budget;
use crate::error::QueryError;
use crate::items::value_names;
use crate::moments::{Moments, real};
use crate::names::TrackName;
use crate::pick::{INTERVAL, ItemCells, LENGTH, number, tick_worth};
use crate::range::Span;
use crate::read::{element, events_within, not_sealed, samples};
use crate::source::{Chosen, View};
use crate::text;
use crate::times::Times;

/// The most fields counted.
const FIELDS_MAX: usize = 64;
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
    /// The clock of the range and of the answer's times. Without it that of the source
    /// ([Source::on_clock](crate::Source::on_clock)), else the track's own.
    pub clock: Option<String>,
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
    /// The clock its times are on.
    pub clock: String,
    /// The range asked for.
    pub range: Span,
    /// Items, samples or cells counted.
    pub count: u64,
    /// What was counted: `items`, `samples` or `cells`.
    pub of: &'static str,
    /// Items a second, from the start of the first counted to the start of the last; none for samples and cells.
    pub rate: Option<f64>,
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
    /// The square root of the mean square of the finite numbers; none for a grid.
    pub rms: Option<f64>,
    /// The standard deviation of the finite numbers; none for a grid.
    pub deviation: Option<f64>,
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

/// Numbers counted: their spread, mean and mean square.
#[derive(Clone, Default)]
pub(crate) struct Tally {
    spread: Spread,
    moments: Moments,
}

impl Tally {
    pub(crate) fn add(&mut self, x: f64) {
        self.spread.add(x);
        self.moments.add(x);
    }

    pub(crate) fn row(&self, name: String, unit: String) -> FieldStats {
        FieldStats {
            rms: self.moments.rms(),
            deviation: self.moments.deviation(),
            ..row(name, unit, &self.spread, 1.0)
        }
    }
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
        rms: None,
        deviation: None,
        percentiles: QUANTILES.into_iter().filter_map(percentile).collect(),
        nan: spread.nan(),
    }
}

/// What was counted.
#[derive(Default)]
struct Counted {
    count: u64,
    rate: Option<f64>,
    fields: Vec<FieldStats>,
    cut_at: Option<i64>,
    trouble: Vec<String>,
}

pub(crate) fn answer(view: &View<'_>, args: &StatsArgs) -> Result<StatsAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let bounded = args.from.is_some() || args.to.is_some();
    let times = Times::new(view, &chosen, args.clock.as_deref())?;
    let asked = times.range(view, &chosen, (args.from.as_deref(), args.to.as_deref()))?;
    let (of, mut counted) = match &chosen.def.kind {
        TrackKindOwned::Events(_) => ("items", of_events(view, &chosen, asked)?),
        TrackKindOwned::Series(g) if g.axes.is_empty() => ("samples", of_series(view, &chosen, asked)?),
        TrackKindOwned::Series(_) if bounded => {
            return Err(QueryError::Nothing("a grid is counted whole; ask without \"from\" and \"to\"".to_owned()));
        }
        TrackKindOwned::Series(_) => ("cells", of_grid(view, &chosen)?),
        TrackKindOwned::Levels(_) => {
            return Err(QueryError::Nothing(
                "a bank of digital signals holds changes, not numbers; ask \"track\" for how many".to_owned(),
            ));
        }
        TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => {
            return Err(QueryError::Nothing("the track's kind holds no numbers this program reads".to_owned()));
        }
    };
    counted.trouble.extend(not_sealed(view, &chosen));
    Ok(StatsAnswer {
        clock: times.name(),
        range: times.span(asked),
        count: counted.count,
        of,
        rate: counted.rate,
        fields: counted.fields,
        cut_at: counted.cut_at.and_then(|t| times.tick(t)),
        trouble: counted.trouble,
        track: chosen.name,
    })
}

fn of_events(view: &View<'_>, chosen: &Chosen, asked: TickSpan) -> Result<Counted, QueryError> {
    let mut cells = ItemCells::new(view, chosen);
    let mut out = Counted::default();
    let mut fields: Vec<(String, String, Tally)> = Vec::new();
    let (mut lengths, mut intervals, mut left_out) = (Tally::default(), Tally::default(), false);
    let (worth, unit) = tick_worth(chosen);
    let mut starts: Option<(i64, i64)> = None;
    out.cut_at = events_within(view, chosen, asked, &mut |e| {
        out.count += 1;
        if let Some((_, last)) = starts {
            intervals.add(real(e.start.abs_diff(last)) * worth);
        }
        starts = Some((starts.map_or(e.start, |s| s.0), e.start));
        if e.end > e.start {
            lengths.add(real(e.end.abs_diff(e.start)) * worth);
        }
        cells.read(e);
        for (name, value, unit) in cells.iter() {
            let (CellValue::Int(_) | CellValue::Number(_), Some(x)) = (value, number(value)) else {
                continue;
            };
            if let Some(f) = fields.iter_mut().find(|f| f.0 == name) {
                f.2.add(x);
            } else if fields.len() < FIELDS_MAX {
                let mut tally = Tally::default();
                tally.add(x);
                fields.push((name.to_owned(), unit.to_owned(), tally));
            } else {
                left_out = true;
            }
        }
        ControlFlow::Continue(())
    })?;
    let times = [(LENGTH, &lengths), (INTERVAL, &intervals)].into_iter().filter(|(_, t)| t.moments.count > 0);
    out.fields = times.map(|(name, t)| t.row(name.to_owned(), unit.to_owned())).collect();
    out.fields.extend(fields.iter().map(|(name, unit, t)| t.row(text::name(name), text::name(unit))));
    out.rate = starts
        .filter(|(first, last)| last > first && chosen.clock.is_some())
        .map(|(first, last)| real(out.count - 1) / (real(last.abs_diff(first)) * worth));
    if left_out {
        out.trouble.push(format!("Only the first {FIELDS_MAX} number fields are counted."));
    }
    Ok(out)
}

fn of_series(view: &View<'_>, chosen: &Chosen, asked: TickSpan) -> Result<Counted, QueryError> {
    let (_, channels, parts) = element(chosen)?;
    let width = channels.saturating_mul(parts).max(1);
    let (names, unit) = value_names(chosen)?;
    let mut tallies = vec![Tally::default(); names.len()];
    let mut out = Counted::default();
    out.cut_at = samples(view, chosen, (asked, view.budget().samples(width)), &mut |part, _, numbers| {
        for sample in numbers.chunks_exact(width) {
            for (tally, v) in tallies.iter_mut().zip(sample) {
                tally.add(part.value(*v));
            }
            out.count += 1;
        }
        ControlFlow::Continue(())
    })?;
    if width > tallies.len() {
        out.trouble
            .push(format!("Only the first {} of {width} values of a sample are counted.", tallies.len()));
    }
    out.fields = names.into_iter().zip(&tallies).map(|(name, t)| t.row(name, unit.clone())).collect();
    Ok(out)
}

/// The cells of a grid counted.
pub(crate) struct GridCells {
    pub count: u64,
    pub spread: Spread,
    /// What 1 as it is stored is worth in the unit
    pub worth: f64,
    pub unit: String,
    pub trouble: Vec<String>,
}

fn of_grid(view: &View<'_>, chosen: &Chosen) -> Result<Counted, QueryError> {
    let cells = grid_cells(view, chosen)?;
    Ok(Counted {
        count: cells.count,
        fields: vec![row("value".to_owned(), cells.unit, &cells.spread, cells.worth)],
        trouble: cells.trouble,
        ..Counted::default()
    })
}

/// The cells of the run a grid's definition is from.
pub(crate) fn grid_cells(view: &View<'_>, chosen: &Chosen) -> Result<GridCells, QueryError> {
    match view {
        View::Project(p) => {
            let reader = p.store.read_run(chosen.run)?;
            let mut out = count_grid(reader.chain_of(chosen.id), chosen, view.budget())?;
            if chosen.asked.is_none() && p.timeline.track(chosen.id)?.layers.len() > 1 {
                let run = p.runs.of(chosen.run).short;
                out.trouble
                    .push(format!("The track is shown from several runs; the cells counted are those of run {run}."));
            }
            Ok(out)
        }
        View::Tape(t) => count_grid(&t.chain, chosen, t.budget),
    }
}

fn count_grid<P: PieceSources + Sync>(chain: &ChainReader<P>, chosen: &Chosen, budget: &Budget) -> Result<GridCells, QueryError> {
    let refused = |e: CountError| match e {
        CountError::Store(e) => QueryError::from(e),
        other => QueryError::Nothing(text::line(&format!("the cells are not counted: {other}"))),
    };
    let what = What::Numbers(Lanes::These(0..1));
    let mut counter = Counter::new(chain, chosen.id, what, &eventfull_view::inspect::type_tree::no_resolve).map_err(refused)?;
    let mut trouble = Vec::new();
    let values = |c: &Counter| c.spreads().iter().map(Spread::count).sum::<u64>();
    loop {
        budget.go_on()?;
        let progress = counter.read_piece(chain, Open::Count).map_err(refused)?;
        if progress.is_whole() {
            break;
        }
        if values(&counter) >= budget.samples(1) {
            trouble.push(format!("Only the first {} of {} time steps are counted.", progress.passed, progress.held));
            break;
        }
    }
    Ok(GridCells {
        count: values(&counter),
        spread: counter.spreads().first().cloned().unwrap_or_default(),
        worth: counter.worth().to_f64(),
        unit: value_names(chosen)?.1,
        trouble,
    })
}
