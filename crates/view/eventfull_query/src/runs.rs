//! The runs of a project, and the tables and grids whose cells they have (DATA-2).

use std::collections::BTreeMap;

use eventfull_core::{PathContentOwned, PathRoot, PathValueOwned, RunId, StoreNote, TrackId};
use eventfull_dataset::stored::{DatasetOwned, StoredKindOwned};
use eventfull_view::inspect::made_from::Settings;
use exact_units::{Count, units};
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::made_from::{Maker, SettingsText, settings};
use crate::names::{RunName, TrackName};
use crate::page::{Rows, page};
use crate::source::{Project, View};
use crate::text;

/// The most tracks of a run listed.
const TRACKS_MAX: usize = 1000;
/// The most notes and inputs of a run listed.
const NOTES_MAX: usize = 200;
/// The most columns of a run's tables listed.
const COLUMNS_LISTED_MAX: usize = 1000;
/// The most paths under `data/` one question looks at.
const DATA_PATHS_MAX: usize = 10_000;
/// How many of their names are asked for at a time.
const PATHS_PAGE: Count<units::Item, u32> = Count::new(500);
/// The most tables and grids listed that no run of the project has the cells of.
const LOOSE_MAX: usize = 100;

/// Which runs to list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunsArgs {
    /// The most rows.
    pub limit: Option<u32>,
    /// Where to go on.
    pub cursor: Option<String>,
}

/// Which run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunArgs {
    /// The run, or the path of a table or a grid whose cells it has: `data/bench/gain`.
    pub run: String,
}

/// The answer to the question `runs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunsAnswer {
    /// The runs, the oldest first.
    pub runs: Rows<RunRow>,
    /// Tables and grids that no run of the project has the cells of, each with what is wrong.
    pub loose: Vec<DataRow>,
    /// How many more of them there are.
    pub loose_left: u64,
    /// Whether the project has more paths under `data/` than were looked at: a run may have a table not named here.
    pub data_cut: bool,
}

/// What a path under `data/` describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DataKind {
    /// Rows and columns.
    Table,
    /// Cells along axes.
    Grid,
    /// Its description does not read.
    Unread,
}

/// A table or a grid in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DataRow {
    /// Its path.
    pub path: String,
    /// What it is.
    pub kind: DataKind,
    /// The rows of a table that its run holds; none where that is not known, and for a grid.
    pub rows: Option<u64>,
    /// The columns of a table, the quantities of a grid.
    pub columns: u64,
    /// What is wrong with it, in a sentence.
    pub trouble: Option<String>,
}

/// A column of a table, or a quantity of a grid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ColumnRow {
    /// The path of its table or grid.
    pub path: String,
    /// Its name.
    pub name: String,
    /// Its unit; empty for none.
    pub unit: String,
    /// The track with its cells.
    pub track: TrackName,
}

/// Where a run is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunState {
    /// It is being written by the program asked.
    Writing,
    /// It has no close: another program writes it, or its writer is gone.
    Open,
    /// It was closed.
    Closed,
    /// Its producer gave it up.
    Aborted,
    /// Its writer was gone and an open closed it.
    Recovered,
    /// Its data was removed.
    Removed,
    /// Only its own file says so, and that does not: a single tape.
    Unknown,
}

/// A run in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunRow {
    /// The run.
    pub run: RunName,
    /// The program that wrote it; none where its record does not read.
    pub maker: Option<Maker>,
    /// Where it is in its life.
    pub state: RunState,
    /// Whether it was hidden: no track shows it.
    pub hidden: bool,
    /// How many tracks it holds.
    pub tracks: u64,
    /// How many of them had their data pruned.
    pub pruned: u64,
    /// How many notes the store keeps with it.
    pub notes: u64,
    /// The tables and grids whose cells it has.
    pub data: Vec<DataRow>,
}

/// The answer to the question `run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunAnswer {
    /// The run as a list shows it.
    pub run: RunRow,
    /// Why it was aborted, as its producer said.
    pub abort: Option<String>,
    /// The tracks it defines.
    pub tracks: Vec<TrackName>,
    /// The runs it read; ask `made-from` for the tracks and whether they changed.
    pub inputs: Vec<RunName>,
    /// What its program was set to.
    pub settings: SettingsText,
    /// The notes the store keeps with it, a sentence each.
    pub notes: Vec<String>,
    /// The columns of the tables and the quantities of the grids whose cells it has.
    pub columns: Vec<ColumnRow>,
    /// Columns not listed.
    pub columns_left: u64,
}

