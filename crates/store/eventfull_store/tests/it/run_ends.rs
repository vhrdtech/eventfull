//! Where a closed run's tracks end, kept in its describe items (CORE-251): what a close writes, and what a reader
//! makes of it. A reader that salvages never takes a stated end, so its timeline is the one the chunks give.

use std::path::{Path, PathBuf};

use eventfull_core::{ChainRef, RunId, TRACK_END_STRETCHES_MAX, TrackEndOwned};
use eventfull_store::check::check;
use eventfull_store::{
    CloseAs, EventsOptions, GatherOptions, Gathered, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, SeriesChain, Store,
    StoreOptions,
};
use eventfull_time::Tick;
use exact_units::Magnitude;
use ww_tape::{Element, ElementDesc, ItemNum, SeriesGrid};

use crate::common::{self, W};
use crate::gather::{always, long_run, long_run_unstated, never};
use crate::series::{V_GAP, id, voltage, wave_i32};
use crate::shared_stretches::built;

/// Samples before and after the restart of [run]: several chunks each.
const SAMPLES: usize = 5000;

/// Chunks of about a thousand samples.
fn options() -> RunOptions {
    RunOptions { chunk_bytes: 4 << 10, ..RunOptions::deterministic() }
}

/// A run of the voltage series begun in `project`, its samples in `chain`.
fn begun(project: &ProjectFile, seed: u64, chain: SeriesChain) -> W<eventfull_store::RunWriter> {
    let mut w = W::begin_in(project, &common::run_record(seed), options()).expect("begun");
    w.chain = chain;
    common::add_clocks(&mut w);
    w.add_series_track(&voltage(), Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("a track");
    w
}

/// A closed run of the voltage series in the project's file: [SAMPLES] samples, then as many after a restart at
/// another scale. `say` states its ends in place of the close.
fn run(project: &ProjectFile, seed: u64, say: Option<Vec<TrackEndOwned>>) -> RunId {
    let mut w = begun(project, seed, SeriesChain::Shared);
    w.push_samples(10, &wave_i32(SAMPLES, 1)).expect("samples");
    w.series_restart(10, Tick(V_GAP), Magnitude::pow10(-6)).expect("a restart");
    w.push_samples(10, &wave_i32(SAMPLES, 2)).expect("samples");
    if let Some(ends) = say {
        w.state_ends(ends).expect("stated");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    run
}

/// A project of two [run]s in one piece, which so states the stretches of neither; the second's ends as `say` gives
/// them from what its close would state. The file and the second run.
fn project(root: &Path, say: Option<&dyn Fn(TrackEndOwned) -> Vec<TrackEndOwned>>) -> (PathBuf, RunId) {
    let said = say.map(|say| {
        let clean = tempfile::tempdir().expect("scratch");
        let (path, second) = project(clean.path(), None);
        let [end] = &stated(&path, second)[..] else {
            panic!("one end of the run's one track")
        };
        say(end.clone())
    });
    let project = common::project_with(root, never());
    run(&project, 1, None);
    let second = run(&project, 2, said);
    project.close().expect("closed");
    (common::project_path(root), second)
}

/// The ends the project at `path` states of `run`.
fn stated(path: &Path, run: RunId) -> Vec<TrackEndOwned> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens");
    reader.events.described().stated_ends().cloned().collect()
}

/// The stretches of the voltage series of `run` as its chunks give them.
fn by_chunks(path: &Path, run: RunId) -> Vec<(ItemNum, ItemNum, SeriesGrid)> {
    let reader = RunReader::open(path, run, ReadMode::Salvage).expect("the run opens");
    let (timeline, damage) = reader.events.series_timeline(id(&voltage())).expect("a timeline");
    assert_eq!(damage, [], "no chunk is bad");
    timeline.stretches().iter().map(|s| (s.first_item, s.end_item, s.grid)).collect()
}

/// A run's close states where its series track ends: the stretches its timeline has, over the items its index lists.
#[test]
fn a_close_states_where_a_series_ends() {
    const VALUES: i32 = 300_000;
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let runs = [long_run(&project, 1, VALUES), long_run(&project, 2, VALUES)];
    project.close().expect("closed");
    let path = common::project_path(root.path());
    for run in runs {
        let ends = stated(&path, run);
        let [end] = &ends[..] else {
            panic!("one end of the run's one track: {ends:?}")
        };
        assert_eq!((end.track, end.chain), (id(&voltage()), ChainRef::Shared));
        let got: Vec<_> = end.stretches.iter().map(|s| (s.first_item, s.end_item, s.grid_tick)).collect();
        let want: Vec<_> = by_chunks(&path, run).iter().map(|s| (s.0.get(), s.1.get(), s.2.grid_tick)).collect();
        assert_eq!(got, want);
        assert_eq!((end.first_item, end.end_item), (0, u64::from(VALUES.unsigned_abs())));
        let reader = RunReader::open(&path, run, ReadMode::Salvage).expect("the run opens");
        let sealed = reader.events.sealed_end(end.track).expect("a sealed end");
        assert_eq!((end.last_tick, end.latest_end), (sealed.last_tick, sealed.latest_end), "the last sample's tick");
        assert!(end.files.is_empty(), "no file of its own");
    }
    // a run with two describe items is one run to whoever lists them
    let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!((checked.runs, checked.runs_when_opened, checked.damaged_data), (2, 2, 0));
    let store = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("a store");
    assert_eq!(store.snapshot().expect("a snapshot").closed.into_iter().collect::<Vec<_>>(), {
        let mut runs = runs.to_vec();
        runs.sort();
        runs
    });
}

/// A reader takes a series' timeline as its run states it, where a piece of two runs' chunks states none: no chunk
/// taken, and the stretches are those the chunks give.
#[test]
fn a_reader_takes_the_stated_timeline_and_no_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, second) = project(root.path(), None);
    let b = built(&path, second);
    assert!(b.chunks >= 8, "{} chunks", b.chunks);
    assert_eq!((b.taken, &b.damage[..]), (1, &[][..]), "the stated end taken, no chunk");
    assert_eq!(b.stretches.len(), 2, "one before the restart, one after");
    assert_eq!(b.stretches, by_chunks(&path, second));
}

