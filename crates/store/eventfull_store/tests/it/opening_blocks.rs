//! What an opening reads of a project whose runs keep their fast tracks in stream files (CORE-254): what the project file
//! says of such a track is not read in its stream file, and a file that is not the one closed shows as it is.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{ClockSpan, RunId, TrackId};
use eventfull_store::files::MovedFiles;
use eventfull_store::{
    Aborted, Catalogue, CloseAs, Follow, Gathered, Missing, ProjectFile, RunOpener, RunOptions, Store, StoreError, StoreOptions,
    StreamChunks, TrackState, default_codec,
};
use eventfull_time::{ClockKey, ClockMap, MapSegment, Tick, TickSpan};
use exact_units::Ratio64;
use ww_tape::{Element, ElementDesc, Magnitude, SampleShape, TrackDefOwned};

use crate::common::{self, DEV, HOST, Layer, W};
use crate::gather::{BLOCK_BYTES, Counted, always, never, recovered_without_stream_tracks};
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
        w.chain = crate::common::own_series();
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

crate::common::on_both_layouts! {
/// The records of all runs and the catalogue of all tracks read no stream file that the project file tells of: before,
/// each of the 25 was read, 40 blocks of them.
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
}

crate::common::on_both_layouts! {
/// The chunks of one stream track read that track's stream file, the same track asked again none, and the run's next track
/// its own.
fn the_chunks_of_a_stream_track_open_its_file_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let last = *runs.last().expect("runs");
    let (store, files) = counted(&path);
    let chunks = |track: &TrackDefOwned| match store.stream_chunks(last, id(track)).expect("the run opens") {
        StreamChunks::Listed(chunks) => chunks,
        other => panic!("a track in a stream file: {other:?}"),
    };
    let first = chunks(&voltage());
    assert_eq!(first.iter().map(|c| c.count).sum::<u64>(), u64::from(SHORT.unsigned_abs()));
    let read = streams_read(&files, &path);
    assert_eq!(read.0, 1, "of the run's 3 stream files");
    assert_eq!(chunks(&voltage()), first);
    assert_eq!(streams_read(&files, &path), read, "the run opened is kept");
    assert_ne!(chunks(&on_dev(12, "adc.x")), [] as [eventfull_store::ChunkRef; 0]);
    assert_eq!(streams_read(&files, &path).0, 2);
    // as with every file of the run open
    let held = store.read_run(last).expect("the run opens");
    let whole = held.chain_of(id(&voltage())).chunks(id(&voltage())).expect("chunks");
    assert_eq!(whole.iter().copied().collect::<Vec<_>>(), first);
}
}

crate::common::on_both_layouts! {
/// Once a gather stated the ends no close did, of the aborted run and the older build's, a catalogue reads no stream file.
fn a_catalogue_after_a_gather_reads_no_stream_file() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, _) = shaped(root.path());
    let before = catalogue(&counted(&path).0, false);
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    let (store, files) = counted(&path);
    assert_eq!(catalogue(&store, false), before, "the same tracks");
    assert_eq!(streams_read(&files, &path), (0, 0));
}
}

crate::common::on_both_layouts! {
/// A run of an older build, whose stream track the project file does not define, is read in its stream file.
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
}

crate::common::on_both_layouts! {
/// A track asked for opens its run's files, though the run was open for its definitions alone.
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
}

/// Looks at `store` for `opener` whenever it told of something, until `done`.
fn until(store: &Store, opener: &RunOpener, mut done: impl FnMut() -> bool) {
    let mut told = store.subscribe();
    while !opener.read(&mut done) {
        let since = std::time::Instant::now();
        told.wait(LONG_WAIT);
        assert!(since.elapsed() < LONG_WAIT, "the store told nothing that ends the wait");
    }
}

/// Longer than anything here takes: only a store that forgets to tell gets there.
const LONG_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