/// A description at a path, with what is kept of it for a list: a file's own numbers, not checked yet.
struct Described {
    path: String,
    kind: DataKind,
    /// The rows it says it has
    said: Option<u64>,
    columns: u64,
    /// A track with a cell in every row: the first column of numbers
    full: Option<TrackId>,
    trouble: Option<String>,
}

/// The descriptions under `data/`, by the run that has the cells: read once for a question. One that does not read
/// stops no other.
#[derive(Default)]
pub(crate) struct Datasets {
    by_run: BTreeMap<RunId, Vec<Described>>,
    /// Those of no run of the project
    loose: Vec<Described>,
    /// How many of them are past [LOOSE_MAX]
    loose_left: u64,
    /// How many are in `by_run`, at most [DATA_PATHS_MAX]
    kept: usize,
    /// There are more paths than [DATA_PATHS_MAX]
    cut: bool,
}

impl Datasets {
    /// Those of `view`; of run `only` alone where one is given. A tape has none.
    pub(crate) fn read(view: &View<'_>, only: Option<RunId>) -> Self {
        let mut out = Self::default();
        let View::Project(p) = view else { return out };
        let state = p.store.project().state();
        let mut after: Option<String> = None;
        let mut seen = 0;
        loop {
            let page = p.store.paths_below(PathRoot::Data.name(), after.as_deref(), PATHS_PAGE);
            for path in &page.paths {
                if seen == DATA_PATHS_MAX {
                    out.cut = true;
                    return out;
                }
                seen += 1;
                // removed since the page was read
                let Some(value) = p.store.path_value(path) else { continue };
                out.take(path, &value, |run| only.is_none_or(|o| o == run), |run| state.runs.contains_key(&run));
            }
            match page.paths.last() {
                Some(last) if page.more => after = Some(last.clone()),
                _ => return out,
            }
        }
    }

    /// Keeps what `value` at `path` describes for each run it is of that `wanted` takes, or as loose where the project
    /// `has` none of them.
    fn take(&mut self, path: &str, value: &PathValueOwned, wanted: impl Fn(RunId) -> bool, has: impl Fn(RunId) -> bool) {
        let read = dataset(value);
        let runs: Vec<RunId> = match &read {
            Ok(d) => d.run().map_or_else(|| value.runs.clone(), |run| vec![run]),
            Err(_) => value.runs.clone(),
        };
        let mut known = false;
        for run in runs.into_iter().filter(|r| has(*r)) {
            known = true;
            if !wanted(run) {
                continue;
            }
            if self.kept == DATA_PATHS_MAX {
                // a path that does not read is listed under each run it names, which may be very many
                self.cut = true;
            } else {
                self.kept += 1;
                self.by_run.entry(run).or_default().push(Described::of(path, &read));
            }
        }
        if !known && self.loose.len() == LOOSE_MAX {
            self.loose_left += 1;
        } else if !known {
            let mut d = Described::of(path, &read);
            d.trouble.get_or_insert_with(|| "the project has no run with its cells".to_owned());
            self.loose.push(d);
        }
    }

    /// The paths of the tables and grids of `run` of which `track` is a column.
    pub(crate) fn paths_with(&self, project: &Project<'_>, run: RunId, track: TrackId) -> Vec<String> {
        let has = |path: &str| {
            let read = project.store.path_value(path).and_then(|v| dataset(&v).ok());
            read.is_some_and(|d| columns(&d).any(|(_, _, t)| t == track))
        };
        let of_run = self.by_run.get(&run).into_iter().flatten();
        of_run.filter(|d| has(&d.path)).map(|d| text::line(&d.path)).collect()
    }
}

impl Described {
    fn of(path: &str, read: &Result<DatasetOwned, String>) -> Self {
        let mut out = Self {
            path: path.to_owned(),
            kind: DataKind::Unread,
            said: None,
            columns: 0,
            full: None,
            trouble: None,
        };
        match read {
            Ok(DatasetOwned::Table(t)) => {
                out.kind = DataKind::Table;
                out.said = t.rows;
                out.columns = t.columns.len() as u64;
                // a missing cell of any other kind has no item
                out.full = t.columns.iter().find(|c| c.kind == StoredKindOwned::Number).map(|c| c.track);
            }
            Ok(DatasetOwned::Grid(g)) => {
                out.kind = DataKind::Grid;
                out.columns = g.quantities.len() as u64;
            }
            Ok(DatasetOwned::Unknown(_)) => out.trouble = Some("a newer version wrote it".to_owned()),
            Err(why) => out.trouble = Some(text::line(why)),
        }
        out
    }

