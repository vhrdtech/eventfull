//! Every reading path of a store, and that each gives the same through the other PC's files as through this PC's.

use eventfull_core::{RunId, TrackId};
use eventfull_remote_store::LONG;
use eventfull_store::{Follow, MergedColumns, Missed, ReadView, RunReader, Store, StoreError};
use eventfull_time::{Tick, TickSpan};

use crate::project::{notes_id, one_run, packets_id, volts_id};
use crate::{World, here, open};

/// A way to read run `run`, and what it gives as printed.
type Path = fn(&Store, RunId) -> Result<String, StoreError>;

/// Each reading path a lane, a table or a player takes.
pub const PATHS: [(&str, Path); 12] = [
    ("the items of a stream file", |s, r| items(s, r, packets_id())),
    ("the items of the project file", |s, r| items(s, r, notes_id())),
    ("the segments of a stream file", |s, r| segments(s, r, packets_id())),
    ("the segments of the project file", |s, r| segments(s, r, notes_id())),
    ("the item tree", tree),
    ("the samples", samples),
    ("the summaries", summaries),
    ("the columns", columns),
    ("the timeline's items of a stream file", |s, _| timeline_items(s, packets_id())),
    ("the timeline's items of the project file", |s, _| timeline_items(s, notes_id())),
    ("the timeline's columns", |s, _| timeline_columns(s)),
    ("a track's digest", |s, r| Ok(format!("{:?}", s.track_digest(r, packets_id())?))),
];

/// The paths that read every item or sample of a stream file: an opening fetched no such file whole.
const READS_A_STREAM_FILE: [&str; 3] = ["the items of a stream file", "the samples", "the timeline's items of a stream file"];

/// Longer than every track.
fn all() -> TickSpan {
    TickSpan::new(Tick(0), Tick(1 << 40)).expect("ordered")
}

pub fn items(store: &Store, run: RunId, track: TrackId) -> Result<String, StoreError> {
    let r = store.read_run(run)?;
    Ok(format!("{:?}", r.chain_of(track).items(track, None)?))
}

fn segments(store: &Store, run: RunId, track: TrackId) -> Result<String, StoreError> {
    let r = store.read_run(run)?;
    let reads = r.chain_of(track).event_reads(track)?;
    // fine enough to look into chunks, coarse enough to merge
    let segments: Result<Vec<_>, _> = reads.segments(all(), 5_000)?.collect();
    Ok(format!("{:?}", segments?))
}

fn tree(store: &Store, run: RunId) -> Result<String, StoreError> {
    let r = store.read_run(run)?;
    let chain = r.chain_of(packets_id());
    let levels = chain.event_tree_levels(packets_id())?;
    let nodes = levels.iter().map(|(level, _)| chain.event_tree(packets_id(), *level, 0..end(&r, packets_id())?));
    let nodes: Result<Vec<_>, _> = nodes.collect();
    Ok(format!("{levels:?} {:?}", nodes?.iter().map(|n| (&n.nodes, n.stopped)).collect::<Vec<_>>()))
}

/// Past the last sealed sample of run `run`'s series.
pub fn samples_end(store: &Store, run: RunId) -> Result<u64, StoreError> {
    let r = store.read_run(run)?;
    end(&r, volts_id())
}

/// Past the last sealed item of `track`.
pub fn end(r: &RunReader, track: TrackId) -> Result<u64, StoreError> {
    let chunks = r.chain_of(track).chunks(track)?;
    Ok(chunks.iter().map(|c| c.first_item + c.count).max().unwrap_or(0))
}

pub fn samples(store: &Store, run: RunId) -> Result<String, StoreError> {
    let r = store.read_run(run)?;
    let read = r.chain_of(volts_id()).samples::<i32>(volts_id(), None)?;
    Ok(format!("{:?} stopped: {:?}", read.runs, read.stopped))
}

fn summaries(store: &Store, run: RunId) -> Result<String, StoreError> {
    let r = store.read_run(run)?;
    let read = r.chain_of(volts_id()).series_summaries(volts_id(), 1, 0..end(&r, volts_id())?)?;
    Ok(format!("{:?} {:?} stopped: {:?}", read.nodes, read.uncovered, read.stopped))
}

