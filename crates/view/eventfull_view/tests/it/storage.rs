//! Where a track's bytes are, as the inspector's Storage section shows it (TL-349): each kind of track, and each state
//! a chunk can be in.

use std::sync::atomic::AtomicBool;

use eventfull_core::{RunId, TrackId};
use eventfull_samples::status::GrowingGrid;
use eventfull_samples::store::{FRAMES, PHASE_SAMPLES, PLACED_AT, PLACED_ITEMS, SampleStore};
use eventfull_store::{Catalogue, MEMORY_BYTES_MIN, MemoryBound, SeriesChain, Store};
use eventfull_view::inspect::storage::{
    Owner, Part, STRIPS_SHOWN, Storage, StorageAsk, StorageReader, SummaryLevel, TILE_MAP_COLUMNS, TimeBox, TimeStrip,
};
use ww_tape::chunk::ColumnKind;

/// What `reader` says of `track` with the file of `run`.
fn read_on(reader: &mut StorageReader, store: &Store, (track, run): (TrackId, RunId), every_run: bool) -> Storage {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[]).expect("the catalogue");
    let ask = StorageAsk { lane: track.into(), run, every_run };
    let read = reader.read(store, catalogue.tracks(), ask, &AtomicBool::new(false));
    read.expect("the storage reads").expect("nothing stops it")
}

fn read(store: &Store, track: TrackId, run: RunId) -> Storage {
    read_on(&mut StorageReader::new(store), store, (track, run), false)
}

/// The run a lane of `track` shows on top.
fn top_run(store: &Store, track: TrackId) -> RunId {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[]).expect("the catalogue");
    catalogue.tracks().get(track).expect("the track is shown").run
}

/// The strip of the run shown, the first one.
fn shown(s: &Storage) -> &TimeStrip {
    s.strips.first().expect("the shown run has a strip")
}

fn stored(s: &Storage, kind: ColumnKind) -> (u64, Option<u64>) {
    let rows = s.parts.iter().filter(|p| p.part == Part::Column(kind));
    let (stored, plain): (Vec<_>, Vec<_>) = rows.map(|p| (p.stored, p.plain)).unzip();
    (stored.iter().sum(), plain.into_iter().sum())
}

/// What holds of any track: every byte of the file has one owner, and the pictures agree with each other.
fn check(s: &Storage, items: u64) {
    assert_eq!(s.owners.iter().map(|o| o.taken.bytes).sum::<u64>(), s.file.bytes, "every byte has an owner");
    assert_eq!(s.file.chunks.iter().map(|c| c.bytes).sum::<u64>(), s.chunk_bytes());
    assert_eq!(s.file.chunks.first().map(|c| c.number), Some(1));
    let mut next = 0;
    for c in &s.file.chunks {
        assert_eq!(c.items.start, next, "chunk {} goes on where the last ended", c.number);
        next = c.items.end;
    }
    assert_eq!(next, items, "every item is in a chunk");
    let strip = shown(s);
    assert_eq!(strip.failed, None);
    assert_eq!(strip.boxes.iter().map(|b| b.bytes).sum::<u64>(), s.chunk_bytes(), "the same chunks along time");
    for b in &strip.boxes {
        let of = b.chunk.and_then(|i| s.file.chunks.get(i)).expect("the shown run's box knows its chunk");
        assert!(of.items.contains(&b.items.0));
        assert!(of.ticks.0 <= b.ticks.0 && b.ticks.0 <= of.ticks.1, "{:?} in {:?}", b.ticks, of.ticks);
    }
    let parts: u64 = s.parts.iter().filter(|p| !matches!(p.part, Part::Level(_))).map(|p| p.stored).sum();
    assert_eq!(parts, s.chunk_bytes(), "the parts are the chunks' bytes");
}

