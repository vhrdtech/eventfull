//! The tracks of a source, listed and one in full.

use eventfull_store::ClockNames;
use eventfull_store::describe::track_def_id;
use eventfull_time::{Clock, Period, Tick, TickSpan};
use eventfull_view::amount::sample_rate;
use eventfull_view::inspect::words;
use eventfull_view::lanes::ROWS_NOT_TIME;
use serde::{Deserialize, Serialize};
use ww_tape::{TrackDefOwned, TrackKindOwned};

use crate::clocks::{ClockRow, row as clock_row};
use crate::error::QueryError;
use crate::names::{RunName, TrackName};
use crate::page::{Rows, page};
use crate::range::Span;
use crate::runs::Datasets;
use crate::source::{Chosen, Holds, Makers, Project, View, holds};
use crate::text;
use crate::times::Times;

/// The most runs of one track looked into for its figures.
const RUNS_READ_MAX: usize = 100;

/// Which tracks to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TracksArgs {
    /// Only tracks with this in their name.
    pub name: Option<String>,
    /// Only tracks of this run.
    pub run: Option<String>,
    /// The most rows.
    pub limit: Option<u32>,
    /// Where to go on.
    pub cursor: Option<String>,
}

/// Which track.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrackArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
}

/// The answer to the question `tracks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TracksAnswer {
    /// The tracks.
    pub tracks: Rows<TrackRow>,
}

/// A track in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrackRow {
    /// The track.
    pub track: TrackName,
    /// What it is: `events`, `series`, `packets`.
    pub kind: &'static str,
    /// The type of its items.
    pub item: String,
    /// The unit of its numbers; empty for none.
    pub unit: String,
    /// Its sample rate; empty for a track without one.
    pub rate: String,
    /// The name of the clock its times are told on.
    pub clock: String,
    /// Items, samples or time steps its runs hold; none where a run does not read, or there are too many runs.
    pub count: Option<u64>,
    /// Where its data is, from the first item to the last.
    pub span: Option<Span>,
    /// How many runs it is shown from.
    pub runs: u64,
    /// Whether one of them is being written.
    pub writing: bool,
    /// What its ticks are where they are no times ([ROWS_NOT_TIME]): it has no lane, and a range of it is one of rows.
    pub note: Option<&'static str>,
}

/// The answer to the question `track`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrackAnswer {
    /// The track as a list shows it.
    pub track: TrackRow,
    /// Its label as its producer gave it.
    pub label: String,
    /// Its facts in one line, as the inspector shows them.
    pub facts: String,
    /// What tells it from others of the same key: names and values.
    pub dimensions: Vec<(String, String)>,
    /// What it points into: a relation's name and the track.
    pub relations: Vec<(String, Option<TrackName>)>,
    /// Where it came from, as its producer said.
    pub origin: Vec<(String, String)>,
    /// Its axes beside time, with the number of cells along each.
    pub axes: Vec<(String, u64)>,
    /// The clock it counts.
    pub clock: Option<ClockRow>,
    /// What each run holds of it, the newest first.
    pub runs: Vec<RunFigures>,
    /// Runs not listed.
    pub runs_left: u64,
    /// Whether an input of the runs it shows changed since; none where only the project tells.
    pub stale: Option<bool>,
    /// The paths of the tables and grids it is a column of.
    pub data: Vec<String>,
}

/// What a run holds of a track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunFigures {
    /// The run.
    pub run: RunName,
    /// The program that wrote it.
    pub maker: String,
    /// Items, samples or time steps; none where it does not read.
    pub count: Option<u64>,
    /// From the first item to the last.
    pub span: Option<Span>,
    /// Whether it is being written.
    pub writing: bool,
}

fn span_of(ticks: Option<(i64, i64)>) -> Option<TickSpan> {
    // one past the last item's start: a span's end is not in it
    ticks.and_then(|(first, last)| TickSpan::new(Tick(first), Tick(last.saturating_add(1))))
}

/// The runs `chosen` is made of, the newest first, and how many there are.
fn runs_of(project: &Project<'_>, chosen: &Chosen) -> Vec<eventfull_core::RunId> {
    if let Some(run) = chosen.asked {
        return vec![run];
    }
    let mut runs = Vec::new();
    for layer in project.store.layers(chosen.id).iter().rev() {
        if !runs.contains(&layer.run) {
            runs.push(layer.run);
        }
    }
    if runs.is_empty() {
        runs.push(chosen.run);
    }
    runs
}

fn project_row(view: &View<'_>, project: &Project<'_>, chosen: &Chosen) -> TrackRow {
    let runs = runs_of(project, chosen);
    let writing = runs.iter().any(|r| project.is_live(*r));
    let held: Option<Vec<Holds>> = if runs.len() > RUNS_READ_MAX {
        None
    } else {
        runs.iter().map(|r| project.holds(*r, chosen.id)).collect()
    };
    let count = held.as_ref().map(|h| h.iter().map(|h| h.items).sum());
    // a layer knows where it reaches on the track's clock, a run only on its own
    let span = if chosen.asked.is_some() {
        held.and_then(|h| span_of(h.first()?.ticks))
    } else {
        let track = project.timeline.track(chosen.id).ok();
        track.and_then(|t| t.layers.iter().filter_map(|l| l.reach).reduce(TickSpan::hull))
    };
    row(view, chosen, (count, span), (runs.len() as u64, writing))
}