fn columns(store: &Store, run: RunId) -> Result<String, StoreError> {
    let r = store.read_run(run)?;
    let c = r.chain_of(volts_id()).series_columns(volts_id(), 0..end(&r, volts_id())?, 100)?;
    Ok(format!("{:?} {:?} {:?} stopped: {:?}", c.spans, c.stats, c.uncovered, c.stopped))
}

pub fn timeline_items(store: &Store, track: TrackId) -> Result<String, StoreError> {
    Ok(format!("{:?}", store.timeline()?.track(track)?.items(None)?))
}

fn timeline_columns(store: &Store) -> Result<String, StoreError> {
    let track = store.timeline()?.track(volts_id())?;
    let mut out = MergedColumns::default();
    track.series()?.columns_into(all(), 100, &mut out)?;
    let parts = out
        .parts()
        .iter()
        .map(|p| (p.stretch, &p.read.spans, &p.read.stats, &p.read.uncovered, p.read.stopped));
    Ok(format!("{:?}", parts.collect::<Vec<_>>()))
}

/// What each path gives, in the order of [PATHS].
pub fn all_paths(store: &Store, run: RunId) -> Result<Vec<String>, StoreError> {
    PATHS.iter().map(|(_, read)| read(store, run)).collect()
}

/// `got` is `want`, told by the names of the paths that differ.
#[track_caller]
pub fn same(got: &[String], want: &[String], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: paths");
    let differ = PATHS.iter().zip(got.iter().zip(want)).filter(|(_, (g, w))| g != w);
    let differ: Vec<&str> = differ.map(|((name, _), _)| *name).collect();
    assert_eq!(differ, [""; 0], "{what}: the paths that give something else");
}

#[test]
fn every_path_waits_and_gives_what_the_local_one_gives() {
    let (w, run) = World::new(one_run);
    let want = all_paths(&w.local(), run).expect("the local reads");
    for (text, (name, _)) in want.iter().zip(PATHS) {
        assert!(!text.contains("stopped: Some"), "{name}: the local file is whole");
        assert!(text.len() > 40, "{name} gives something: {text}");
    }
    same(&all_paths(&w.remote(), run).expect("the reads"), &want, "the other PC");
}

/// Each path alone over a cache that holds what the opening read: while nothing comes it says at once which bytes it
/// lacks, or gives the local answer and lacked none. Once the bytes came the same read gives the local answer.
#[test]
fn every_path_at_once_says_what_is_not_here_and_then_gives_it() {
    let (w, run) = World::new(one_run);
    let want = all_paths(&w.local(), run).expect("the local reads");
    for (k, ((name, read), want)) in PATHS.iter().zip(&want).enumerate() {
        let (files, bell) = w.files_in(&format!("cache-{k}"), LONG);
        let store = open(&files, Follow::OnRefresh);
        let view = ReadView::new();
        w.home.shut();
        match view.read(|| read(&store, run)) {
            Err(StoreError::NotHere(missing)) => {
                let name_there = missing.path.strip_prefix(crate::SHOWN).expect("a file of the other PC");
                let len = std::fs::metadata(w.folder.join(name_there)).expect("the file is there").len();
                assert!(missing.range.start < missing.range.end, "{name}: {:?}", missing.range);
                assert!(missing.range.end <= len, "{name}: {:?} of {len} bytes", missing.range);
            }
            Err(e) => panic!("{name}: bytes on their way are {e}"),
            Ok(got) => {
                assert!(!READS_A_STREAM_FILE.contains(name), "{name}: read without its bytes");
                assert!(got == *want, "{name}: bytes lacked and none said so");
                assert_eq!(view.take_missed(), None, "{name}: whole");
                w.home.open_gate();
                continue;
            }
        }
        assert_eq!(view.take_missed(), Some(Missed::NotHere), "{name}");
        w.home.open_gate();
        let got = bell.until(|| here(view.read(|| read(&store, run))));
        assert!(got == *want, "{name}: another answer than the local one");
        // whatever was missed on the way, the last read missed nothing
        view.take_missed();
        assert!(view.read(|| read(&store, run)).expect("everything is here") == *want, "{name}: again");
        assert_eq!(view.take_missed(), None, "{name}: again");
    }
}