/// The second run of a [project] whose ends are stated as `say` makes them is read by its chunks, as without ends,
/// and shows what they give.
fn read_by_chunks(say: &dyn Fn(TrackEndOwned) -> Vec<TrackEndOwned>) {
    let root = tempfile::tempdir().expect("scratch");
    let (path, second) = project(root.path(), Some(say));
    assert!(!stated(&path, second).is_empty() || say(stated_clean()).len() != 1, "the ends are in the file");
    let b = built(&path, second);
    assert!(b.taken > b.chunks / 2, "{} taken of {} chunks: read by its chunks", b.taken, b.chunks);
    assert_eq!(b.damage, [], "nothing is bad");
    assert_eq!(b.stretches, by_chunks(&path, second));
    assert_eq!(b.stretches.len(), 2);
}

/// What a close states of the second run of a [project].
fn stated_clean() -> TrackEndOwned {
    let root = tempfile::tempdir().expect("scratch");
    let (path, second) = project(root.path(), None);
    stated(&path, second).remove(0)
}

/// Stated stretches out of order are not taken.
#[test]
fn stretches_out_of_order_are_not_taken() {
    read_by_chunks(&|mut end| {
        end.stretches.swap(0, 1);
        vec![end]
    });
}

/// Stated stretches that overlap are not taken.
#[test]
fn stretches_that_overlap_are_not_taken() {
    read_by_chunks(&|mut end| {
        end.stretches[1].first_item -= 10;
        vec![end]
    });
}

/// A stated stretch that leaves samples out is not taken.
#[test]
fn stretches_with_samples_left_out_are_not_taken() {
    read_by_chunks(&|mut end| {
        end.stretches[1].first_item += 10;
        vec![end]
    });
}

/// A stated stretch past the end its entry names is not taken.
#[test]
fn a_stretch_past_the_end_stated_is_not_taken() {
    read_by_chunks(&|mut end| {
        end.stretches[1].end_item += 10;
        vec![end]
    });
}