#[test]
fn an_events_track_in_the_projects_file() {
    let sample = SampleStore::new(9).expect("a store");
    let s = read(&sample.store, sample.tracks[0], sample.run);
    check(&s, FRAMES as u64);
    assert!(!s.own_file && !s.in_memory);
    assert_eq!(s.clock, Some(eventfull_samples::ns_clock().expect("the clock")));
    assert!(
        s.owners.iter().any(|o| matches!(o.owner, Owner::Track(_)) && o.name.is_some()),
        "the others are named"
    );
    let (starts, plain) = stored(&s, ColumnKind::Starts);
    assert_eq!(plain, Some(8 * FRAMES as u64));
    assert!(starts > 0 && starts < 8 * FRAMES as u64);
    assert!(s.tiles.is_none() && s.older.is_empty() && s.damage.is_empty());
    let strip = shown(&s);
    let last = strip.boxes.last().expect("a box").ticks.1;
    assert!(strip.until.is_some_and(|end| end >= last), "the latest end of any item is read");
}

#[test]
fn a_series_track_in_a_file_of_its_own() {
    let sample = SampleStore::new(9).expect("a store");
    let s = read(&sample.store, sample.tracks[2], sample.run);
    check(&s, PHASE_SAMPLES as u64);
    assert!(s.own_file);
    assert!(!s.owners.iter().any(|o| matches!(o.owner, Owner::Track(_))), "alone in its file");
    assert_eq!(stored(&s, ColumnKind::Samples).1, Some(2 * PHASE_SAMPLES as u64), "an i16 each");
    assert!(matches!(s.levels.first(), Some(l) if l.level == SummaryLevel::Along(0) && l.blocks > 0));
    let (from, to) = s.extent().expect("samples");
    assert_eq!((from, to), (0, 100_000 * (i64::try_from(PHASE_SAMPLES).expect("small") - 1)));
}

/// A grid's tiles over the same steps are one chunk of the file, and each has its place along the axis.
#[test]
fn a_grid_has_a_chunk_a_tile() {
    let sample = SampleStore::with_spectrogram(9).expect("a store");
    let track = *sample.more.first().expect("the spectrogram");
    let s = read(&sample.store, track, top_run(&sample.store, track));
    let steps = s.file.chunks.last().expect("chunks").items.end;
    check(&s, steps);
    let blocks: u64 = s.file.chunks.iter().map(|c| c.blocks).sum();
    assert!(blocks > s.file.chunk_count, "{blocks} blocks in {} chunks", s.file.chunk_count);
    let map = s.tiles.as_ref().expect("a map over the axis");
    assert_eq!((map.axis.as_str(), map.chunks as u64), ("frequency", blocks));
    assert_eq!(map.bytes_a_cell.len(), map.rows * TILE_MAP_COLUMNS);
    assert!(map.bytes_a_cell.iter().all(|b| *b > 0.0), "no hole in a whole grid");
    assert_eq!(s.item, "time step");
    assert!(stored(&s, ColumnKind::Samples).1.is_some_and(|plain| plain > 0));
    assert!(s.levels.iter().any(|l| matches!(l.level, SummaryLevel::Overview(_))), "levels over the axis");
}

/// Between a chunk's last step and the next chunk's first one there is no hole, however few steps a grid has.
#[test]
fn chunks_of_few_steps_leave_no_hole_between_them() {
    let mut grid = GrowingGrid::new().expect("a grid");
    grid.seal().expect("a first chunk");
    grid.grow().expect("more steps");
    grid.seal().expect("a second chunk");
    let s = read(&grid.store, grid.track, top_run(&grid.store, grid.track));
    let steps = s.file.chunks.last().expect("chunks").items.end;
    assert!(s.file.chunk_count > 1 && steps < TILE_MAP_COLUMNS as u64, "{steps} steps in {}", s.file.chunk_count);
    let map = s.tiles.as_ref().expect("a map over the axis");
    assert!(map.bytes_a_cell.iter().all(|b| *b > 0.0));
}