crate::common::on_both_layouts! {
/// A run open for its definitions is opened further by the stream files left alone: the project file and the stream files read
/// before are not read again, and it counts as one opening. Opened anew, each run was opened twice.
fn a_run_open_for_its_definitions_is_opened_further_by_its_other_files() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let (store, files) = counted(&path);
    let opener = store.run_opener();
    until(&store, &opener, || runs.iter().all(|run| store.described(*run).is_ok()));
    let before = files.reads_by_file();
    assert_eq!(before.keys().filter(|file| **file != path).count(), UNTOLD);
    until(&store, &opener, || runs.iter().all(|run| store.opened_run(*run).is_ok()));
    let after = files.reads_by_file();
    assert_eq!(after.len(), 1 + STREAMS, "every stream file is read now");
    for (file, reads) in &before {
        assert_eq!(after.get(file), Some(reads), "{} is not read again", file.display());
    }
    for run in &runs {
        assert_eq!(store.openings_of(*run), 1, "{run:?}");
    }
    let whole = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    assert_eq!(catalogue(&store, true), catalogue(&whole, true), "the same as opened at once");
    for run in &runs {
        let samples = |store: &Store| {
            let run = store.opened_run(*run).expect("open");
            run.track_digest(id(&voltage())).expect("its samples")
        };
        assert_eq!(samples(&store), samples(&whole), "{run:?}");
    }
}
}

crate::common::on_both_layouts! {
/// A run whose stream file cannot be opened keeps what its definitions say, and tells its reader of the failure at each ask
/// without another opening.
fn a_run_that_fails_to_open_further_keeps_its_definitions() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let bad = *runs.last().expect("runs");
    let shown = Path::new("/shown");
    let files = MovedFiles::new(shown, root.path(), 1);
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&shown.join(path.file_name().expect("a name")), options, Follow::OnRefresh).expect("a store");
    files.panic_at(&eventfull_store::layout::run_name(&bad));
    let opener = store.run_opener();
    let is_opening = |e: &StoreError| matches!(e, StoreError::Opening { .. });
    let tracks = |store: &Store| store.described(bad).map(|d| d.tracks.len());
    until(&store, &opener, || tracks(&store).is_ok());
    until(&store, &opener, || !store.opened_run(bad).err().as_ref().is_some_and(is_opening));
    for _ in 0..3 {
        let why = opener.read(|| store.opened_run(bad)).expect_err("its stream files do not open");
        assert!(why.to_string().contains("panicked"), "{why}");
        assert_eq!(opener.read(|| tracks(&store)).expect("its definitions"), 3);
    }
    assert_eq!(store.openings_of(bad), 1);
}
}

crate::common::on_both_layouts! {
/// The first run whose items are there is told of while others wait for their files, however many answers gave definitions
/// before: else a lane draws nothing of it until the last run in view is open.
fn a_run_opened_further_is_told_of_while_others_wait() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs) = shaped(root.path());
    let shown = Path::new("/shown");
    let files = MovedFiles::new(shown, root.path(), 1);
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&shown.join(path.file_name().expect("a name")), options, Follow::OnRefresh).expect("a store");
    let (waiting, told) = (runs[1], &runs[4..8]);
    let _shut = files.shut(&eventfull_store::layout::run_name(&waiting));
    let opener = store.run_opener();
    // its definitions are in its stream files alone
    let is_waiting = || store.described(waiting).is_err();
    // as a frame does, each look asks for all of them
    let described = || told.iter().filter(|run| store.described(**run).is_ok()).count();
    until(&store, &opener, || is_waiting() && described() == told.len());
    until(&store, &opener, || is_waiting() && store.opened_run(told[0]).is_ok());
    assert_eq!(store.openings_of(told[0]), 1);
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

crate::common::on_both_layouts! {
/// A stream file that is gone, or not as long as it was closed, is told by the listing and shows as it does with every file
/// read.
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
}

crate::common::on_both_layouts! {
/// Another file as long as the one closed is found out by the first read of the track, which gives none of its items.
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
}

crate::common::on_both_layouts! {
/// Where a stream track of a closed run ends is said by the project file, its stream file unread; not of a run that states
/// none, one aborted or one being written.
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
}