/// Stated numbers at the end of their range are not taken, and nothing overflows.
#[test]
fn numbers_at_the_end_of_their_range_are_not_taken() {
    read_by_chunks(&|mut end| {
        end.stretches[1].end_item = u64::MAX;
        end.end_item = u64::MAX;
        vec![end]
    });
    read_by_chunks(&|mut end| {
        end.stretches[1].grid_tick = i64::MAX;
        end.last_tick = Some(i64::MAX);
        vec![end]
    });
    read_by_chunks(&|mut end| {
        end.stretches[0].grid_index = u64::MAX;
        vec![end]
    });
}

/// Two entries of one track and chain that differ are both passed over.
#[test]
fn two_entries_of_a_track_are_not_taken() {
    read_by_chunks(&|end| {
        let mut other = end.clone();
        other.stretches[1].scale = Magnitude::pow10(-9);
        vec![end, other]
    });
}

/// An entry of other items than the track's index lists, as of a track trimmed or written on since, is not taken.
#[test]
fn an_entry_of_other_items_than_the_index_lists_is_not_taken() {
    read_by_chunks(&|mut end| {
        end.first_item = 10;
        end.stretches[0].first_item = 10;
        vec![end]
    });
    read_by_chunks(&|mut end| {
        end.end_item += 10;
        end.stretches[1].end_item += 10;
        end.last_tick = None;
        vec![end]
    });
}

/// An entry whose grid gives a chunk other ticks than its index entry says is not taken.
#[test]
fn an_entry_off_the_index_entries_ticks_is_not_taken() {
    read_by_chunks(&|mut end| {
        end.stretches[0].grid_tick += 1;
        vec![end]
    });
    // the restart moved to the middle of a chunk
    read_by_chunks(&|mut end| {
        end.stretches[0].end_item += 10;
        end.stretches[1].first_item += 10;
        vec![end]
    });
}

/// A stated scale that no index entry tells is held against each chunk's head at the chunk's first read: the entry is
/// let go there, no chunk fails for it, and the track reads as its chunks give it.
#[test]
fn a_stated_scale_a_chunks_head_speaks_against_is_let_go() {
    let root = tempfile::tempdir().expect("scratch");
    let wrong = |mut end: TrackEndOwned| {
        end.stretches[1].scale = Magnitude::pow10(-9);
        vec![end]
    };
    let (path, second) = project(root.path(), Some(&wrong));
    let track = id(&voltage());
    let reader = RunReader::open(&path, second, ReadMode::Prefix).expect("the run opens");
    let stretches = |r: &RunReader| -> Vec<_> {
        let (timeline, damage) = r.events.series_timeline(track).expect("a timeline");
        assert_eq!(damage, []);
        timeline.stretches().iter().map(|s| (s.first_item, s.end_item, s.grid)).collect()
    };
    let truth = by_chunks(&path, second);
    assert_ne!(stretches(&reader), truth, "taken as stated: the entries tell no scale");
    let read = reader.events.samples::<i32>(track, None).expect("samples");
    assert_eq!(read.stopped, None, "no chunk fails for a hint");
    assert_eq!(read.runs.iter().map(|r| r.values.len()).sum::<usize>(), 2 * SAMPLES);
    assert_eq!(stretches(&reader), truth, "the chunks' timeline from then on");
}

/// The offset in the file at `path` of the chunk of the voltage series of `run` that starts at `first_item`.
fn chunk_at(path: &Path, run: RunId, first_item: u64) -> u64 {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens");
    let chunks = reader.events.chunks(id(&voltage())).expect("chunks");
    chunks.iter().find(|c| c.first_item == first_item).expect("a chunk there").offset
}