/// A run being written reads on where the last read stopped, to what a new reader finds.
#[test]
fn a_run_being_written_is_read_on() {
    let sample = SampleStore::new(9).expect("a store");
    let mut live = sample.live("bus.live").expect("a live run");
    let at = (live.track, live.run());
    let mut reader = StorageReader::new(&sample.store);
    let mut chunks = 0;
    for pushed in [5_000, 10_000, 15_000] {
        live.push(5_000).expect("a push");
        let s = read_on(&mut reader, &sample.store, at, false);
        let fresh = read(&sample.store, at.0, at.1);
        assert_eq!(s.file, fresh.file);
        assert_eq!(s.owners, fresh.owners);
        assert_eq!(s.parts, fresh.parts);
        let strip = shown(&s);
        let open = strip.open.map_or(0, |o| o.items);
        let sealed: u64 = strip.boxes.iter().map(|b| b.items.1 - b.items.0).sum();
        assert_eq!(sealed + open, pushed, "each item in a chunk or open");
        assert!(s.file.chunk_count >= chunks);
        chunks = s.file.chunk_count;
    }
    assert!(chunks > 0, "some are sealed by now");
}

#[test]
fn open_samples_are_in_no_chunk() {
    let sample = SampleStore::new(9).expect("a store");
    let mut live = sample.live_series("motor.live", SeriesChain::Own).expect("a live run");
    let at = (live.track, live.run());
    let mut reader = StorageReader::new(&sample.store);
    live.push(1_000).expect("a push");
    assert_eq!(shown(&read_on(&mut reader, &sample.store, at, false)).open, None, "all sealed");
    live.push_open(500).expect("a push");
    let s = read_on(&mut reader, &sample.store, at, false);
    let open = shown(&s).open.expect("the open samples");
    assert_eq!((open.items, open.ticks), (500, (100_000 * 1_000, 100_000 * 1_499)));
    assert_eq!(shown(&s).boxes.last().map(|b| b.items.1), Some(1_000));
    live.push(1).expect("a push");
    let s = read_on(&mut reader, &sample.store, at, false);
    assert_eq!(shown(&s).open, None, "the seal took them");
    assert_eq!(shown(&s).boxes.last().map(|b| b.items.1), Some(1_501));
    live.close().expect("a close");
}

/// A chunk is unread until something reads it; the one that does not check is marked in both pictures.
#[test]
fn a_damaged_chunk_is_marked_once_read() {
    let sample = SampleStore::new(9).expect("a store");
    let ticks: Vec<i64> = (0..80).map(|i| i * 1_000_000).collect();
    let track = sample.damaged("bus.damaged", &ticks, (8, 3)).expect("a damaged track");
    let run = top_run(&sample.store, track);
    let mut reader = StorageReader::new(&sample.store);
    let before = read_on(&mut reader, &sample.store, (track, run), false);
    let unread = |b: &TimeBox| b.states.unread > 0;
    assert_eq!(shown(&before).boxes.len(), 10, "eight items a chunk");
    assert!(shown(&before).boxes.iter().any(unread), "nothing has read them all");

    let held = sample.store.read_run(run).expect("the run");
    let reads = eventfull_store::JoinedReads::alone(&held, track).expect("reads");
    for item in 0..80 {
        // the damaged chunk refuses; the others give their payload
        assert_eq!(reads.own().payload(item).is_ok_and(|p| p.is_some()), item / 8 != 3, "item {item}");
    }
    let after = read_on(&mut reader, &sample.store, (track, run), false);
    let boxes = &shown(&after).boxes;
    let bad: Vec<usize> = boxes.iter().enumerate().filter(|(_, b)| b.states.damaged > 0).map(|(i, _)| i).collect();
    assert_eq!(bad, [3]);
    assert!(!boxes.iter().any(unread));
    let bad: Vec<u64> = after.file.chunks.iter().filter(|c| c.damaged > 0).map(|c| c.number).collect();
    assert_eq!(bad, [4], "counted from 1");
}

