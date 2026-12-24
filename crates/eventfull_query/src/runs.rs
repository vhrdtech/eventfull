//! The runs of a project.

use eventfull_core::{RunId, StoreNote};
use eventfull_view::inspect::made_from::Settings;
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::made_from::{Maker, SettingsText, settings};
use crate::names::{RunName, TrackName};
use crate::page::{Rows, page};
use crate::source::View;
use crate::text;

/// The most tracks of a run listed.
const TRACKS_MAX: usize = 1000;
/// The most notes and inputs of a run listed.
const NOTES_MAX: usize = 200;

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
    /// The run.
    pub run: String,
}

/// The answer to the question `runs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunsAnswer {
    /// The runs, the oldest first.
    pub runs: Rows<RunRow>,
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
}

/// `run` as a list shows it.
fn row(view: &View<'_>, run: RunId) -> RunRow {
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
    let runs = page(&all, (args.limit, args.cursor.as_deref()), |r| Ok(row(view, *r)))?;
    Ok(RunsAnswer { runs })
}

pub(crate) fn one(view: &View<'_>, args: &RunArgs) -> Result<RunAnswer, QueryError> {
    let run = view.runs().find(&args.run)?;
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
    Ok(RunAnswer {
        run: row(view, run),
        abort: abort.map(|a| text::line(&a)),
        tracks,
        inputs: record.inputs.iter().take(NOTES_MAX).map(|i| view.runs().of(i.run)).collect(),
        settings: settings(&Settings::read(&record, &described, view.decoders())),
        notes: described.notes.iter().take(NOTES_MAX).map(|n| note(view, n)).collect(),
    })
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
