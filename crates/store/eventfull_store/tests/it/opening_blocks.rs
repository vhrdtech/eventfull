//! What an opening reads of a project whose runs keep their fast tracks in stream files (CORE-254): what the project file
//! says of such a track is not read in its stream file, and a file that is not the one closed shows as it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_store::{Aborted, Catalogue, CloseAs, Follow, Missing, RunOptions, Store, StoreOptions, TrackState, default_codec};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::Ratio64;
use ww_tape::{Element, ElementDesc, Magnitude, SampleShape, TrackDefOwned};

use crate::common::{self, DEV, HOST, Layer, W};
use crate::gather::{Counted, always, never, recovered_without_stream_tracks};
use crate::series::{id, series_track, voltage};

/// Samples of a short stream file and of the long one, 8 MB.
const SHORT: i32 = 5_000;
const LONG: i32 = 2_000_000;

/// The runs of [shaped] and its stream files.
const RUNS: u64 = 12;
const STREAMS: usize = 25;
/// Of them, those of the run that was aborted and of the one that states no ends.
const UNTOLD: usize = 4;

fn on_dev(number: u32, label: &str) -> TrackDefOwned {
    let shape = SampleShape::scalar(ElementDesc::of(Element::I32));
    let period = Ratio64::new(1000, 1).expect("positive");
    series_track(number, 2, label, shape, period, Magnitude::ONE)
}

/// `count` values no codec makes small.
fn noise(seed: u64, count: i32) -> Vec<i32> {
    let seed = i32::try_from(seed).expect("a small seed");
    (0..count).map(|v| v.wrapping_mul(0x9E37_79B1_u32.cast_signed()) ^ seed).collect()
}