/// A closed run of `count` samples in a stream file in `root`, on a clock whose map to the host's grew once the half of them
/// was in: the run and its file.
fn grown_map(root: &Path, count: i32) -> (RunId, PathBuf) {
    let project = common::project_with(root, never());
    let mut w = W::begin_in(&project, &common::run_record(1), RunOptions::deterministic()).expect("begun");
    w.chain = crate::common::own_series();
    common::add_clocks(&mut w);
    let track = on_dev(11, "adc.w");
    w.add_series_track(&track, Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("a track");
    let samples = noise(1, count);
    let (before, after) = samples.split_at(samples.len() / 2);
    w.push_samples(11, before).expect("samples");
    let segment =
        |from, until: Option<i64>, to| MapSegment::new(Tick(from), until.map(Tick), Tick(to), Ratio64::ONE, 3).expect("a segment");
    let map = ClockMap::new(DEV, HOST, vec![segment(0, Some(1_000_000), 500), segment(1_000_000, None, 1_000_600)]).expect("a map");
    w.add_map(&map).expect("the map grown");
    w.push_samples(11, after).expect("samples");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    (run, common::stream_path(root, run, id(&track)))
}

/// The blocks of `file` that hold definitions, as (offset in the file, length): those that hold only copies of definitions said
/// right before them, those that first say a definition replaced later, and those that first say one in force at the end.
struct Definitions {
    again: BTreeSet<(u64, u32)>,
    replaced: BTreeSet<(u64, u32)>,
    in_force: BTreeSet<(u64, u32)>,
    /// The file's end: its final index, its close and its tail
    end: Range<u64>,
}

fn definitions(file: &Path) -> Definitions {
    let bytes = std::fs::read(file).expect("the file");
    let t = ww_tape::TapeReader::open(bytes.as_slice()).expect("a tape");
    assert_eq!(t.pieces().len(), 1, "one piece");
    let start = t.pieces()[0].start;
    let entries = t.entries(0).expect("entries");
    let said = entries
        .iter()
        .filter_map(|e| e.state().filter(|s| s.slot.is_definition()).map(|s| (s.slot, s.hash, (start + e.offset, e.len))));
    let mut first = BTreeMap::new();
    let (mut all, mut replaced) = (BTreeSet::new(), BTreeSet::new());
    for (slot, hash, at) in said {
        all.insert(at);
        match first.get(&slot) {
            Some((was, _)) if *was == hash => {}
            Some((_, before)) => {
                replaced.insert(*before);
                first.insert(slot, (hash, at));
            }
            None => _ = first.insert(slot, (hash, at)),
        }
    }
    let in_force: BTreeSet<_> = first.into_values().map(|(_, at)| at).collect();
    let again = all.into_iter().filter(|at| !replaced.contains(at) && !in_force.contains(at)).collect();
    let end = entries.iter().map(|e| start + e.offset + u64::from(e.len)).max().expect("blocks")..bytes.len() as u64;
    Definitions { again, replaced, in_force, end }
}

/// Flips a byte in each of `blocks` of `file`.
fn damage(file: &Path, blocks: &BTreeSet<(u64, u32)>) {
    let mut bytes = std::fs::read(file).expect("the file");
    for (at, len) in blocks {
        bytes[usize::try_from(*at + u64::from(*len) / 2).expect("in memory")] ^= 0x04;
    }
    std::fs::write(file, bytes).expect("written");
}

/// Asserts that the stream file of `run` in `root` opens with damage at `blocks` alone and gives its samples and its grown map.
fn assert_opens(root: &Path, run: RunId, count: i32, blocks: &BTreeSet<(u64, u32)>) {
    let r = common::run_reader(root, run);
    let track = id(&on_dev(11, "adc.w"));
    let chain = &r.streams[&track];
    let damaged: BTreeSet<_> = chain.damage().iter().map(|d| (d.offset, u32::try_from(d.len).expect("a block"))).collect();
    assert_eq!(damaged, *blocks);
    let read: u64 = chain.chunks(track).expect("chunks").iter().map(|c| c.count).sum();
    assert_eq!(read, u64::try_from(count).expect("positive"));
    let maps: Vec<_> = chain.described().maps.values().map(|m| m.segments().len()).collect();
    assert_eq!(maps, [2], "the map grown");
}

crate::common::on_both_layouts! {
/// Damage in a copy of a definition is not looked for by an open; a verify finds it. The first record is read: where it does
/// not read, an open says so and takes the next equal one.
fn an_open_reads_the_first_copy_of_a_definition() {
    let root = tempfile::tempdir().expect("scratch");
    let count = 200_000;
    let (run, file) = grown_map(root.path(), count);
    let whole = std::fs::read(&file).expect("the file");
    let blocks = definitions(&file);
    assert!(!blocks.again.is_empty(), "the file says a definition again");
    assert_opens(root.path(), run, count, &BTreeSet::new());

    damage(&file, &blocks.again);
    assert_opens(root.path(), run, count, &BTreeSet::new());
    let r = common::run_reader(root.path(), run);
    let chain = &r.streams[&id(&on_dev(11, "adc.w"))];
    assert!(chain.verify_pieces().expect("verified").is_some(), "a verify finds it");

    std::fs::write(&file, &whole).expect("whole again");
    damage(&file, &blocks.in_force);
    assert_opens(root.path(), run, count, &blocks.in_force);
}
}

/// The sectors a drive loses at once.
const SECTOR: usize = 4096;

crate::common::on_both_layouts! {
/// A stream file of one long chunk, any sector of it lost: its samples read whole, but where the sector was the chunk's, which is
/// named as damage. With each definition in it once, one sector took all 200,000 samples without a word.
fn a_sector_of_a_file_of_one_chunk_takes_no_more_than_it_held() {
    let root = tempfile::tempdir().expect("scratch");
    let count = 200_000;
    let project = common::project_with(root.path(), never());
    let options = RunOptions {
        chunk_items: 1 << 20,
        chunk_bytes: 4 << 20,
        ..RunOptions::deterministic()
    };
    let mut w = W::begin_in(&project, &common::run_record(1), options).expect("begun");
    w.chain = crate::common::own_series();
    common::add_clocks(&mut w);
    let def = on_dev(11, "adc.w");
    w.add_series_track(&def, Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("a track");
    let samples = noise(1, count);
    w.push_samples(11, &samples).expect("samples");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let track = id(&def);
    let file = common::stream_path(root.path(), run, track);
    let whole = std::fs::read(&file).expect("the file");
    let chunks = common::run_reader(root.path(), run).streams[&track].chunks(track).expect("chunks").to_vec();
    let [chunk] = chunks[..] else { panic!("{} chunks", chunks.len()) };
    let held = chunk.offset..chunk.offset + u64::from(chunk.len);
    let mut lost = 0;
    for at in (0..whole.len()).step_by(SECTOR) {
        let end = whole.len().min(at + SECTOR);
        let mut bytes = whole.clone();
        bytes[at..end].fill(0);
        std::fs::write(&file, bytes).expect("written");
        let r = common::run_reader(root.path(), run);
        let chain = r
            .streams
            .get(&track)
            .unwrap_or_else(|| panic!("the file without the sector at {at} opens: {:?}", r.failed));
        let read = chain.samples::<i32>(track, None).expect("read");
        let is_named = read.stopped.is_some() || !chain.damage().is_empty();
        let values: Vec<i32> = read.runs.into_iter().flat_map(|r| r.values).collect();
        if values != samples {
            assert!(
                (at as u64) < held.end && end as u64 > held.start,
                "{} samples without the sector at {at}",
                values.len()
            );
            assert!(is_named, "the sector at {at} is lost without a word");
            lost += 1;
        }
    }
    assert!(lost * SECTOR < 2 * usize::try_from(chunk.len).expect("in memory"), "{lost} sectors");
    assert!(lost > 0, "the chunk's own sectors");
}
}

crate::common::on_both_layouts! {
/// A definition that took the place of another is no copy of it: both are read, and damage in either is said by the open.
fn an_open_reads_each_definition_that_replaced_another() {
    let root = tempfile::tempdir().expect("scratch");
    let count = 200_000;
    let (run, file) = grown_map(root.path(), count);
    let blocks = definitions(&file);
    assert!(!blocks.replaced.is_empty(), "the map before it grew");
    damage(&file, &blocks.replaced);
    assert_opens(root.path(), run, count, &blocks.replaced);
}
}

crate::common::on_both_layouts! {
/// An open of a stream file of 8 MB, with 5 blocks of copies of its definitions among its samples, reads the blocks of
/// 256 KiB of its head, of the definitions in force and of its end, wherever these lie, and none for a copy.
fn an_open_of_a_long_stream_file_reads_no_copies() {
    let root = tempfile::tempdir().expect("scratch");
    let (run, file) = grown_map(root.path(), LONG);
    let path = common::project_path(root.path());
    let (store, files) = counted(&path);
    store.opened_run(run).expect("open");
    let said = definitions(&file);
    let blocks = |at: u64, end: u64| at / BLOCK_BYTES..=(end - 1) / BLOCK_BYTES;
    let of = |places: &BTreeSet<(u64, u32)>| -> BTreeSet<u64> {
        places.iter().flat_map(|(at, len)| blocks(*at, at + u64::from(*len))).collect()
    };
    let mut needed = of(&said.in_force);
    needed.extend(blocks(0, 1).chain(blocks(said.end.start, said.end.end)));
    assert!(of(&said.again).difference(&needed).count() >= 2, "copies lie apart from what an open needs");
    assert_eq!(streams_read(&files, &path).0, 1);
    let read = files.blocks_of(&file);
    assert!(read.is_subset(&needed), "blocks {read:?} read, {needed:?} needed");
}
}