/// A chunk whose head is damaged, in a track whose timeline is taken as stated with no head read: the first read of
/// the chunk names it and stops there, and the check of the file counts it.
#[test]
fn a_damaged_chunk_head_under_a_stated_timeline_is_told() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, second) = project(root.path(), None);
    let options = StoreOptions::deterministic();
    assert_eq!(check(&path, &options).expect("checked").damaged_data, 0);
    let at = chunk_at(&path, second, SAMPLES as u64);
    let mut bytes = std::fs::read(&path).expect("read");
    bytes[usize::try_from(at).expect("in memory") + 40] ^= 0x10;
    std::fs::write(&path, bytes).expect("written");
    let b = built(&path, second);
    assert_eq!((b.taken, &b.damage[..]), (1, &[][..]), "the stated end taken, no head read");
    let reader = RunReader::open(&path, second, ReadMode::Prefix).expect("the run opens");
    let read = reader.events.samples::<i32>(id(&voltage()), None).expect("samples");
    assert_eq!(read.stopped.map(|d| d.offset), Some(at), "the read stops at the damaged chunk");
    assert_eq!(read.runs.iter().map(|r| r.values.len()).sum::<usize>(), SAMPLES, "the samples before it");
    assert_eq!(check(&path, &options).expect("checked").damaged_data, 1, "the check counts it");
}

/// A run reopened and written on keeps the entry of its first close, which its index no longer agrees with: it is read
/// by its chunks, the samples added among them.
#[test]
fn a_run_written_on_after_its_close_is_read_by_its_chunks() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, second) = project(root.path(), None);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open to write");
    let mut w = store.reopen(second, options()).expect("reopened");
    let mut series = w.series(w.track_number(id(&voltage())).expect("its number")).expect("the series");
    series.gap(Tick(3 * V_GAP)).expect("a gap");
    series.push_samples(&wave_i32(SAMPLES, 3)).expect("samples");
    drop(series);
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    let b = built(&path, second);
    assert!(b.taken > b.chunks / 2, "{} taken of {} chunks: read by its chunks", b.taken, b.chunks);
    assert_eq!(b.stretches.last().map(|s| s.1.get()), Some(3 * SAMPLES as u64), "the samples added");
    assert_eq!(b.stretches, by_chunks(&path, second));
}

crate::common::on_both_layouts! {
/// A track in a stream file of its own gets an entry that names its chain and the file's length: a series with its
/// stretches, an events track with its items' end.
fn a_close_states_the_ends_of_tracks_in_stream_files() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let mut w = begun(&project, 1, crate::common::own_series());
    w.push_samples(10, &wave_i32(SAMPLES, 1)).expect("samples");
    let def = common::track(20, 1, "own", "a", ww_tape::EventsDef::INSTANTS);
    let own = EventsOptions { chain: crate::common::own_events(), ..EventsOptions::default() };
    let mut events = w.add_events_track_with(&def, own).expect("a track");
    for i in 0..i64::try_from(SAMPLES).expect("a few") {
        events.push(Tick(i * 10), Tick(i * 10), 0, &i.to_le_bytes()).expect("an item");
    }
    drop(events);
    let run = w.id();
    let closed = w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let path = common::project_path(root.path());
    let reader = RunReader::open(&path, run, ReadMode::Salvage).expect("the run opens");
    let ends = stated(&path, run);
    assert_eq!(ends.len(), 2, "{ends:?}");
    for end in &ends {
        assert_eq!(end.chain, ChainRef::Stream(end.track));
        let [piece] = &closed.streams[&end.track][..] else {
            panic!("one file")
        };
        let len = std::fs::metadata(piece.path.as_ref().expect("a file")).expect("the file").len();
        assert_eq!(end.files.iter().map(|f| f.bytes).collect::<Vec<_>>(), [len]);
        let sealed = reader.chain_of(end.track).sealed_end(end.track).expect("a sealed end");
        assert_eq!((end.first_item, end.end_item), (0, sealed.items));
        assert_eq!((end.last_tick, end.latest_end), (sealed.last_tick, sealed.latest_end));
        assert_eq!(end.stretches.is_empty(), end.track != id(&voltage()), "stretches of the series alone");
    }
}
}

