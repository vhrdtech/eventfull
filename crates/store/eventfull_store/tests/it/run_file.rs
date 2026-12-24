//! A run in a project of its own ([RunFile]): created, then opened again to begin the next run, after a close, after
//! a writer killed with SIGKILL, and refused while another writer holds the project.

use std::io::Write;
use std::path::Path;

use eventfull_core::{EventsDef, RunId};
use eventfull_store::{
    CloseAs, Outlasts, ProjectFile, ProjectLayout, ProjectOptions, ReadMode, Refused, RunFile, RunOptions, RunReader, StoreError,
};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::procs::spawn_child;

const ROLE: &str = "EVENTFULL_TEST_RUN_FILE";
/// Items each run pushes.
const ITEMS: i64 = 20;

/// The run of `run_record(seed)` begun in the project at `path` by [RunFile::open], with a clock and one events track
/// holding [ITEMS] items.
fn open_and_push(path: &Path, seed: u64) -> Result<RunFile, StoreError> {
    let mut f = RunFile::open(path, ProjectOptions::deterministic(), &common::run_record(seed), RunOptions::deterministic())?;
    f.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut rx = f.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    for n in 0..ITEMS {
        rx.push(Tick(n), Tick(n), 0, &n.to_le_bytes()).expect("push");
    }
    drop(rx);
    Ok(f)
}

/// Tracks a small run adds in one step, as a log's writer adds its lanes.
const SMALL_TRACKS: u32 = 10;

/// The files of a small run outlast `outlasts`.
fn small_options(outlasts: Outlasts) -> RunOptions {
    RunOptions { outlasts, ..RunOptions::deterministic() }
}

/// Begin the run of `run_record(seed)` in the project at `path`, with [SMALL_TRACKS] tracks and one item on the first,
/// and close it: a program that runs for one log line. Its id and the bytes the project's file holds after it.
fn small_run(path: &Path, seed: u64, outlasts: Outlasts) -> Result<(RunId, u64), StoreError> {
    let mut f = RunFile::open(path, ProjectOptions::deterministic(), &common::run_record(seed), small_options(outlasts))?;
    f.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut tracks = f.add_events_tracks(&small_tracks()).expect("tracks");
    tracks[0].push(Tick(1), Tick(1), 0, b"one line").expect("push");
    drop(tracks);
    let id = f.id();
    f.close(CloseAs::Closed)?;
    Ok((id, std::fs::metadata(path).expect("the file").len()))
}

fn small_tracks() -> Vec<ww_tape::TrackDefOwned> {
    (1..=SMALL_TRACKS)
        .map(|n| common::track(n, 1, &format!("lane-{n}"), "a", EventsDef::INSTANTS))
        .collect()
}

/// The runs of the project at `path` and whether each is closed, and recovered.
fn runs(path: &Path) -> Vec<(RunId, bool, bool)> {
    let state = ProjectFile::read_state(path).expect("the state");
    state.runs.iter().map(|(id, r)| (*id, r.is_closed(), r.recovered)).collect()
}

/// The child: begins a run by [RunFile::open], places its entries, says `ready` and waits to be killed.
#[test]
#[ignore = "the child of run_file's kill test; does nothing when run alone"]
fn run_file_child() {
    let Some(path) = std::env::var_os(ROLE) else { return };
    let f = open_and_push(Path::new(&path), 1).expect("open");
    f.project().flush().expect("flush");
    writeln!(std::io::stdout().lock(), "ready").expect("stdout");
    let mut line = String::new();
    // until killed: the parent never writes
    std::io::stdin().read_line(&mut line).expect("stdin");
    panic!("the child is killed before its stdin ends");
}

#[test]
fn a_run_file_opens_a_closed_project_to_begin_the_next_run() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let first = open_and_push(&path, 1).expect("create when missing");
    let first_id = first.id();
    first.close(CloseAs::Closed).expect("close");
    let second = open_and_push(&path, 2).expect("open the project again");
    let second_id = second.id();
    second.close(CloseAs::Closed).expect("close again");
    let mut want = vec![(first_id, true, false), (second_id, true, false)];
    want.sort_unstable();
    assert_eq!(runs(&path), want, "both runs closed, none recovered");
}

