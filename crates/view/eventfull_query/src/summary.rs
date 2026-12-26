//! What a project or tape is.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use eventfull_core::{ActorKind, RunId};
use eventfull_store::StoreError;
use eventfull_store::layout::files_dir;
use eventfull_view::inspect::made_from::Maker as ViewMaker;
use serde::Serialize;

use crate::source::{Project, Tape, View};
use crate::text;

/// The most files beside a project whose sizes are added up.
const FILES_COUNTED_MAX: usize = 100_000;
/// The most producers or people listed.
const LISTED_MAX: usize = 50;
/// The most sentences on what is wrong.
const TROUBLE_MAX: usize = 20;

/// The answer to the question `summary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SummaryAnswer {
    /// `project` or `tape`.
    pub kind: &'static str,
    /// Its file; none for a project in memory.
    pub path: Option<String>,
    /// The project's id in hex; none for a tape.
    pub id: Option<String>,
    /// The wire version of eventfull's types it was written in, the newest of its tracks; none where no track says so.
    pub format: Option<String>,
    /// Bytes of its files; none for a project in memory.
    pub bytes: Option<u64>,
    /// How many files those are.
    pub files: u64,
    /// Its runs.
    pub runs: u64,
    /// The runs being written.
    pub writing: u64,
    /// The tracks shown.
    pub tracks: u64,
    /// The clocks its runs define.
    pub clocks: u64,
    /// The calls that made the project; none for a tape.
    pub entries: Option<u64>,
    /// The programs that wrote its runs, with their version: `spectrogram 0.3.0`.
    pub producers: Vec<String>,
    /// Who worked on it.
    pub people: Vec<Person>,
    /// What is wrong with it, a sentence each.
    pub trouble: Vec<String>,
}

/// Someone or something that worked on a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Person {
    /// The name.
    pub name: String,
    /// `person`, `agent` or `tool`.
    pub kind: &'static str,
}

pub(crate) fn answer(view: &View<'_>) -> SummaryAnswer {
    match view {
        View::Project(p) => of_project(p),
        View::Tape(t) => of_tape(t),
    }
}

fn of_project(p: &Project<'_>) -> SummaryAnswer {
    let project = p.store.project();
    let state = project.state();
    let mut producers = BTreeSet::new();
    let mut trouble: Vec<String> = Vec::new();
    let mut format = None;
    for run in state.runs.keys() {
        if let Ok(record) = p.store.run_record(*run) {
            producers.insert(producer(*run, &record));
        }
        if let Ok(described) = p.store.described(*run) {
            format = format.max(newest_wire(&described));
        }
    }
    for hole in project.holes().iter().take(TROUBLE_MAX) {
        trouble.push(format!("run {} does not read: {}", p.runs.of(hole.run).short, text::line(&hole.why.to_string())));
    }
    let lost = project.lost();
    if !lost.damage.is_empty() || !lost.missing.is_empty() || !lost.refused.is_empty() {
        let parts = [
            (lost.damage.len(), "damaged blocks"),
            (lost.missing.len(), "stretches of calls missing"),
            (lost.refused.len(), "calls not applied"),
        ];
        let parts: Vec<String> = parts.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}")).collect();
        trouble.push(format!("some of the project's calls are lost: {}; ask \"check\"", parts.join(", ")));
    }
    if lost.kept_clocks > 0 {
        let max = eventfull_core::KEPT_CLOCKS_MAX;
        trouble.push(format!("{} clocks kept for marks are not read: a run has more than {max}", lost.kept_clocks));
    }
    if lost.slots > 0 {
        trouble.push(format!("{} parts of the project's state do not read and are left out; ask \"check\"", lost.slots));
    }
    trouble.truncate(TROUBLE_MAX);
    let path = p.store.path();
    let (bytes, files) = path.map_or((None, 0), |path| {
        let (bytes, files) = size_on_disk(path);
        (Some(bytes), files)
    });
    SummaryAnswer {
        kind: "project",
        path: path.map(shown),
        id: Some(text::hex(&project.id().0, usize::MAX)),
        format: format.map(|(line, revision)| format!("w{line}.{revision}")),
        bytes,
        files,
        runs: state.runs.len() as u64,
        writing: state.runs.keys().filter(|r| p.is_live(**r)).count() as u64,
        tracks: p.tracks.facts().count() as u64,
        clocks: p.clocks().iter().count() as u64,
        entries: Some(project.version()),
        producers: producers.into_iter().take(LISTED_MAX).collect(),
        people: people(&state.actors),
        trouble,
    }
}

fn of_tape(t: &Tape<'_>) -> SummaryAnswer {
    let size = std::fs::metadata(t.path).map(|m| m.len()).ok();
    let mut trouble: Vec<String> = t.chain.damage().into_iter().take(TROUBLE_MAX).map(|d| StoreError::Damaged(d).to_string()).collect();
    if t.described.run.is_none() {
        trouble.push("it holds no record of its run: the project file does".to_owned());
    }
    SummaryAnswer {
        kind: "tape",
        path: Some(shown(t.path)),
        id: None,
        format: newest_wire(&t.described).map(|(line, revision)| format!("w{line}.{revision}")),
        bytes: size,
        files: 1,
        runs: 1,
        writing: 0,
        tracks: t.described.tracks.len() as u64,
        clocks: t.described.clocks.len() as u64,
        entries: None,
        producers: t.described.run.iter().map(|r| producer(t.run, r)).collect(),
        people: Vec::new(),
        trouble,
    }
}

fn shown(path: &Path) -> String {
    text::line(&path.display().to_string())
}

/// The program that wrote `run`, with its version.
fn producer(run: RunId, record: &eventfull_core::RunRecordOwned) -> String {
    let maker = ViewMaker::of(run, record);
    format!("{} {}", text::name(&maker.name), maker.version)
}

fn people(actors: &BTreeMap<eventfull_core::ActorId, eventfull_core::ActorDefOwned>) -> Vec<Person> {
    let of = |a: &eventfull_core::ActorDefOwned| Person {
        name: text::name(&a.name),
        kind: match a.kind {
            ActorKind::Person => "person",
            ActorKind::Agent => "agent",
            _ => "tool",
        },
    };
    actors.values().take(LISTED_MAX).map(of).collect()
}

/// The newest wire version of eventfull's own types the tracks of a run name.
fn newest_wire(described: &eventfull_store::Described) -> Option<(u32, u32)> {
    let own = eventfull_core::crate_version().crate_id;
    let of = |def: &ww_tape::TrackDefOwned| match &def.items {
        ww_tape::ItemsOwned::ShrinkWrap(t) if t.krate.crate_id == own => t.wire.map(|w| (w.line.into(), w.revision.into())),
        _ => None,
    };
    described.tracks.values().filter_map(of).max()
}

/// Bytes of the project file at `path` and of those in its folder, and how many files they are.
fn size_on_disk(path: &Path) -> (u64, u64) {
    let own = std::fs::metadata(path).map_or(0, |m| m.len());
    let beside = std::fs::read_dir(files_dir(path)).into_iter().flatten().take(FILES_COUNTED_MAX);
    let sizes = beside.filter_map(|e| e.ok()?.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len());
    sizes.fold((own, 1), |(bytes, files), n| (bytes + n, files + 1))
}