/// A run that is aborted states no end, nor does a track of more stretches than an entry holds.
#[test]
fn an_aborted_run_and_a_track_of_many_stretches_state_no_end() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let mut w = begun(&project, 1, SeriesChain::Shared);
    w.push_samples(10, &wave_i32(SAMPLES, 1)).expect("samples");
    let aborted = w.id();
    w.close(CloseAs::Aborted { why: "a test" }).expect("aborted");
    let mut w = begun(&project, 2, SeriesChain::Shared);
    for n in 0..=TRACK_END_STRETCHES_MAX {
        w.series_gap(10, Tick(i64::try_from(n).expect("a few") * V_GAP)).expect("a gap");
        w.push_samples(10, &wave_i32(10, 1)).expect("samples");
    }
    let many = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let path = common::project_path(root.path());
    assert_eq!(stated(&path, aborted), []);
    assert_eq!(stated(&path, many), []);
    assert_eq!(by_chunks(&path, many).len(), TRACK_END_STRETCHES_MAX + 1);
}

/// A [project] an older build (57acb1090, wire w4.20) then opened to write: it wrote a run, deleted the first and
/// compacted the file. The run it left alone still states its ends and is read by them; the run it wrote states none
/// and is read by its chunks; both show what their chunks give.
#[test]
fn a_file_an_older_build_wrote_on_reads_right() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/w4_21_ends/written_on_by_w4_20.wwt");
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    std::fs::copy(fixture, &path).expect("copied");
    let store = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("a store");
    let runs: Vec<RunId> = store.snapshot().expect("snapshot").closed.iter().copied().collect();
    drop(store);
    let mut by_ends = 0;
    // the deleted run is known still, with nothing to read
    let kept = |run: &RunId| {
        let reader = RunReader::open(&path, *run, ReadMode::Prefix).expect("the run opens");
        reader.events.described().track_by_id(id(&voltage())).is_some()
    };
    let runs: Vec<RunId> = runs.into_iter().filter(kept).collect();
    for run in &runs {
        let b = built(&path, *run);
        assert_eq!(b.damage, []);
        assert_eq!(b.stretches, by_chunks(&path, *run), "{run:?}");
        if stated(&path, *run).is_empty() {
            assert_eq!(b.stretches.len(), 1, "the run the older build wrote");
        } else {
            assert_eq!((b.taken, b.stretches.len()), (1, 2), "the run left alone, read as stated");
            by_ends += 1;
        }
    }
    assert_eq!((runs.len(), by_ends), (2, 1));
}

/// The close of a run reads nothing of the file to say where its tracks end, in a file of many runs as in one of few.
#[test]
fn a_close_reads_nothing_whatever_runs_the_file_holds() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let mut read = Vec::new();
    let mut run = None;
    for seed in 1..=600 {
        let mut w = begun(&project, seed, SeriesChain::Shared);
        run = Some(w.id());
        w.push_samples(10, &wave_i32(100, 1)).expect("samples");
        let ((), by_close) = crate::open_reads::read_by(|| drop(w.close(CloseAs::Closed).expect("closed")));
        read.push((by_close.reads, by_close.read_bytes));
    }
    assert_eq!((read[9], read[599]), ((0, 0), (0, 0)), "the 10th close and the 600th");
    let path = common::project_path(root.path());
    project.flush().expect("flushed");
    let run = run.expect("a run");
    let (ends, by_reader) = crate::open_reads::read_by(|| stated(&path, run));
    assert_eq!(ends.len(), 1);
    assert!(by_reader.read_bytes > 0, "a reader of the file is counted");
    project.close().expect("closed");
}

/// A gather that is due for nothing: only one asked for runs, and only where a run lacks its ends.
fn asked_only() -> ProjectOptions {
    let gather = GatherOptions {
        bytes_min: exact_units::Bytes::new(0),
        times_min: u32::MAX,
        ..Default::default()
    };
    ProjectOptions { gather, ..ProjectOptions::deterministic() }
}

/// The runs of `runs` that state an end in the project at `path`, each end the stretches its chunks give.
fn stating(path: &Path, runs: &[RunId]) -> usize {
    let with = runs.iter().filter(|run| match &stated(path, **run)[..] {
        [] => false,
        [end] => {
            let got: Vec<_> = end.stretches.iter().map(|s| (s.first_item, s.end_item, s.grid_tick)).collect();
            let want: Vec<_> = by_chunks(path, **run).iter().map(|s| (s.0.get(), s.1.get(), s.2.grid_tick)).collect();
            assert_eq!(got, want, "{run:?}");
            true
        }
        more => panic!("one end of the run's one track: {more:?}"),
    });
    with.count()
}