#[test]
fn a_run_file_opens_a_project_whose_writer_was_killed() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let (mut child, _stdin, _lines) = spawn_child("run_file::run_file_child", (ROLE, &path));
    // SIGKILL: no core dump, no chance to close
    child.kill().expect("kill");
    child.wait().expect("reaped");
    let killed = runs(&path);
    assert_eq!(killed.len(), 1, "the killed writer's run: {killed:?}");
    assert!(!killed[0].1, "left open");
    let f = open_and_push(&path, 2).expect("open after the kill");
    let next = f.id();
    f.close(CloseAs::Closed).expect("close");
    let mut want = vec![(killed[0].0, true, true), (next, true, false)];
    want.sort_unstable();
    assert_eq!(runs(&path), want, "the killed run recovered and closed, the next one closed");
}

#[test]
fn a_run_file_is_refused_while_another_writer_holds_the_project() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let first = open_and_push(&path, 1).expect("create");
    let refused = open_and_push(&path, 2).err().expect("the first writer holds the project");
    let held = ProjectFile::open(&path, ProjectOptions::deterministic())
        .err()
        .expect("a project open is refused too");
    assert_eq!(format!("{refused:?}"), format!("{held:?}"), "refused as a project open is");
    first.close(CloseAs::Closed).expect("close");
    assert_eq!(runs(&path).len(), 1, "the refused open wrote nothing");
}

#[test]
fn a_run_file_creating_its_project_names_the_first_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("pieces");
    let project = ProjectOptions {
        layout: ProjectLayout::Pieces,
        label: Some("day-1".to_owned()),
        ..ProjectOptions::deterministic()
    };
    let f = RunFile::open(&path, project, &common::run_record(1), RunOptions::deterministic()).expect("create");
    let labels: Vec<Option<String>> = f.project().pieces().expect("the pieces").into_iter().map(|l| l.label).collect();
    assert_eq!(labels, vec![Some("day-1".to_owned())], "the first piece named with the label");
    f.close(CloseAs::Closed).expect("close");
}

/// A run costs its own bytes, not the project's: what the last of many small runs adds is what an early one adds.
#[test]
fn a_small_run_adds_the_same_bytes_after_many_runs() {
    const RUNS: usize = 150;
    // what one run of ten tracks and an item may add
    const ADDED_MAX: u64 = 20 << 10;
    for outlasts in [Outlasts::PowerFailure, Outlasts::Process] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        let sizes: Vec<u64> = (0..RUNS).map(|n| small_run(&path, n as u64, outlasts).expect("a run").1).collect();
        let added: Vec<u64> = sizes.windows(2).map(|w| w[1] - w[0]).collect();
        let mean = |of: &[u64]| of.iter().sum::<u64>() / of.len() as u64;
        // sixteen runs at a time: a close of all tracks since an earlier one is written once in a while
        let (early, late) = (mean(&added[8..24]), mean(&added[added.len() - 16..]));
        assert!(late <= early + early / 4, "{outlasts:?}: {early} bytes a run at first, {late} at the end");
        assert!(outlasts == Outlasts::PowerFailure || late <= ADDED_MAX, "{late} bytes for a small run");
        assert_eq!(runs(&path).len(), RUNS, "every run is there");
    }
}

/// The pages a power failure may lose are those written since the disk was last waited for, any of them: the runs
/// before stay readable, and an open to write goes on or refuses and changes nothing.
#[test]
fn a_power_failure_takes_only_the_newest_runs_of_a_project_that_outlasts_the_process() {
    const PAGE: usize = 4096;
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut kept = Vec::new();
    let mut safe = 0;
    for seed in 0..3 {
        let (id, len) = small_run(&path, seed, Outlasts::Process).expect("a run");
        kept.push(id);
        safe = usize::try_from(len).expect("a small file");
    }
    small_run(&path, 3, Outlasts::Process).expect("a run");
    let whole = std::fs::read(&path).expect("the file");
    let pages = (whole.len() - safe).div_ceil(PAGE);
    assert!((2..12).contains(&pages), "{pages} pages of the last run");
    let torn = root.path().join("torn.wwt");
    let (mut opened, mut refused) = (0, 0);
    for lost in 0..1_u32 << pages {
        let mut bytes = whole.clone();
        for page in (0..pages).filter(|p| lost & (1 << p) != 0) {
            let at = safe + page * PAGE;
            let end = (at + PAGE).min(bytes.len());
            bytes[at..end].fill(0);
        }
        // the length may be lost too, with the last pages
        for len in [bytes.len(), bytes.len() - PAGE] {
            std::fs::write(&torn, &bytes[..len]).expect("write");
            let state = ProjectFile::read_state(&torn).unwrap_or_else(|e| panic!("pages {lost:b} of {len} lost: {e:?}"));
            assert!(kept.iter().all(|id| state.runs[id].is_closed()), "pages {lost:b} of {len}: the runs before");
            RunReader::open(&torn, kept[2], ReadMode::Prefix).expect("a run before reads");
            match small_run(&torn, 9, Outlasts::Process) {
                Ok(_) => opened += 1,
                Err(e) => {
                    assert!(e.is_damaged_end(), "pages {lost:b} of {len}: {e:?}");
                    assert!(std::fs::read(&torn).expect("read") == bytes[..len], "a refused open changes nothing");
                    refused += 1;
                }
            }
        }
    }
    assert!(opened > 0 && refused > 0, "{opened} opened, {refused} refused");
}