/// A project of 12 runs in `root`, two stream files each and a third in the last, one of them long. Run 2 was aborted, and
/// run 3 states no ends, as one an older build wrote.
fn shaped(root: &Path) -> (PathBuf, Vec<RunId>) {
    let project = common::project_with(root, never());
    let run = |seed: u64| {
        let mut w = W::begin_in(&project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
        w.chain = eventfull_store::SeriesChain::Own;
        common::add_clocks(&mut w);
        let mut tracks = vec![voltage(), on_dev(11, "adc.w")];
        if seed == RUNS {
            tracks.push(on_dev(12, "adc.x"));
        }
        for def in &tracks {
            w.add_series_track(def, start(seed), default_codec(ElementDesc::of(Element::I32))).expect("a track");
            let count = if seed == 1 && def.number.get() == 10 { LONG } else { SHORT };
            w.push_samples(def.number.get(), &noise(seed, count)).expect("samples");
        }
        let id = w.id();
        if seed == 3 {
            w.state_ends(Vec::new()).expect("no ends stated");
        }
        let how = if seed == 2 {
            CloseAs::Aborted { why: "stopped" }
        } else {
            CloseAs::Closed
        };
        w.close(how).expect("closed");
        id
    };
    let runs: Vec<_> = (1..=RUNS).map(run).collect();
    project.close().expect("closed");
    let path = common::project_path(root);
    let store = Store::open(&path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("a store");
    show(&store, id(&voltage()), HOST, &runs);
    show(&store, id(&on_dev(11, "adc.w")), DEV, &runs);
    show(&store, id(&on_dev(12, "adc.x")), DEV, &runs[runs.len() - 1..]);
    store.close().expect("closed");
    (path, runs)
}

/// Where run `seed` begins, 100 s after the one before.
const fn start(seed: u64) -> Tick {
    Tick(seed.cast_signed() * 100_000_000_000)
}

/// Shows `track` of each of `runs` over the 100 s from its begin.
fn show(store: &Store, track: TrackId, clock: ClockKey, runs: &[RunId]) {
    let first = RUNS + 1 - runs.len() as u64;
    let layers = runs.iter().zip(first..).map(|(run, seed)| {
        let span = TickSpan::new(start(seed), start(seed + 1)).expect("in order");
        Layer { run: *run, range: Some(ClockSpan { clock, span }) }
    });
    common::set_layers(store, track, &layers.collect::<Vec<_>>(), Aborted::Allow);
}

/// The state of the layer of `run` in `track`.
fn state_of(store: &Store, run: RunId, track: TrackId) -> TrackState {
    let timeline = store.timeline().expect("a timeline").track(track).expect("the track");
    timeline.layers.iter().find(|l| l.run == run).expect("the run's layer").state
}

/// The project at `path` opened to read, its reads counted.
fn counted(path: &Path) -> (Store, Arc<Counted>) {
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(path, options, Follow::OnRefresh).expect("a store");
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    (store, files)
}

/// The stream files read so far, and the blocks read of them.
fn streams_read(files: &Counted, project: &Path) -> (usize, usize) {
    let by_file = files.blocks_by_file();
    let streams = || by_file.iter().filter(|(path, _)| path.as_path() != project);
    (streams().count(), streams().map(|(_, blocks)| blocks).sum())
}

/// All that a catalogue of `store` says, `whole` with every file of every run opened before.
fn catalogue(store: &Store, whole: bool) -> String {
    let runs = store.snapshot().expect("a snapshot").closed.clone();
    let opened: Vec<_> = runs.iter().filter(|_| whole).filter_map(|run| store.opened_run(*run).ok()).collect();
    assert!(!whole || !opened.is_empty(), "a run opens");
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[]).expect("a catalogue");
    let tracks = catalogue.tracks();
    let facts: Vec<_> = tracks.facts().collect();
    let clocks = runs.iter().filter_map(|run| store.described(*run).ok()).map(|d| {
        let of = |t: &TrackDefOwned| d.clocks.get(&t.clock.get()).map(eventfull_time::Clock::key);
        let mut tracks: Vec<_> = d.tracks.values().map(|t| (id(t), t.label.clone(), of(t))).collect();
        tracks.sort_by_key(|(id, ..)| *id);
        tracks
    });
    format!("{facts:?}\n{:?}\n{:?}", catalogue.failed().keys(), clocks.collect::<Vec<_>>())
}

/// The records of all runs and the catalogue of all tracks read no stream file that the project file tells of: before,
/// each of the 25 was read, 40 blocks of them.
#[test]
fn a_catalogue_reads_no_stream_file_the_project_file_tells() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let (store, files) = counted(&path);
    for run in &runs {
        store.run_record(*run).expect("a record");
    }
    let (read, blocks) = streams_read(&files, &path);
    assert_eq!(
        read,
        UNTOLD,
        "the records of {} runs read {read} of {STREAMS} stream files, {blocks} blocks",
        runs.len()
    );
    let said = catalogue(&store, false);
    let (read, blocks) = streams_read(&files, &path);
    assert_eq!(read, UNTOLD, "a catalogue read {read} of {STREAMS} stream files, {blocks} blocks");
    assert!(blocks <= 2 * UNTOLD, "{blocks} blocks of {read} short files");
    let whole = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    assert_eq!(said, catalogue(&whole, true), "the same as with every file read");
}

/// A run of an older build, whose stream track the project file does not define, is read in its stream file.
#[test]
fn a_catalogue_reads_a_stream_file_the_project_file_does_not_define() {
    let (from, to) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let path = recovered_without_stream_tracks(from.path(), to.path());
    let (store, files) = counted(&path);
    let said = catalogue(&store, false);
    assert_eq!(streams_read(&files, &path).0, 1);
    let whole = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    assert_eq!(said, catalogue(&whole, true));
    assert!(said.contains("adc.v"), "{said}");
}

/// A track asked for opens its run's files, though the run was open for its definitions alone.
#[test]
fn a_track_read_after_the_catalogue_gives_its_samples() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let (store, _) = counted(&path);
    catalogue(&store, false);
    for (run, seed) in runs.iter().zip(1..) {
        assert_eq!(state_of(&store, *run, id(&voltage())), TrackState::Present, "run {seed}");
        let held = store.opened_run(*run).expect("open");
        assert_eq!(held.streams.len(), if seed == RUNS { 3 } else { 2 }, "run {seed}");
    }
}