/// The runs an older build closed state no end. A gather that runs anyway states them, a bounded number at a close;
/// a gather that is asked for states all, also where it is due for nothing else, and a reader then takes them.
#[test]
fn a_gather_states_the_ends_of_runs_that_lack_them() {
    const VALUES: i32 = 3000;
    const RUNS: u64 = 40;
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let runs: Vec<RunId> = (0..RUNS).map(|k| long_run_unstated(&project, k, VALUES)).collect();
    project.close().expect("closed");
    let path = common::project_path(root.path());
    assert_eq!(stating(&path, &runs), 0, "as an older build left them");

    // a close that writes nothing gathers nothing, and one whose gather is not due reads no run for it
    let project = common::project_with(root.path(), asked_only());
    let other = long_run(&project, RUNS, VALUES);
    project.close().expect("closed");
    assert_eq!(stating(&path, &runs), 0, "a gather is not made for the ends' sake at a close");
    assert_eq!(stating(&path, &[other]), 1);

    let project = common::project_with(root.path(), always());
    long_run(&project, RUNS + 1, VALUES);
    project.close().expect("closed");
    assert_eq!(stating(&path, &runs), 16, "a close states the ends of a bounded number of runs");

    assert_eq!(ProjectFile::gather_at(&path, asked_only()).expect("gathered"), Gathered::Done);
    assert_eq!(stating(&path, &runs), runs.len(), "a gather asked for states the rest");
    let len = std::fs::metadata(&path).expect("the file").len();
    assert_eq!(ProjectFile::gather_at(&path, asked_only()).expect("asked again"), Gathered::NothingToDo);
    assert_eq!(
        std::fs::metadata(&path).expect("the file").len(),
        len,
        "nothing is written for runs that state their ends"
    );
    for run in &runs {
        assert_eq!(built(&path, *run).taken, 1, "taken as stated");
        let reader = RunReader::open(&path, *run, ReadMode::Prefix).expect("the run opens");
        let read = reader.events.samples::<i32>(id(&voltage()), None).expect("samples");
        let values: usize = read.runs.iter().map(|r| r.values.len()).sum();
        assert_eq!((read.stopped, values), (None, VALUES.unsigned_abs() as usize));
    }
    assert_eq!(check(&path, &StoreOptions::deterministic()).expect("checked").damaged_data, 0);
}

/// A gather that states the ends of many runs reads the file's index a few times, not once a run.
#[test]
fn a_gather_reads_the_index_as_often_for_many_runs_as_for_few() {
    const RUNS: u64 = 300;
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let runs: Vec<RunId> = (0..RUNS).map(|k| long_run_unstated(&project, k, 100)).collect();
    project.close().expect("closed");
    let path = common::project_path(root.path());
    let len = std::fs::metadata(&path).expect("the file").len();
    let (gathered, read) = crate::open_reads::read_by(|| ProjectFile::gather_at(&path, asked_only()).expect("gathered"));
    assert_eq!((gathered, stating(&path, &runs)), (Gathered::Done, runs.len()));
    assert!(read.read_bytes < 16 * len, "{} bytes read of a file of {len}", read.read_bytes);
}

/// A run whose ends cannot be stated is looked at once in an open project, and a gather asked for it alone writes
/// nothing.
#[test]
fn a_gather_writes_nothing_for_a_run_whose_ends_can_not_be_stated() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), asked_only());
    let mut w = begun(&project, 2, SeriesChain::Shared);
    for n in 0..=TRACK_END_STRETCHES_MAX {
        w.series_gap(10, Tick(i64::try_from(n).expect("a few") * V_GAP)).expect("a gap");
        w.push_samples(10, &wave_i32(10, 1)).expect("samples");
    }
    let many = w.id();
    w.close(CloseAs::Closed).expect("closed");
    assert_eq!(project.gather().expect("asked"), Gathered::NothingToDo);
    assert_eq!(project.gather().expect("asked again"), Gathered::NothingToDo);
    project.close().expect("closed");
    let path = common::project_path(root.path());
    let len = std::fs::metadata(&path).expect("the file").len();
    assert_eq!(ProjectFile::gather_at(&path, asked_only()).expect("asked"), Gathered::NothingToDo);
    assert_eq!(std::fs::metadata(&path).expect("the file").len(), len, "the file is as it was");
    assert_eq!(stated(&path, many), []);
}