#[test]
fn tracks_added_in_one_step_are_those_added_one_by_one() {
    let root = tempfile::tempdir().expect("scratch");
    let defs = small_tracks();
    let write = |name: &str, together: bool| {
        let path = root.path().join(name);
        let mut f = RunFile::create(
            &path,
            ProjectOptions::deterministic(),
            &common::run_record(1),
            small_options(Outlasts::PowerFailure),
        )
        .expect("create");
        f.add_clock(&common::clock(HOST, "host")).expect("clock");
        let mut tracks = if together {
            f.add_events_tracks(&defs).expect("tracks")
        } else {
            defs.iter().map(|d| f.add_events_track(d).expect("a track")).collect()
        };
        for (n, t) in tracks.iter_mut().enumerate() {
            t.push(Tick(1), Tick(1), 0, &n.to_le_bytes()).expect("push");
        }
        drop(tracks);
        let id = f.id();
        f.close(CloseAs::Closed).expect("close");
        let r = RunReader::open(&path, id, ReadMode::Prefix).expect("open");
        let tracks: Vec<_> = r.events.described().tracks.iter().map(|(n, t)| (*n, format!("{t:?}"))).collect();
        (tracks, format!("{:?}", r.manifest), std::fs::metadata(&path).expect("the file").len())
    };
    let (one_step, one_by_one) = (write("a.wwt", true), write("b.wwt", false));
    assert_eq!(one_step.0, one_by_one.0, "the same tracks");
    assert_eq!(one_step.1, one_by_one.1, "the same manifest");
    assert!(one_step.2 < one_by_one.2, "{} bytes in one step, {} one by one", one_step.2, one_by_one.2);
}

#[test]
fn a_step_with_a_refused_track_adds_none() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut f = open_and_push(&path, 1).expect("create");
    let mut defs = small_tracks();
    defs.remove(0);
    let mut twice = defs.clone();
    twice.push(defs[0].clone());
    let taken =
        |r: Result<Vec<eventfull_store::EventsWriter>, StoreError>| matches!(r, Err(StoreError::Refused(Refused::TrackNumberTaken { .. })));
    assert!(taken(f.add_events_tracks(&twice)), "one track twice in a step");
    assert_eq!(f.next_track_number().expect("a number"), 2, "none of them added");
    assert_eq!(f.add_events_tracks(&defs).expect("all are free").len(), defs.len());
    assert!(taken(f.add_events_tracks(&defs)), "tracks added before");
    assert!(f.add_events_tracks(&[]).expect("no track is no refusal").is_empty());
    f.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_run_begins_in_a_project_counted_before() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    for seed in 0..3 {
        small_run(&path, seed, Outlasts::Process).expect("a run");
    }
    let options = small_options(Outlasts::Process);
    let p = ProjectFile::open(&path, options.project(ProjectOptions::deterministic())).expect("open");
    assert_eq!(p.runs_len(), 3);
    let f = RunFile::begin(p, &common::run_record(4), options).expect("begin");
    assert_eq!(f.project().runs_len(), 4, "the run begun counts");
    f.project().sync().expect("sync");
    f.close(CloseAs::Closed).expect("close");
    assert_eq!(runs(&path).len(), 4);
}