    /// It in a list, its rows as `run` holds them.
    fn row(&self, project: &Project<'_>, run: RunId) -> DataRow {
        let held = self.full.map(|track| project.holds(run, track).map(|h| h.items));
        let (rows, wrong) = match (self.said, held) {
            (Some(said), Some(Some(held))) if held < said => {
                (Some(held), Some(format!("its description says {said} rows, its run holds {held}")))
            }
            (said, Some(None)) => (said, Some("the cells of its first column of numbers do not read".to_owned())),
            (Some(said), _) => (Some(said), None),
            (None, held) => (held.flatten(), None),
        };
        DataRow { rows, trouble: self.trouble.clone().or(wrong), ..self.unread() }
    }

    /// It in a list, nothing of its run looked at.
    fn unread(&self) -> DataRow {
        DataRow {
            path: text::line(&self.path),
            kind: self.kind,
            rows: None,
            columns: self.columns,
            trouble: self.trouble.clone(),
        }
    }
}

/// What `value` describes, or why it does not read.
fn dataset(value: &PathValueOwned) -> Result<DatasetOwned, String> {
    match &value.content {
        PathContentOwned::Typed(item) => DatasetOwned::from_item(item).map_err(|e| e.to_string()),
        PathContentOwned::Blob(_) => Err("a file lies at its path, not the description of a table".to_owned()),
        PathContentOwned::Unknown(_) => Err("a newer version wrote it".to_owned()),
    }
}

/// The columns of a table or the quantities of a grid: name, unit and track.
fn columns(data: &DatasetOwned) -> impl Iterator<Item = (&str, &str, TrackId)> {
    let (table, grid) = match data {
        DatasetOwned::Table(t) => (t.columns.as_slice(), <&[_]>::default()),
        DatasetOwned::Grid(g) => (<&[_]>::default(), g.quantities.as_slice()),
        DatasetOwned::Unknown(_) => (<&[_]>::default(), <&[_]>::default()),
    };
    let table = table.iter().map(|c| (c.name.as_str(), c.unit.as_str(), c.track));
    table.chain(grid.iter().map(|q| (q.name.as_str(), q.unit.as_str(), q.track)))
}

/// The run typed as `typed`: by its id, or by the path of a table or a grid whose cells it has.
fn find(view: &View<'_>, typed: &str) -> Result<RunId, QueryError> {
    let path = typed.trim();
    let value = match view {
        View::Project(p) if PathRoot::of(path) == Ok(PathRoot::Data) => p.store.path_value(path),
        View::Project(_) | View::Tape(_) => None,
    };
    let Some(value) = value else { return view.runs().find(typed) };
    let unread = |why: &str| QueryError::Nothing(format!("{} does not read: {}", text::name(path), text::line(why)));
    let data = dataset(&value).map_err(|why| unread(&why))?;
    data.run().ok_or_else(|| unread("a newer version wrote it"))
}

/// `run` as a list shows it, with those of `datasets` it has the cells of.
fn row(view: &View<'_>, run: RunId, datasets: &Datasets) -> RunRow {
    let described = view.described(run).ok();
    let (state, hidden, tracks, pruned) = match view {
        View::Tape(t) => (RunState::Unknown, false, t.described.tracks.len(), 0),
        View::Project(p) => p.store.project().state().runs.get(&run).map_or((RunState::Unknown, false, 0, 0), |r| {
            let state = match r {
                _ if r.removed => RunState::Removed,
                _ if p.is_live(run) => RunState::Writing,
                _ if r.recovered => RunState::Recovered,
                _ if r.aborted => RunState::Aborted,
                _ if r.is_closed() => RunState::Closed,
                _ => RunState::Open,
            };
            (state, r.hidden, r.tracks.len(), r.pruned.len())
        }),
    };
    RunRow {
        run: view.runs().of(run),
        maker: view.record(run).ok().map(|r| Maker::of(run, &r)),
        state,
        hidden,
        tracks: tracks as u64,
        pruned: pruned as u64,
        notes: described.map_or(0, |d| d.notes.len() as u64),
        data: match view {
            View::Project(p) => datasets.by_run.get(&run).into_iter().flatten().map(|d| d.row(p, run)).collect(),
            View::Tape(_) => Vec::new(),
        },
    }
}