/// A run of a series and an events track in stream files of their own; it states their ends where it `says` them.
fn run_in_streams(project: &ProjectFile, seed: u64, says: bool, how: CloseAs<'_>) -> RunId {
    let mut w = begun(project, seed, crate::common::own_series());
    w.push_samples(10, &wave_i32(SAMPLES, 1)).expect("samples");
    let def = common::track(20, 1, "own", "a", ww_tape::EventsDef::INSTANTS);
    let own = EventsOptions { chain: crate::common::own_events(), ..EventsOptions::default() };
    let mut events = w.add_events_track_with(&def, own).expect("a track");
    for i in 0..100i64 {
        events.push(Tick(i * 10), Tick(i * 10), 0, &i.to_le_bytes()).expect("an item");
    }
    drop(events);
    if !says {
        w.state_ends(Vec::new()).expect("no ends stated");
    }
    let run = w.id();
    w.close(how).expect("closed");
    run
}

crate::common::on_both_layouts! {
/// A gather asked for states the ends of the tracks in stream files as a close does, of runs that lack them, an aborted one
/// too. Asked again it writes nothing.
fn a_gather_states_the_ends_of_tracks_in_stream_files() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let by_close = run_in_streams(&project, 1, true, CloseAs::Closed);
    let lacking = [
        run_in_streams(&project, 2, false, CloseAs::Closed),
        run_in_streams(&project, 3, false, CloseAs::Aborted { why: "stopped" }),
    ];
    project.close().expect("closed");
    let path = common::project_path(root.path());
    assert!(lacking.iter().all(|run| stated(&path, *run).is_empty()), "none stated");

    assert_eq!(ProjectFile::gather_at(&path, asked_only()).expect("gathered"), Gathered::Done);
    let want = stated(&path, by_close);
    assert_eq!(want.len(), 2);
    for run in lacking {
        // each file's length is its own; all else is as the close of an equal run states it
        let of_file = |end: &TrackEndOwned| {
            let len = std::fs::metadata(common::stream_path(root.path(), run, end.track)).expect("the file").len();
            TrackEndOwned {
                files: vec![eventfull_core::FileEnd { bytes: len }],
                ..end.clone()
            }
        };
        assert_eq!(stated(&path, run), want.iter().map(of_file).collect::<Vec<_>>());
    }
    let len = std::fs::metadata(&path).expect("the file").len();
    assert_eq!(ProjectFile::gather_at(&path, asked_only()).expect("asked again"), Gathered::NothingToDo);
    assert_eq!(std::fs::metadata(&path).expect("the file").len(), len, "nothing is written");
}
}

crate::common::on_both_layouts! {
/// A gather states nothing of a stream file that is gone or cut short, and states the run's other one.
fn a_gather_states_no_end_of_a_stream_file_gone_or_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let (gone, cut) = (
        run_in_streams(&project, 1, false, CloseAs::Closed),
        run_in_streams(&project, 2, false, CloseAs::Closed),
    );
    project.close().expect("closed");
    let path = common::project_path(root.path());
    let file = |run| common::stream_path(root.path(), run, id(&voltage()));
    std::fs::remove_file(file(gone)).expect("removed");
    let bytes = std::fs::read(file(cut)).expect("read");
    std::fs::write(file(cut), bytes.get(..bytes.len() / 2).expect("half")).expect("cut");
    assert_eq!(ProjectFile::gather_at(&path, asked_only()).expect("gathered"), Gathered::Done);
    for run in [gone, cut] {
        let tracks: Vec<_> = stated(&path, run).iter().map(|e| e.track).collect();
        assert_eq!(tracks.len(), 1, "its other file is whole");
        assert!(!tracks.contains(&id(&voltage())), "{tracks:?}");
    }
}
}