/// How a lane shows `track` of `run`, by a store that made its catalogue before.
fn shown(path: &Path, run: RunId, track: TrackId) -> (String, TrackState) {
    let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let said = catalogue(&store, false);
    let whole = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    assert_eq!(said, catalogue(&whole, true), "as with every file read");
    assert_eq!(state_of(&store, run, track), state_of(&whole, run, track), "as with every file read");
    (said, state_of(&store, run, track))
}

/// A stream file that is gone, or not as long as it was closed, is told by the listing and shows as it does with every file
/// read.
#[test]
fn a_stream_file_gone_or_cut_short_shows_as_it_is() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let track = id(&voltage());
    let (gone, cut) = (runs[4], runs[5]);
    std::fs::remove_file(common::stream_path(root.path(), gone, track)).expect("removed");
    let short = common::stream_path(root.path(), cut, track);
    let bytes = std::fs::read(&short).expect("read");
    std::fs::write(&short, &bytes[..bytes.len() / 2]).expect("cut");
    assert_eq!(shown(&path, gone, track).1, TrackState::Missing(Missing::Gone));
    shown(&path, cut, track);
    let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    for run in [gone, cut] {
        assert_eq!(store.stated_end(run, track).expect("asked"), None, "it is to be read");
    }
}

/// Another file as long as the one closed is found out by the first read of the track, which gives none of its items.
#[test]
fn another_file_of_the_same_length_gives_no_item() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let track = id(&voltage());
    let place = |run| common::stream_path(root.path(), run, track);
    let (closed, other) = (
        std::fs::metadata(place(runs[4])).expect("there").len(),
        std::fs::read(place(runs[5])).expect("read"),
    );
    assert_eq!(closed, other.len() as u64, "as long as each other");
    std::fs::write(place(runs[4]), other).expect("another file in its place");
    let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    assert!(
        store.stated_end(runs[4], track).expect("asked").is_some(),
        "the listing takes it for the one closed"
    );
    catalogue(&store, false);
    assert_eq!(state_of(&store, runs[4], track), TrackState::Missing(Missing::Unreadable));
    let held = store.opened_run(runs[4]).expect("open");
    assert!(!held.streams.contains_key(&track), "none of its items are this track's");
    let (_, why) = held.failed.first().expect("said");
    assert!(why.to_string().contains("another file"), "{why}");
}

/// Where a stream track of a closed run ends is said by the project file, its stream file unread; not of a run that states
/// none, one aborted or one being written.
#[test]
fn a_stream_tracks_end_is_said_without_its_file() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let track = id(&voltage());
    let (store, files) = counted(&path);
    let end = store.stated_end(runs[0], track).expect("asked").expect("stated");
    assert_eq!((end.first_item, end.end_item), (0, u64::try_from(LONG).expect("positive")));
    assert_eq!(streams_read(&files, &path), (0, 0));
    let whole = store.opened_run(runs[0]).expect("open").sealed_ends().expect("ends");
    assert_eq!(end.last_tick, whole[&track].last_tick);
    assert_eq!(store.stated_end(runs[1], track).expect("asked"), None, "aborted");
    assert_eq!(store.stated_end(runs[2], track).expect("asked"), None, "none stated");
    assert_eq!(store.stated_end(runs[3], TrackId(1)).expect("asked"), None, "no such track");
    store.close().expect("closed");

    let store = Store::open(&path, StoreOptions { project: always(), ..StoreOptions::deterministic() }).expect("a store");
    let mut w = store.reopen(runs[0], RunOptions::deterministic()).expect("reopened");
    assert_eq!(store.stated_end(runs[0], track).expect("asked"), None, "being written");
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
}