#[test]
fn a_memory_bound_drops_the_oldest() {
    let sample = SampleStore::new(9).expect("a store");
    let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
    sample.store.project().set_memory_tracks_bound(bound).expect("a bound");
    let mut live = sample.live_series("motor.memory", SeriesChain::Memory).expect("a live run");
    let dropped = |live: &eventfull_samples::store::LiveSeries| {
        let held = sample.store.read_run(live.run()).expect("the run");
        held.chain_of(live.track).dropped(live.track).expect("reads").is_some()
    };
    let mut pushes = 0;
    while !dropped(&live) {
        pushes += 1;
        assert!(pushes < 400, "the bound never dropped anything");
        live.push(100_000).expect("a push");
    }
    let s = read(&sample.store, live.track, live.run());
    assert!(s.in_memory);
    let strip = shown(&s);
    let gone = strip
        .dropped
        .iter()
        .copied()
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        .expect("a stretch dropped");
    let first = strip.boxes.first().expect("chunks held");
    assert!(gone.0 < gone.1 && gone.1 <= first.ticks.0, "{gone:?} before {:?}", first.ticks);
    assert!(first.items.0 > 0, "the numbers go on as they were");
}

#[test]
fn a_pruned_track_says_so() {
    let sample = SampleStore::new(9).expect("a store");
    let phase = sample.tracks[2];
    let mut reader = StorageReader::new(&sample.store);
    assert!(!shown(&read_on(&mut reader, &sample.store, (phase, sample.run), false)).pruned);
    sample.store.prune_track(sample.run, phase).expect("a prune");
    let s = read_on(&mut reader, &sample.store, (phase, sample.run), false);
    assert!(shown(&s).pruned, "the reader opens the run anew");
}

/// A strip for each run, the newest first; those past the first few are asked for.
#[test]
fn older_runs_wait_to_be_asked_for() {
    const RUNS: u32 = 12;
    let sample = SampleStore::new(9).expect("a store");
    let track = sample.chunk_events("bus.chunks", RUNS, 5).expect("a run a chunk");
    let run = top_run(&sample.store, track);
    let mut reader = StorageReader::new(&sample.store);
    let few = read_on(&mut reader, &sample.store, (track, run), false);
    assert_eq!((few.strips.len(), few.older.len()), (STRIPS_SHOWN, RUNS as usize - STRIPS_SHOWN));
    let starts: Vec<i64> = few.strips.iter().filter_map(|s| s.extent()).map(|e| e.0).collect();
    assert!(starts.is_sorted_by(|a, b| a > b), "the newest first: {starts:?}");
    let all = read_on(&mut reader, &sample.store, (track, run), true);
    assert_eq!((all.strips.len(), all.older.len()), (RUNS as usize, 0));
    assert!(all.strips.starts_with(&few.strips));
    // the oldest run asked for has its strip with the newest ones
    let oldest = all.strips.last().expect("a strip a run").run;
    let asked = read_on(&mut reader, &sample.store, (track, oldest), false);
    assert!(asked.strips.iter().any(|s| s.run == oldest) && !asked.older.contains(&oldest));
}

/// Two runs of a track lie on the lane's clock, whatever clock each counts on.
#[test]
fn a_run_on_another_clock_lies_where_the_lane_shows_it() {
    let sample = SampleStore::new(9).expect("a store");
    let (track, file) = sample.placed_events("file.steps", false).expect("two runs");
    let s = read(&sample.store, track, file);
    let placed = s.strips.iter().find(|s| s.run == file).expect("the file's strip");
    assert_eq!(placed.extent().map(|e| e.0), Some(PLACED_AT.0));
    assert_eq!(placed.boxes.iter().map(|b| b.items.1 - b.items.0).sum::<u64>(), PLACED_ITEMS.unsigned_abs());
    assert_eq!(s.file.chunks.first().map(|c| c.ticks.0), Some(PLACED_AT.0), "the file's picture too");
}