pub(crate) fn list(view: &View<'_>, args: &RunsArgs) -> Result<RunsAnswer, QueryError> {
    let mut all: Vec<RunId> = match view {
        View::Project(p) => p.store.project().state().runs.keys().copied().collect(),
        View::Tape(t) => vec![t.run],
    };
    if let View::Project(p) = view {
        let state = p.store.project().state();
        all.sort_by_key(|r| state.runs.get(r).map_or(0, |s| s.began));
    }
    let datasets = Datasets::read(view, None);
    let runs = page(&all, (args.limit, args.cursor.as_deref()), |r| Ok(row(view, *r, &datasets)))?;
    Ok(RunsAnswer {
        runs,
        loose: datasets.loose.iter().map(Described::unread).collect(),
        loose_left: datasets.loose_left,
        data_cut: datasets.cut,
    })
}

pub(crate) fn one(view: &View<'_>, args: &RunArgs) -> Result<RunAnswer, QueryError> {
    let run = find(view, &args.run)?;
    let record = view.record(run)?;
    let described = view.described(run)?;
    let tracks = match view {
        View::Project(p) => p
            .tracks_of(run)?
            .into_iter()
            .take(TRACKS_MAX)
            .map(|(id, name)| crate::names::track_name(id, &name))
            .collect(),
        View::Tape(t) => vec![t.chosen(None)?.name],
    };
    let abort = match view {
        View::Project(p) => p.store.project().state().runs.get(&run).and_then(|r| r.abort.clone()),
        View::Tape(_) => None,
    };
    let datasets = Datasets::read(view, Some(run));
    let (columns, columns_left) = match view {
        View::Project(p) => columns_of(p, run, &datasets),
        View::Tape(_) => (Vec::new(), 0),
    };
    Ok(RunAnswer {
        run: row(view, run, &datasets),
        abort: abort.map(|a| text::line(&a)),
        tracks,
        inputs: record.inputs.iter().take(NOTES_MAX).map(|i| view.runs().of(i.run)).collect(),
        settings: settings(&Settings::read(&record, &described, view.decoders())),
        notes: described.notes.iter().take(NOTES_MAX).map(|n| note(view, n)).collect(),
        columns,
        columns_left,
    })
}

/// The first [COLUMNS_LISTED_MAX] columns of the tables and grids of `run`, and how many more there are.
fn columns_of(p: &Project<'_>, run: RunId, datasets: &Datasets) -> (Vec<ColumnRow>, u64) {
    let (mut out, mut left) = (Vec::new(), 0);
    let names: BTreeMap<TrackId, String> = p.tracks_of(run).unwrap_or_default().into_iter().collect();
    for d in datasets.by_run.get(&run).into_iter().flatten() {
        let Some(Ok(data)) = p.store.path_value(&d.path).map(|v| dataset(&v)) else {
            continue;
        };
        for (name, unit, track) in columns(&data) {
            if out.len() == COLUMNS_LISTED_MAX {
                left += 1;
                continue;
            }
            out.push(ColumnRow {
                path: text::line(&d.path),
                name: text::name(name),
                unit: text::name(unit),
                track: crate::names::track_name(track, names.get(&track).map_or("", String::as_str)),
            });
        }
    }
    (out, left)
}

fn note(view: &View<'_>, note: &StoreNote) -> String {
    let track = |t| match view {
        View::Project(p) => p.name(t).name,
        View::Tape(_) => crate::names::track_id(t),
    };
    let run = |r| view.runs().of(r).short;
    match note {
        StoreNote::FloatSeries { track: t } => format!("{} holds floats", track(*t)),
        StoreNote::Backfill { of } => format!("a backfill run of run {}: it holds late items", run(*of)),
        StoreNote::Straightened { of } => format!("run {} and its backfill runs, put in order", run(*of)),
        StoreNote::OriginMap { map, of } => format!("{} tells where the items of {} came from", track(*map), track(*of)),
        StoreNote::OriginBySource { map, of } => format!("{} tells what the items of a source became in {}", track(*map), track(*of)),
        StoreNote::ReadUpTo { run: r, track: t, items } => format!("it read {} of run {} up to item {items}", track(*t), run(*r)),
        StoreNote::FeedNumbers { map, of } => format!("{} tells which numbers the items of {} had in their feed", track(*map), track(*of)),
        StoreNote::ByModule => "made by a module: its clock maps count for its own clocks only".to_owned(),
        StoreNote::Unknown(_) => "a note of a newer eventfull".to_owned(),
    }
}