fn row(view: &View<'_>, chosen: &Chosen, (count, span): (Option<u64>, Option<TickSpan>), (runs, writing): (u64, bool)) -> TrackRow {
    let times = Times::of(view, chosen.run, chosen.clock.clone());
    TrackRow {
        kind: words::kind_name(&chosen.def),
        item: text::name(&words::item_type_name(&chosen.def)),
        unit: unit(&chosen.def),
        rate: rate(&chosen.def, chosen.clock.as_ref()),
        clock: times.name(),
        count,
        span: span.map(|s| times.span(s)),
        runs,
        writing,
        note: counts_rows(chosen).then_some(ROWS_NOT_TIME),
        track: chosen.name.clone(),
    }
}

/// Whether the ticks of `chosen` are places in an order and no times.
fn counts_rows(chosen: &Chosen) -> bool {
    chosen.clock.as_ref().is_some_and(|c| !c.counts_time())
}

fn unit(def: &TrackDefOwned) -> String {
    match &def.items {
        ww_tape::ItemsOwned::Numbers { unit: Some(unit), .. } => text::name(&words::unit_symbol(unit)),
        _ => String::new(),
    }
}

fn rate(def: &TrackDefOwned, clock: Option<&Clock>) -> String {
    match (&def.kind, clock) {
        (TrackKindOwned::Series(g), Some(clock)) => sample_rate(clock, Period::new(g.period)).unwrap_or_default(),
        _ => String::new(),
    }
}

fn tape_row(view: &View<'_>, tape: &crate::source::Tape<'_>, chosen: &Chosen) -> TrackRow {
    let held = holds(&tape.chain, chosen.id, &chosen.def);
    row(view, chosen, (held.map(|h| h.items), held.and_then(|h| span_of(h.ticks))), (1, false))
}

pub(crate) fn list(view: &View<'_>, args: &TracksArgs) -> Result<TracksAnswer, QueryError> {
    let at = (args.limit, args.cursor.as_deref());
    let run = args.run.as_deref().map(|r| view.runs().find(r)).transpose()?;
    let wanted = args.name.as_deref().unwrap_or_default().to_lowercase();
    let tracks = match view {
        View::Project(p) => {
            let mut all = match run {
                Some(run) => p.tracks_of(run)?,
                None => p.tracks.facts().map(|f| (f.id, f.display.clone())).collect(),
            };
            all.retain(|(_, name)| name.to_lowercase().contains(&wanted));
            page(&all, at, |(id, _)| Ok(project_row(view, p, &p.chosen(*id, run)?)))?
        }
        View::Tape(t) => {
            let chosen = t.chosen(run)?;
            let all: Vec<Chosen> = Some(chosen).filter(|c| c.name.name.to_lowercase().contains(&wanted)).into_iter().collect();
            page(&all, at, |c| Ok(tape_row(view, t, c)))?
        }
    };
    Ok(TracksAnswer { tracks })
}

pub(crate) fn one(view: &View<'_>, args: &TrackArgs) -> Result<TrackAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let def = &chosen.def;
    let pairs = |all: &[(String, String)]| all.iter().map(|(n, v)| (text::name(n), text::line(v))).collect();
    let axes = match &def.kind {
        TrackKindOwned::Series(g) => g.axes.iter().map(|a| (text::name(&a.name), u64::from(a.extent.0))).collect(),
        _ => Vec::new(),
    };
    let mut out = TrackAnswer {
        track: match view {
            View::Project(p) => project_row(view, p, &chosen),
            View::Tape(t) => tape_row(view, t, &chosen),
        },
        label: text::name(&def.label),
        facts: text::line(&words::facts_line(def, chosen.clock.as_ref())),
        dimensions: Vec::new(),
        relations: Vec::new(),
        origin: Vec::new(),
        axes,
        clock: None,
        runs: Vec::new(),
        runs_left: 0,
        stale: None,
        data: Vec::new(),
    };
    match view {
        View::Tape(_) => out.clock = chosen.clock.as_ref().map(|c| clock_row(c, &ClockNames::default(), None)),
        View::Project(p) => {
            if let Some(facts) = p.facts(chosen.id) {
                out.dimensions = pairs(&facts.dimensions);
                out.origin = pairs(&facts.origin);
                out.relations = facts.relations.iter().map(|r| (text::name(&r.name), r.target.map(|t| p.name(t)))).collect();
            }
            if counts_rows(&chosen) {
                out.data = Datasets::read(view, Some(chosen.run)).paths_with(p, chosen.run, chosen.id);
            }
            let clocks = p.clocks();
            let maps = |c: &Clock| eventfull_view::inspect::time::Maps::read(p.tracks.clock_graph(), (&clocks, Some(chosen.run)), c, None);
            out.clock = chosen.clock.as_ref().map(|c| clock_row(c, clocks.names(), Some(maps(c))));
            let runs = runs_of(p, &chosen);
            out.runs_left = runs.len().saturating_sub(RUNS_READ_MAX) as u64;
            let mut makers = Makers::default();
            for run in runs.into_iter().take(RUNS_READ_MAX) {
                let held = p.holds(run, chosen.id);
                // a run counts on its own clock, which another run's need not be
                let own = p.store.described(run).ok().and_then(|d| {
                    let def = d.tracks.values().find(|t| track_def_id(t) == chosen.id)?;
                    let own = d.clocks.get(&def.clock.get())?;
                    Some(own.clone().with_key(clocks.names().name(run, own.key())))
                });
                out.runs.push(RunFigures {
                    run: p.runs.of(run),
                    maker: makers.of(p, run),
                    count: held.map(|h| h.items),
                    span: held.and_then(|h| span_of(h.ticks)).map(|s| Times::of(view, run, own).span(s)),
                    writing: p.is_live(run),
                });
            }
            if chosen.asked.is_none() && p.facts(chosen.id).is_some() {
                out.stale = Some(!p.timeline.stale(chosen.id)?.is_empty());
            }
        }
    }
    Ok(out)
}
