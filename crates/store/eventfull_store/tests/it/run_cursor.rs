//! A cursor over a run: order, both policies, what it says of itself (FEED-4).

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Instant;

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::{
    Behind, Change, CloseAs, CursorHeld, CursorItems, EventsOptions, EventsWriter, Follow, MEMORY_BYTES_MIN, MemoryBound, OpenItems,
    Pressure, Refused, RunClosed, RunCursor, RunEnd, RunOptions, RunRefused, SeriesChain, SeriesWriter, Store, StoreError, StoreOptions,
    StoreWriter, TrackLag, default_codec,
};
use eventfull_time::{ClockKey, ClockMap, MapSegment, Tick};
use exact_units::Ratio64;
use proptest::prelude::*;
use ww_tape::{Element, ElementDesc};

use crate::common::{self, DEV, HOST};
use crate::prune;
use crate::series::{id, voltage};

/// Items of a chunk that [Track::step_chunk] writes.
const ITEMS: i64 = 10;
/// Ticks between two items of [Track::step].
const STEP: i64 = 10;

/// An events track being written, and its next item.
struct Track {
    id: TrackId,
    /// None once the run is closed
    writer: Option<EventsWriter>,
    next: i64,
}

impl Track {
    fn writer(&mut self) -> &mut EventsWriter {
        self.writer.as_mut().expect("the run is written")
    }

    /// Items that start at `starts`, left open.
    fn push(&mut self, starts: &[i64]) {
        for start in starts {
            self.writer().push(Tick(*start), Tick(*start), 0, &start.to_le_bytes()).expect("an item");
        }
    }

    /// One chunk of items that start at `starts`.
    fn chunk(&mut self, starts: &[i64]) {
        self.push(starts);
        self.writer().seal().expect("sealed");
    }

    /// `n` items more, [STEP] apart from 0 on, left open.
    fn step(&mut self, n: i64) {
        let starts: Vec<i64> = (self.next..self.next + n).map(|i| i * STEP).collect();
        self.next += n;
        self.push(&starts);
    }

    /// A chunk of [ITEMS] items as [Self::step] writes them.
    fn step_chunk(&mut self) {
        self.step(ITEMS);
        self.writer().seal().expect("sealed");
    }
}

/// A run of events tracks being written.
struct Run {
    store: Arc<Store>,
    writer: StoreWriter,
    tracks: Vec<Track>,
}

impl Run {
    /// A run in `store` with a track per entry of `clocks`, whose reorder window is `window`.
    fn begin(store: Arc<Store>, clocks: &[ClockKey], window: u32) -> Self {
        let mut writer = store.begin_run(&common::run_record(1), RunOptions::deterministic()).expect("a run begins");
        assert_eq!(writer.add_clock(&common::clock(HOST, "host")).expect("a clock"), 1);
        assert_eq!(writer.add_clock(&common::clock(DEV, "dev")).expect("a clock"), 2);
        let tracks = clocks.iter().zip(1u32..).map(|(clock, number)| {
            let clock = if *clock == HOST { 1 } else { 2 };
            let def = common::track(number, clock, &format!("track.{number}"), "a", EventsDef::INSTANTS);
            let options = EventsOptions { window: Some(window), ..EventsOptions::default() };
            Track {
                id: id(&def),
                writer: Some(writer.add_events_track_with(&def, options).expect("a track")),
                next: 0,
            }
        });
        let tracks = tracks.collect();
        Self { store, writer, tracks }
    }

    /// [Self::begin] in memory, every item final at once.
    fn of(clocks: &[ClockKey]) -> Self {
        Self::begin(memory(), clocks, 0)
    }

    fn cursor(&self, pressure: Pressure) -> RunCursor {
        self.cursor_from(&vec![0; self.tracks.len()], pressure)
    }

    fn cursor_from(&self, from: &[u64], pressure: Pressure) -> RunCursor {
        let tracks: Vec<(TrackId, u64)> = self.tracks.iter().map(|t| t.id).zip(from.iter().copied()).collect();
        RunCursor::new(Arc::clone(&self.store), self.writer.id(), &tracks, pressure).expect("a cursor")
    }

    /// What `cursor` gives until it waits or has ended.
    fn drain(&self, cursor: &mut RunCursor, open: OpenItems) -> Vec<Given> {
        std::iter::from_fn(|| next(cursor, open)).map(|items| self.given(&items)).collect()
    }

    fn given(&self, items: &CursorItems) -> Given {
        let track = self.tracks.iter().position(|t| t.id == items.track).expect("a track of the run");
        (track, items.items.clone(), kind(&items.what))
    }

    /// Lets go of the tracks and closes the run.
    fn close(&mut self, how: CloseAs<'_>) -> RunClosed {
        for track in &mut self.tracks {
            track.writer = None;
        }
        self.writer.close(how).expect("the run closes")
    }

    /// What the store's list says of track `track` of its only cursor.
    fn lag(&self, track: usize) -> TrackLag {
        let readers = self.store.readers();
        assert_eq!(readers.len(), 1, "one cursor");
        readers[0].tracks[track]
    }
}

/// The track, the items and what holds them.
type Given = (usize, Range<u64>, &'static str);

/// No items given.
const NOTHING: [Given; 0] = [];

const CHUNK: &str = "chunk";
const OPEN: &str = "open";
const SKIPPED: &str = "skipped";
const DROPPED: &str = "dropped";
const END: &str = "end";

fn kind(what: &CursorHeld) -> &'static str {
    match what {
        CursorHeld::Chunk(_) => CHUNK,
        CursorHeld::Events(_) | CursorHeld::Samples(_) => OPEN,
        CursorHeld::Skipped => SKIPPED,
        CursorHeld::Dropped => DROPPED,
        CursorHeld::Pruned => "pruned",
        CursorHeld::Missing => "missing",
        CursorHeld::End => END,
    }
}

fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store"))
}

/// The next items; None when the cursor waits or every track has ended.
fn next(cursor: &mut RunCursor, open: OpenItems) -> Option<CursorItems> {
    match cursor.poll_next(&mut Context::from_waker(Waker::noop()), open) {
        Poll::Ready(items) => items.expect("the cursor reads"),
        Poll::Pending => None,
    }
}

fn behind_items(max: u64) -> Pressure {
    Pressure::RealTime { behind_max: Behind::Items(max) }
}

fn behind_ticks(max: i64) -> Pressure {
    Pressure::RealTime { behind_max: Behind::Ticks(max) }
}

#[test]
fn among_tracks_of_one_clock_the_earliest_next_start_comes_first() {
    let mut run = Run::of(&[HOST, HOST]);
    for starts in [[0, 9], [10, 19], [20, 29]] {
        run.tracks[0].chunk(&starts);
    }
    run.tracks[1].chunk(&[5, 14]);
    run.tracks[1].chunk(&[25, 5000]);
    let mut cursor = run.cursor(Pressure::Everything);
    let given = run.drain(&mut cursor, OpenItems::Leave);
    assert_eq!(
        given,
        [
            (0, 0..2, CHUNK),
            (1, 0..2, CHUNK),
            (0, 2..4, CHUNK),
            (0, 4..6, CHUNK),
            (1, 2..4, CHUNK)
        ]
    );
}

/// A slow track is read once per chunk, however many chunks of a fast one lie before its next.
#[test]
fn a_slow_track_does_not_run_ahead_of_a_fast_one() {
    let mut run = Run::of(&[HOST, HOST]);
    for hour in 0..3 {
        run.tracks[0].chunk(&[hour * 1000, hour * 1000 + 900]);
    }
    for _ in 0..30 {
        run.tracks[1].step_chunk();
    }
    let mut cursor = run.cursor(Pressure::Everything);
    let given = run.drain(&mut cursor, OpenItems::Leave);
    let slow: Vec<usize> = (0..given.len()).filter(|i| given[*i].0 == 0).collect();
    // ten chunks of the fast track, 100 ticks each, between two of the slow one; a tie goes to the first track
    assert_eq!(slow, [0, 11, 22], "{given:?}");
}

#[test]
fn a_chunk_is_ordered_by_its_first_tick_when_the_cursor_starts_within_it() {
    let mut run = Run::of(&[HOST, HOST]);
    run.tracks[0].chunk(&[0, 9]);
    run.tracks[0].chunk(&[10, 19]);
    run.tracks[1].chunk(&[5, 100, 200]);
    let mut cursor = run.cursor_from(&[0, 2], Pressure::Everything);
    let given = run.drain(&mut cursor, OpenItems::Leave);
    assert_eq!(given, [(0, 0..2, CHUNK), (1, 2..3, CHUNK), (0, 2..4, CHUNK)]);
}

#[test]
fn open_items_are_in_the_order_only_when_they_are_taken() {
    let mut run = Run::of(&[HOST, HOST]);
    run.tracks[0].chunk(&[10, 19]);
    run.tracks[0].chunk(&[20, 29]);
    run.tracks[1].push(&[5, 15]);
    let mut leaves = run.cursor(Pressure::Everything);
    assert_eq!(run.drain(&mut leaves, OpenItems::Leave), [(0, 0..2, CHUNK), (0, 2..4, CHUNK)]);
    assert!(leaves.has_open());
    assert_eq!(run.drain(&mut leaves, OpenItems::Take), [(1, 0..2, OPEN)]);
    assert!(!leaves.has_open());
    let mut takes = run.cursor(Pressure::Everything);
    let given = run.drain(&mut takes, OpenItems::Take);
    assert_eq!(given, [(1, 0..2, OPEN), (0, 0..2, CHUNK), (0, 2..4, CHUNK)]);
}

#[test]
fn tracks_of_clocks_without_a_map_take_turns() {
    let mut run = Run::of(&[HOST, DEV]);
    for i in 0..3 {
        run.tracks[0].chunk(&[i * 10, i * 10 + 1]);
        run.tracks[1].chunk(&[100_000 + i * 10]);
    }
    let mut cursor = run.cursor(Pressure::Everything);
    let tracks: Vec<usize> = run.drain(&mut cursor, OpenItems::Leave).iter().map(|g| g.0).collect();
    assert_eq!(tracks, [0, 1, 0, 1, 0, 1]);
}

/// Tick 0 of the device clock and on is tick 500 of the host clock and on.
fn dev_to_host() -> ClockMap {
    let segment = MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 0).expect("a segment");
    ClockMap::new(DEV, HOST, vec![segment]).expect("a map")
}

#[test]
fn clocks_the_run_maps_to_one_another_are_in_one_order() {
    let mut run = Run::of(&[HOST, DEV]);
    run.writer.add_map(&dev_to_host()).expect("a map");
    for start in [400, 600, 800] {
        run.tracks[0].chunk(&[start]);
    }
    // 650 and 750 of the host clock
    for start in [150, 250] {
        run.tracks[1].chunk(&[start]);
    }
    let mut cursor = run.cursor(Pressure::Everything);
    let tracks: Vec<usize> = run.drain(&mut cursor, OpenItems::Leave).iter().map(|g| g.0).collect();
    assert_eq!(tracks, [0, 0, 1, 1, 0]);
}

#[test]
fn a_map_added_while_the_cursor_reads_joins_the_clocks() {
    let mut run = Run::of(&[HOST, DEV]);
    let mut cursor = run.cursor(Pressure::Everything);
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), NOTHING);
    run.writer.add_map(&dev_to_host()).expect("a map");
    for start in [400, 600, 800] {
        run.tracks[0].chunk(&[start]);
    }
    run.tracks[1].chunk(&[350]);
    let tracks: Vec<usize> = run.drain(&mut cursor, OpenItems::Leave).iter().map(|g| g.0).collect();
    assert_eq!(tracks, [0, 0, 0, 1]);
}

#[test]
fn a_start_the_map_does_not_reach_takes_a_turn() {
    let mut run = Run::of(&[HOST, DEV]);
    run.writer.add_map(&dev_to_host()).expect("a map");
    run.tracks[0].chunk(&[0]);
    run.tracks[0].chunk(&[10]);
    run.tracks[1].chunk(&[-20]);
    let mut cursor = run.cursor(Pressure::Everything);
    let tracks: Vec<usize> = run.drain(&mut cursor, OpenItems::Leave).iter().map(|g| g.0).collect();
    assert_eq!(tracks, [0, 1, 0]);
}

/// 480 samples at 48 kHz are 10 ms; sample 300 is at 6.25 ms.
#[test]
fn samples_are_ordered_by_the_tick_of_the_next_one() {
    let mut run = Run::of(&[HOST]);
    let def = voltage();
    let codec = default_codec(ElementDesc::of(Element::I32));
    let mut samples = run.writer.add_series_track(&def, Tick(0), Some(codec), SeriesChain::Shared).expect("a series");
    samples.push_samples(&(0..480).collect::<Vec<i32>>()).expect("samples");
    run.tracks[0].chunk(&[5_000_000]);
    run.tracks[0].chunk(&[12_000_000]);
    let tracks = [(run.tracks[0].id, 0), (id(&def), 300)];
    let mut cursor = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &tracks, Pressure::Everything).expect("a cursor");
    let mut given = Vec::new();
    while let Some(items) = next(&mut cursor, OpenItems::Take) {
        given.push((items.track == id(&def), items.items, kind(&items.what)));
    }
    assert_eq!(given, [(false, 0..1, CHUNK), (true, 300..480, OPEN), (false, 1..2, CHUNK)]);
    // the last sample is at 9 979 166.7 ns, the next at least a tick later
    assert_eq!(cursor.complete_to(id(&def)), Some(Tick(9_979_167)));
}

/// A run with a series of `count` samples left open, and the series.
fn with_samples(count: i32) -> (Run, TrackId, SeriesWriter) {
    let mut run = Run::of(&[]);
    let def = voltage();
    let codec = default_codec(ElementDesc::of(Element::I32));
    let mut samples = run.writer.add_series_track(&def, Tick(0), Some(codec), SeriesChain::Shared).expect("a series");
    samples.push_samples(&(0..count).collect::<Vec<i32>>()).expect("samples");
    (run, id(&def), samples)
}

#[test]
fn a_cursor_that_was_stuck_loses_nothing_when_it_gives_everything() {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(Pressure::Everything);
    for _ in 0..5 {
        run.tracks[0].step_chunk();
    }
    run.tracks[0].step(3);
    let given = run.drain(&mut cursor, OpenItems::Take);
    let chunks = (0..5).map(|i| (0, i * 10..(i + 1) * 10, CHUNK));
    assert_eq!(given, chunks.chain([(0, 50..53, OPEN)]).collect::<Vec<Given>>());
    assert_eq!(run.lag(0).skipped, 0);
}

/// What a cursor of `pressure`, stuck since before the first item, gives of 5 chunks of 10 items, 10 ticks apart.
fn after_five_chunks(pressure: Pressure) -> (Vec<Given>, TrackLag) {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(pressure);
    for _ in 0..5 {
        run.tracks[0].step_chunk();
    }
    let given = run.drain(&mut cursor, OpenItems::Leave);
    let lag = run.lag(0);
    (given, lag)
}

#[test]
fn a_reader_too_many_items_behind_goes_on_at_the_newest_and_counts_the_rest() {
    let all: Vec<Given> = (0..5).map(|i| (0, i * 10..(i + 1) * 10, CHUNK)).collect();
    let (given, lag) = after_five_chunks(behind_items(50));
    assert_eq!((given, lag.skipped), (all, 0));
    for max in [49, 1, 0] {
        let (given, lag) = after_five_chunks(behind_items(max));
        assert_eq!(given, [(0, 0..49, SKIPPED), (0, 49..50, CHUNK)], "{max}");
        assert_eq!((lag.skipped, lag.next_item, lag.behind()), (49, 50, 0));
    }
}

#[test]
fn a_reader_too_many_ticks_behind_goes_on_at_the_newest_and_counts_the_rest() {
    // the first item is at 0, the newest at 490
    let (given, lag) = after_five_chunks(behind_ticks(490));
    assert_eq!((given.len(), lag.skipped), (5, 0));
    for max in [489, 0, i64::MIN] {
        let (given, lag) = after_five_chunks(behind_ticks(max));
        assert_eq!(given, [(0, 0..49, SKIPPED), (0, 49..50, CHUNK)], "{max}");
        assert_eq!(lag.skipped, 49);
    }
}

#[test]
fn a_reader_behind_within_a_chunk_leaves_out_part_of_it() {
    let mut run = Run::of(&[HOST]);
    for _ in 0..3 {
        run.tracks[0].step_chunk();
    }
    // 15 items to give, the first 5 of them in the middle of the second chunk
    let mut near = run.cursor_from(&[15], behind_items(15));
    assert_eq!(run.drain(&mut near, OpenItems::Leave), [(0, 15..20, CHUNK), (0, 20..30, CHUNK)]);
    drop(near);
    let mut far = run.cursor_from(&[15], behind_items(14));
    assert_eq!(run.drain(&mut far, OpenItems::Leave), [(0, 15..29, SKIPPED), (0, 29..30, CHUNK)]);
}

/// The item it goes on at is the last of a chunk that began 90 ticks before: it is behind by its own start.
#[test]
fn a_reader_that_goes_on_within_a_chunk_is_behind_by_the_item_there() {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(behind_ticks(100));
    for _ in 0..5 {
        run.tracks[0].step_chunk();
    }
    let gap = next(&mut cursor, OpenItems::Leave).expect("it is behind");
    assert_eq!(run.given(&gap), (0, 0..49, SKIPPED));
    assert_eq!(cursor.complete_to(run.tracks[0].id), Some(Tick(490)));
    // the newest is at 590 now, 100 after the next to give
    run.tracks[0].step_chunk();
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 49..50, CHUNK), (0, 50..60, CHUNK)]);
}

#[test]
fn a_reader_behind_within_the_open_items_goes_on_at_the_newest_of_them() {
    for pressure in [behind_items(5), behind_ticks(50)] {
        let mut run = Run::of(&[HOST]);
        run.tracks[0].step(30);
        let mut cursor = run.cursor(pressure);
        assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 0..29, SKIPPED)], "{pressure:?}");
        assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 29..30, OPEN)], "{pressure:?}");
        run.tracks[0].step(5);
        assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 30..35, OPEN)], "{pressure:?}");
    }
}

#[test]
fn chunks_and_open_items_are_left_out_as_one_gap() {
    let mut run = Run::of(&[HOST]);
    run.tracks[0].step_chunk();
    run.tracks[0].step_chunk();
    run.tracks[0].step(30);
    let mut cursor = run.cursor(behind_items(5));
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 0..49, SKIPPED), (0, 49..50, OPEN)]);
}

#[test]
fn a_prompt_reader_that_takes_open_items_loses_nothing() {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(behind_items(1));
    for i in 0..50u64 {
        run.tracks[0].step(1);
        assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, i..i + 1, OPEN)]);
        if i % 10 == 9 {
            run.tracks[0].writer().seal().expect("sealed");
        }
    }
    assert_eq!(run.lag(0).skipped, 0);
}

/// It waits for chunks for as long as it may, and takes open items only when it is told to.
#[test]
fn a_reader_that_polls_as_told_never_skips() {
    for apart in [1, 10, 49, 50, 51, 1_000] {
        for pressure in [
            behind_items(0),
            behind_items(1),
            behind_items(7),
            behind_ticks(0),
            behind_ticks(100),
        ] {
            for seals_every in [3, 1_000] {
                let mut run = Run::of(&[HOST]);
                let mut cursor = run.cursor(pressure);
                let mut given = Vec::new();
                for i in 0..100 {
                    run.tracks[0].push(&[i * apart]);
                    if i % seals_every == seals_every - 1 {
                        run.tracks[0].writer().seal().expect("sealed");
                    }
                    given.extend(run.drain(&mut cursor, OpenItems::Leave));
                    if cursor.open_items_due() {
                        given.extend(run.drain(&mut cursor, OpenItems::Take));
                    }
                }
                given.extend(run.drain(&mut cursor, OpenItems::Take));
                let case = format!("{apart} apart, sealed every {seals_every}, {pressure:?}");
                assert!(given.iter().all(|g| g.2 != SKIPPED), "{case}: {given:?}");
                assert_eq!((run.lag(0).skipped, run.lag(0).next_item), (0, 100), "{case}");
            }
        }
    }
}

/// The chunk began 600 ticks before what is left of it.
#[test]
fn a_reader_that_took_the_first_items_of_a_chunk_is_not_behind_by_them() {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(behind_ticks(100));
    for i in 0..10 {
        run.tracks[0].step(6);
        assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, i * 6..(i + 1) * 6, OPEN)]);
    }
    run.tracks[0].step(3);
    run.tracks[0].writer().seal().expect("sealed");
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 60..63, CHUNK)]);
}

/// The chunk spans 10 000 ticks; what is left of it for a cursor that starts at item 96 spans 400.
#[test]
fn a_cursor_that_starts_within_a_chunk_is_behind_by_its_next_item() {
    let mut run = Run::of(&[HOST]);
    run.tracks[0].chunk(&(0..=100).map(|i| i * 100).collect::<Vec<i64>>());
    let mut near = run.cursor_from(&[96], behind_ticks(400));
    assert_eq!(run.drain(&mut near, OpenItems::Leave), [(0, 96..101, CHUNK)]);
    drop(near);
    let mut far = run.cursor_from(&[96], behind_ticks(399));
    assert_eq!(run.drain(&mut far, OpenItems::Leave), [(0, 96..100, SKIPPED), (0, 100..101, CHUNK)]);
}

/// The item it took last, from the open ones, started long before the next of the same chunk.
#[test]
fn a_pause_within_a_chunk_does_not_put_a_reader_behind() {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(behind_ticks(1_000));
    run.tracks[0].push(&[0]);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 0..1, OPEN)]);
    run.tracks[0].chunk(&[10_000, 10_100]);
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 1..3, CHUNK)]);
}

/// 480 samples at 48 kHz are 10 ms, the last ten of them 0.2 ms.
#[test]
fn a_cursor_that_starts_within_a_chunk_of_samples_is_behind_by_its_next_one() {
    let (run, track, mut samples) = with_samples(480);
    samples.seal().expect("sealed");
    for (max, first) in [(200_000, (470..480, CHUNK)), (100_000, (470..479, SKIPPED))] {
        let mut cursor = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &[(track, 470)], behind_ticks(max)).expect("a cursor");
        let given = next(&mut cursor, OpenItems::Leave).expect("samples are left");
        assert_eq!((given.items, kind(&given.what)), first, "{max}");
    }
}

#[test]
fn open_items_are_due_at_half_of_what_the_reader_may_be_behind() {
    // items are 10 ticks apart: the sixth is 50 after the first
    for (pressure, due_at) in [(behind_items(10), 5), (behind_items(9), 5), (behind_ticks(100), 6)] {
        let mut run = Run::of(&[HOST]);
        let mut cursor = run.cursor(pressure);
        assert!(!cursor.open_items_due(), "nothing is there");
        for n in 1..=due_at {
            run.tracks[0].step(1);
            assert_eq!(run.drain(&mut cursor, OpenItems::Leave), NOTHING);
            assert_eq!(cursor.open_items_due(), n == due_at, "{n} items, {pressure:?}");
        }
        assert_eq!(run.drain(&mut cursor, OpenItems::Take).len(), 1);
        assert!(!cursor.open_items_due(), "they are taken");
    }
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(Pressure::Everything);
    run.tracks[0].step(1_000);
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), NOTHING);
    assert!(!cursor.open_items_due(), "it may wait for ever");
}

#[test]
fn a_reader_that_waits_is_woken_when_open_items_fall_due() {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(behind_items(4));
    run.tracks[0].step(1);
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    assert!(cursor.poll_next(&mut cx, OpenItems::Leave).is_pending());
    assert!(cursor.has_open() && !cursor.open_items_due());
    woken.0.store(false, Ordering::Release);
    run.tracks[0].step(1);
    assert!(woken.0.load(Ordering::Acquire), "the item that makes them due wakes it");
    assert!(cursor.poll_next(&mut cx, OpenItems::Leave).is_pending());
    assert!(cursor.open_items_due());
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 0..2, OPEN)]);
    assert!(!cursor.has_open() && !cursor.open_items_due(), "nothing is left to take");
}

/// The three were left open on purpose; what came after them is what it is too slow for.
#[test]
fn items_left_open_are_given_before_a_skip() {
    for sealed in [false, true] {
        let mut run = Run::of(&[HOST]);
        let mut cursor = run.cursor(behind_items(10));
        run.tracks[0].step(3);
        assert_eq!(run.drain(&mut cursor, OpenItems::Leave), NOTHING);
        if sealed {
            run.tracks[0].writer().seal().expect("sealed");
        }
        run.tracks[0].step(50);
        let first = (0, 0..3, if sealed { CHUNK } else { OPEN });
        assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [first, (0, 3..52, SKIPPED)]);
        assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 52..53, OPEN)]);
    }
}

/// The chunk it saw when it looked last was the newest then; it is given only if it still may be.
#[test]
fn a_cursor_that_was_stuck_decides_by_what_there_is_now() {
    let mut run = Run::of(&[HOST]);
    run.tracks[0].step_chunk();
    let mut cursor = run.cursor(behind_items(5));
    for _ in 0..4 {
        run.tracks[0].step_chunk();
    }
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 0..49, SKIPPED), (0, 49..50, CHUNK)]);
}

#[test]
fn a_fast_track_too_far_behind_leaves_a_slow_one_alone() {
    let mut run = Run::of(&[HOST, HOST]);
    let mut cursor = run.cursor(behind_items(5));
    run.tracks[1].chunk(&[3]);
    for _ in 0..5 {
        run.tracks[0].step_chunk();
    }
    let given = run.drain(&mut cursor, OpenItems::Leave);
    assert_eq!(given, [(0, 0..49, SKIPPED), (1, 0..1, CHUNK), (0, 49..50, CHUNK)]);
    assert_eq!(run.lag(1).skipped, 0);
}

/// The writer writes as many items between two calls as the reader may be behind, on each of its tracks.
#[test]
fn a_reader_that_never_catches_up_gets_an_item_after_each_skip() {
    for pressure in [behind_items(5), behind_ticks(5 * STEP - 1)] {
        for tracks in [1, 2] {
            let mut run = Run::of(&vec![HOST; tracks]);
            let mut cursor = run.cursor(pressure);
            let mut given = Vec::new();
            for _ in 0..40 {
                for track in &mut run.tracks {
                    track.step(10);
                }
                let items = next(&mut cursor, OpenItems::Leave).expect("it is behind");
                given.push(run.given(&items));
            }
            let told: Vec<(usize, &str)> = given.iter().map(|g| (g.0, g.2)).collect();
            let turns = (0..tracks).flat_map(|t| [(t, SKIPPED), (t, OPEN)]).cycle();
            assert_eq!(told, turns.take(40).collect::<Vec<_>>(), "{pressure:?}");
        }
    }
}

/// Two tracks fall behind again before each has had its turn, so one of them is to be named at every call.
#[test]
fn a_track_not_behind_gets_its_items_beside_two_that_never_catch_up() {
    for pressure in [behind_items(5), behind_ticks(5 * STEP - 1)] {
        let mut run = Run::of(&[HOST; 3]);
        run.tracks[2].chunk(&[3, 4, 5]);
        let mut cursor = run.cursor(pressure);
        let mut told = Vec::new();
        for _ in 0..12 {
            for track in &mut run.tracks[..2] {
                track.step(10);
            }
            let items = next(&mut cursor, OpenItems::Leave).expect("it is behind");
            let (track, _, what) = run.given(&items);
            told.push((track, what));
        }
        let mut want: Vec<_> = (0..2).flat_map(|t| [(t, SKIPPED), (t, OPEN)]).cycle().take(11).collect();
        want.insert(6, (2, CHUNK));
        assert_eq!(told, want, "after three were named, as many as there are tracks: {pressure:?}");
        assert_eq!(run.lag(2).skipped, 0);
    }
}

#[derive(Debug, Clone, Copy)]
enum Does {
    /// The writer writes items and leaves them open.
    Writes(i64),
    Seals,
    /// The reader takes up to so many pieces.
    Reads(usize, bool),
}

fn does() -> impl Strategy<Value = Does> {
    prop_oneof![
        (1i64..30).prop_map(Does::Writes),
        Just(Does::Seals),
        (0usize..4, any::<bool>()).prop_map(|(n, take)| Does::Reads(n, take)),
    ]
}

/// Checks one piece given: it follows the one before and nothing before the complete tick is still to come.
fn check_given(cursor: &RunCursor, track: TrackId, items: &CursorItems, (at, skipped): (&mut u64, &mut u64)) {
    assert_eq!(items.items.start, *at, "no item twice and none left unsaid");
    assert!(items.items.end > *at, "something is given");
    *at = items.items.end;
    if matches!(items.what, CursorHeld::Skipped) {
        *skipped += items.items.end - items.items.start;
    }
    check_complete(cursor, track, *at);
}

/// Item `at` is the next to be given: it does not start before the tick up to which the track is said to be complete.
fn check_complete(cursor: &RunCursor, track: TrackId, at: u64) {
    let start = i64::try_from(at).expect("few items") * STEP;
    let complete = cursor.complete_to(track);
    assert!(complete.is_none_or(|t| t.0 <= start), "complete to {complete:?}, the next item is at {start}");
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    /// Whatever the writer and the reader do in turn, each item is given once or named once as skipped, and the tick
    /// up to which the track is complete never passes an item still to come nor goes back.
    #[test]
    fn each_item_is_given_or_skipped_and_never_both(
        behind in prop_oneof![Just(None), (0u64..40).prop_map(Some)],
        window in 0u32..5,
        steps in prop::collection::vec(does(), 1..40),
    ) {
        let mut run = Run::begin(memory(), &[HOST], window);
        let mut cursor = run.cursor(behind.map_or(Pressure::Everything, behind_items));
        let track = run.tracks[0].id;
        let (mut at, mut skipped, mut complete) = (0, 0, None);
        for step in steps {
            match step {
                Does::Writes(n) => {
                    run.tracks[0].step(n);
                    let covered = (run.tracks[0].next - 1) * STEP;
                    run.writer.cover_to(&common::clock(HOST, "host"), Tick(covered));
                }
                Does::Seals => run.tracks[0].writer().seal().expect("sealed"),
                Does::Reads(n, take) => {
                    let mut waits = false;
                    for _ in 0..n {
                        let open = if take { OpenItems::Take } else { OpenItems::Leave };
                        let Some(items) = next(&mut cursor, open) else {
                            waits = true;
                            break;
                        };
                        check_given(&cursor, track, &items, (&mut at, &mut skipped));
                    }
                    let lag = run.lag(0).behind();
                    prop_assert!(!waits || behind.is_none_or(|max| lag <= max.max(1)), "{lag} behind and it waits");
                    check_complete(&cursor, track, at);
                    prop_assert!(cursor.complete_to(track) >= complete, "it goes back");
                    complete = cursor.complete_to(track);
                }
            }
        }
        run.tracks[0].writer().seal().expect("sealed");
        while let Some(items) = next(&mut cursor, OpenItems::Take) {
            check_given(&cursor, track, &items, (&mut at, &mut skipped));
        }
        prop_assert_eq!(at, u64::try_from(run.tracks[0].next).expect("not negative"), "every item written");
        prop_assert_eq!(run.lag(0).skipped, skipped);
        prop_assert!(behind.is_some() || skipped == 0, "nothing is skipped when everything is asked for");
    }
}

/// 4 KiB that no codec makes smaller, others for each `seed` (splitmix64).
fn noise(seed: u64) -> Vec<u8> {
    let word = |i: u64| {
        let z = (seed * 512 + i).wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    (0..512).flat_map(|i| word(i).to_le_bytes()).collect()
}

/// Writes chunks of [ITEMS] items of 4 KiB until the bound has dropped pieces.
fn write_until_dropped(run: &mut Run) {
    const CHUNKS_MAX: usize = 1000;
    let track = &mut run.tracks[0];
    for _ in 0..CHUNKS_MAX {
        for _ in 0..ITEMS {
            let start = Tick(track.next * STEP);
            let payload = noise(track.next.unsigned_abs());
            track.writer().push(start, start, 0, &payload).expect("an item");
            track.next += 1;
        }
        track.writer().seal().expect("sealed");
        if run.store.memory_held().expect("in memory").expect("held").dropped_pieces >= 3 {
            return;
        }
    }
    panic!("the bound never dropped a piece");
}

#[test]
fn items_the_memory_limit_dropped_are_named_and_counted_under_both_policies() {
    for pressure in [Pressure::Everything, behind_items(25)] {
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a memory store");
        let mut run = Run::begin(Arc::new(store), &[HOST], 0);
        let mut cursor = run.cursor(pressure);
        write_until_dropped(&mut run);
        let given = run.drain(&mut cursor, OpenItems::Take);
        let (_, dropped, what) = given[0].clone();
        assert_eq!((dropped.start, what), (0, DROPPED), "{pressure:?}");
        assert!(dropped.end > 0);
        assert!(given.windows(2).all(|two| two[0].1.end == two[1].1.start), "each piece follows the last: {given:?}");
        assert_eq!(given.iter().filter(|g| g.2 == DROPPED).count(), 1, "{pressure:?}");
        let skips = given.iter().filter(|g| g.2 == SKIPPED).count();
        assert_eq!(skips, usize::from(pressure != Pressure::Everything), "{pressure:?}: {given:?}");
        let lag = run.lag(0);
        assert_eq!(lag.dropped, dropped.end);
        assert_eq!((lag.next_item, lag.behind()), (u64::try_from(run.tracks[0].next).expect("not negative"), 0));
    }
}

/// Its last look saw chunks that are gone when it goes on: it gives what it still holds or names them, none in silence.
#[test]
fn chunks_dropped_after_the_look_that_saw_them_are_not_left_out_in_silence() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a memory store");
    let mut run = Run::begin(Arc::new(store), &[HOST], 0);
    run.tracks[0].step_chunk();
    let mut cursor = run.cursor(Pressure::Everything);
    write_until_dropped(&mut run);
    let mut at = 0;
    for (_, items, _) in run.drain(&mut cursor, OpenItems::Take) {
        assert_eq!(items.start, at);
        at = items.end;
    }
    assert_eq!(at, u64::try_from(run.tracks[0].next).expect("not negative"));
}

#[test]
fn a_closed_run_gives_what_is_left_and_then_its_end() {
    let mut run = Run::of(&[HOST, HOST]);
    let mut cursor = run.cursor(Pressure::Everything);
    run.tracks[0].step(4);
    assert_eq!(cursor.end(), None);
    run.close(CloseAs::Closed);
    let given = run.drain(&mut cursor, OpenItems::Leave);
    // a track that has nothing left says so at once
    assert_eq!(given, [(1, 0..0, END), (0, 0..4, CHUNK), (0, 4..4, END)]);
    assert_eq!(cursor.end(), Some(RunEnd::Closed));
    let ended = cursor.poll_next(&mut Context::from_waker(Waker::noop()), OpenItems::Leave);
    assert!(matches!(ended, Poll::Ready(Ok(None))), "{ended:?}");
}

#[test]
fn an_aborted_run_says_why() {
    let mut run = Run::of(&[HOST]);
    let mut cursor = run.cursor(Pressure::Everything);
    run.close(CloseAs::Aborted { why: "no device" });
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 0..0, END)]);
    assert_eq!(cursor.end(), Some(RunEnd::Aborted("no device".into())));
}

/// Writes a chunk to a run of the project at `path` and stops without a close.
fn stopped(path: &Path) -> (RunId, TrackId) {
    let store = Arc::new(Store::open(path, StoreOptions::deterministic()).expect("a store"));
    let mut run = Run::begin(store, &[HOST], 0);
    run.tracks[0].step_chunk();
    (run.writer.id(), run.tracks[0].id)
}

#[test]
fn a_run_whose_writer_stopped_ends_as_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let (run, track) = stopped(&path);
    let store = Arc::new(Store::open(&path, StoreOptions::deterministic()).expect("the run is recovered"));
    let mut cursor = RunCursor::new(store, run, &[(track, 0)], Pressure::Everything).expect("a cursor");
    let given: Vec<&str> = std::iter::from_fn(|| next(&mut cursor, OpenItems::Leave)).map(|i| kind(&i.what)).collect();
    assert_eq!(given, [CHUNK, END]);
    assert_eq!(cursor.end(), Some(RunEnd::Cut));
}

/// Whether its task was woken.
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

#[test]
fn a_writer_whose_thread_panics_ends_the_run_as_cut() {
    let mut run = Run::begin(memory(), &[HOST], 3);
    let mut cursor = run.cursor(Pressure::Everything);
    run.tracks[0].step_chunk();
    // three of these are not final, and no chunk of them comes
    run.tracks[0].step(5);
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut cx = Context::from_waker(&waker);
    let mut given = Vec::new();
    while let Poll::Ready(items) = cursor.poll_next(&mut cx, OpenItems::Leave) {
        let items = items.expect("the cursor reads").expect("the run is written");
        given.push((items.items, kind(&items.what)));
    }
    assert_eq!(given, [(0..10, CHUNK)]);
    assert_eq!(cursor.end(), None);
    let writes = std::thread::spawn(move || {
        let _run = run;
        panic!("the source of the test's run is gone");
    });
    assert!(writes.join().is_err());
    assert!(woken.0.load(Ordering::Acquire), "the drop wakes who waits");
    given.clear();
    while let Some(items) = next(&mut cursor, OpenItems::Leave) {
        given.push((items.items, kind(&items.what)));
    }
    assert_eq!(given, [(10..15, OPEN), (15..15, END)]);
    assert_eq!(cursor.end(), Some(RunEnd::Cut));
}

#[test]
fn a_run_another_store_writes_is_given_as_its_file_grows() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a store");
    let mut run = Run::begin(Arc::new(store), &[HOST], 0);
    run.tracks[0].step_chunk();
    run.store.project().flush().expect("flushed");
    let reads = Arc::new(Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read"));
    let tracks = [(run.tracks[0].id, 0)];
    let mut cursor = RunCursor::new(Arc::clone(&reads), run.writer.id(), &tracks, Pressure::Everything).expect("a cursor");
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 0..10, CHUNK)]);
    assert_eq!(cursor.end(), None, "it is written still");
    run.tracks[0].step_chunk();
    run.store.project().flush().expect("flushed");
    reads.refresh().expect("refreshed");
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 10..20, CHUNK)]);
    run.close(CloseAs::Closed);
    reads.refresh().expect("refreshed");
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 20..20, END)]);
    assert_eq!(cursor.end(), Some(RunEnd::Closed));
}

crate::common::on_both_layouts! {
fn tracks_in_stream_files_of_their_own_are_given_too() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("a store");
    let Run { store, mut writer, .. } = Run::begin(Arc::new(store), &[], 0);
    let def = common::track(1, 1, "packets", "a", EventsDef { ends: Ends::Spans, flags: true });
    let options = EventsOptions { window: Some(0), chain: crate::common::own_events() };
    let mut events = writer.add_events_track_with(&def, options).expect("a track");
    let codec = default_codec(ElementDesc::of(Element::I32));
    let mut samples = writer.add_series_track(&voltage(), Tick(0), Some(codec), crate::common::own_series()).expect("a series");
    let (packets, volts) = (id(&def), id(&voltage()));
    // made before the first chunk of either file
    let mut cursor = RunCursor::new(Arc::clone(&store), writer.id(), &[(packets, 0), (volts, 0)], Pressure::Everything).expect("a cursor");
    for sealed in [true, false] {
        events.push(Tick(100), Tick(900), 1, b"long").expect("a span");
        samples.push_samples(&[1_i32, 2]).expect("samples");
        if sealed {
            events.seal().expect("sealed");
            samples.seal().expect("sealed");
        }
    }
    let mut given = Vec::new();
    while let Some(items) = next(&mut cursor, OpenItems::Take) {
        given.push((items.track == volts, items.items, kind(&items.what)));
    }
    given.sort_by_key(|(series, items, _)| (*series, items.start));
    assert_eq!(given, [(false, 0..1, CHUNK), (false, 1..2, OPEN), (true, 0..2, CHUNK), (true, 2..4, OPEN)]);
    drop((events, samples));
    writer.close(CloseAs::Closed).expect("the run closes");
    let ends = std::iter::from_fn(|| next(&mut cursor, OpenItems::Take)).map(|i| kind(&i.what));
    assert_eq!(ends.collect::<Vec<_>>(), [END, END]);
}
}

#[test]
fn an_item_with_a_length_is_in_order_and_complete_by_its_start() {
    let Run { store, mut writer, .. } = Run::of(&[]);
    let spans = common::track(1, 1, "spans", "a", EventsDef { ends: Ends::Spans, flags: false });
    let instants = common::track(2, 1, "instants", "a", EventsDef::INSTANTS);
    let options = EventsOptions { window: Some(0), ..EventsOptions::default() };
    let mut long = writer.add_events_track_with(&spans, options).expect("a track");
    let mut short = writer.add_events_track_with(&instants, options).expect("a track");
    long.push(Tick(10), Tick(500), 0, b"long").expect("a span");
    long.seal().expect("sealed");
    short.push(Tick(20), Tick(20), 0, b"x").expect("an item");
    short.seal().expect("sealed");
    long.push(Tick(30), Tick(40), 0, b"next").expect("a span");
    let tracks = [(id(&instants), 0), (id(&spans), 0)];
    let mut cursor = RunCursor::new(store, writer.id(), &tracks, Pressure::Everything).expect("a cursor");
    let mut given = Vec::new();
    let mut lengths = Vec::new();
    while let Some(items) = next(&mut cursor, OpenItems::Take) {
        given.push((items.track == id(&spans), kind(&items.what)));
        if let CursorHeld::Events(open) = &items.what {
            lengths.extend(open.starts.iter().zip(&open.ends).map(|(start, end)| end - start));
        }
    }
    assert_eq!(given, [(true, CHUNK), (false, CHUNK), (true, OPEN)]);
    assert_eq!(lengths, [10]);
    assert_eq!(
        cursor.complete_to(id(&spans)),
        Some(Tick(30)),
        "one that starts before the end of the last may come"
    );
}

#[test]
fn a_push_after_the_writer_was_dropped_is_refused() {
    let (run, series, mut samples) = with_samples(2);
    let Run { store, mut writer, .. } = run;
    let def = common::track(1, 1, "rx", "a", EventsDef::INSTANTS);
    let mut events = writer
        .add_events_track_with(&def, EventsOptions { window: Some(0), ..EventsOptions::default() })
        .expect("a track");
    events.push(Tick(20), Tick(20), 0, b"x").expect("an item");
    // it goes to the backfill run
    events.push(Tick(10), Tick(10), 0, b"late").expect("a late item");
    let tracks = [(id(&def), 0), (series, 0)];
    let mut cursor = RunCursor::new(Arc::clone(&store), writer.id(), &tracks, Pressure::Everything).expect("a cursor");
    drop(writer);
    let closed = |pushed: Result<(), StoreError>| assert!(matches!(pushed, Err(StoreError::Refused(Refused::Closed))), "{pushed:?}");
    closed(events.push(Tick(30), Tick(30), 0, b"y"));
    closed(events.push(Tick(5), Tick(5), 0, b"late too"));
    closed(samples.push_samples(&[1_i32]));
    let mut given = Vec::new();
    while let Some(items) = next(&mut cursor, OpenItems::Leave) {
        given.push((items.track == series, items.items, kind(&items.what)));
    }
    given.sort_by_key(|(series, items, _)| (*series, items.end));
    assert_eq!(given, [(false, 0..1, OPEN), (false, 1..1, END), (true, 0..2, OPEN), (true, 2..2, END)]);
    assert_eq!(cursor.late_items(id(&def)), Some(1));
}

crate::common::on_both_layouts! {
fn a_track_whose_file_is_gone_is_refused_by_its_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("a store");
    let mut run = Run::begin(Arc::new(store), &[HOST], 0);
    let def = common::track(9, 1, "own", "a", EventsDef::INSTANTS);
    let options = EventsOptions { window: Some(0), chain: crate::common::own_events() };
    let writer = run.writer.add_events_track_with(&def, options).expect("a track");
    let file = common::stream_path(root.path(), run.writer.id(), id(&def));
    std::fs::remove_file(&file).expect("lose the stream file");
    // one of a track that is nowhere is looked for where a stream file is
    let file = eventfull_store::layout::stream_file(
        &eventfull_store::layout::files_dir(&common::project_path(root.path())),
        run.writer.id(),
        id(&def),
    );
    let cursor = |track| RunCursor::new(Arc::clone(&run.store), run.writer.id(), &[(track, 0)], Pressure::Everything);
    let refused = cursor(id(&def));
    assert!(
        matches!(&refused, Err(StoreError::Runs(RunRefused::NotWhole { path, .. })) if *path == file),
        "{refused:?}"
    );
    assert!(cursor(run.tracks[0].id).is_ok(), "the other track is in the project file");
    drop(writer);
}
}

crate::common::on_both_layouts! {
/// The stream file is put back as it was before the chunk, as after a loss of power.
fn items_whose_chunk_is_lost_are_named_as_missing_once_the_writer_went() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("a store");
    let mut run = Run::begin(Arc::new(store), &[], 0);
    let def = common::track(1, 1, "own", "a", EventsDef::INSTANTS);
    let options = EventsOptions { window: Some(0), chain: crate::common::own_events() };
    let writer = run.writer.add_events_track_with(&def, options).expect("a track");
    let file = common::stream_path(root.path(), run.writer.id(), id(&def));
    let before = root.path().join("before.wwt");
    std::fs::copy(&file, &before).expect("the file with its definitions alone");
    run.tracks.push(Track { id: id(&def), writer: Some(writer), next: 0 });
    run.tracks[0].step_chunk();
    run.tracks[0].step(3);
    // the writer goes on in the file it holds, which has no name now
    std::fs::rename(&before, &file).expect("lose the chunk");
    let mut cursor = run.cursor(Pressure::Everything);
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), NOTHING, "the writer may still say more");
    let (tracks, store, writer) = (std::mem::take(&mut run.tracks), run.store, run.writer);
    drop(writer);
    let mut given = Vec::new();
    while let Some(items) = next(&mut cursor, OpenItems::Leave) {
        given.push((items.items, kind(&items.what)));
    }
    assert_eq!(given, [(0..10, "missing"), (10..13, OPEN), (13..13, END)]);
    drop((tracks, store));
}
}

/// The cursor saw the end of the run in the process that wrote it; the files still have none.
#[test]
fn a_run_ended_by_a_dropped_writer_is_recovered_as_before() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = Arc::new(Store::open(&path, StoreOptions::deterministic()).expect("a store"));
    let mut run = Run::begin(Arc::clone(&store), &[HOST], 0);
    run.tracks[0].step_chunk();
    let (id, mut cursor) = (run.writer.id(), run.cursor(Pressure::Everything));
    drop(run);
    let given: Vec<&str> = std::iter::from_fn(|| next(&mut cursor, OpenItems::Leave)).map(|i| kind(&i.what)).collect();
    assert_eq!((given, cursor.end()), (vec![CHUNK, END], Some(RunEnd::Cut)));
    assert_eq!(store.project().state().runs[&id].closes, 0, "nothing is written of the end");
    drop((cursor, store));
    let store = Store::open(&path, StoreOptions::deterministic()).expect("the run is recovered");
    assert!(store.project().state().runs[&id].recovered);
}

#[test]
fn late_items_are_counted_up_to_the_close_and_not_given() {
    let mut run = Run::of(&[HOST]);
    run.tracks[0].push(&[100]);
    let mut cursor = run.cursor(Pressure::Everything);
    assert_eq!(cursor.late_items(run.tracks[0].id), Some(0));
    run.tracks[0].push(&[50]);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 0..1, OPEN)]);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), NOTHING);
    assert_eq!(cursor.late_items(run.tracks[0].id), Some(1));
    // after its last look at the writer
    run.tracks[0].push(&[60]);
    run.close(CloseAs::Closed);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 1..1, END)]);
    assert_eq!(cursor.late_items(run.tracks[0].id), Some(2));
    assert_eq!(cursor.late_items(TrackId(1)), None, "a track it does not read");
}

/// A feed whose link broke makes a new cursor when it goes on, perhaps after the run closed or in another process: it
/// says no less than the one before.
#[test]
fn late_items_are_counted_by_a_cursor_made_after_the_writer_went() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = Arc::new(Store::open(&path, StoreOptions::deterministic()).expect("a store"));
    let mut run = Run::begin(store, &[HOST, HOST], 0);
    let track = run.tracks[0].id;
    run.tracks[0].push(&[100, 10, 20, 30]);
    run.tracks[1].push(&[100, 40]);
    let mut before = run.cursor(Pressure::Everything);
    assert_eq!(run.drain(&mut before, OpenItems::Take), [(0, 0..1, OPEN), (1, 0..1, OPEN)]);
    assert_eq!(before.late_items(track), Some(3));
    drop(before);
    run.tracks[0].push(&[11, 21, 31, 41, 51]);
    let id = run.writer.id();
    let tracks = [(track, 1), (run.tracks[1].id, 1)];
    run.close(CloseAs::Closed);
    let late = |store: &Arc<Store>| {
        let cursor = RunCursor::new(Arc::clone(store), id, &tracks, Pressure::Everything).expect("a cursor");
        tracks.map(|(track, _)| cursor.late_items(track))
    };
    assert_eq!(late(&run.store), [Some(8), Some(1)]);
    drop(run);
    let store = Arc::new(Store::open(&path, StoreOptions::deterministic()).expect("the project again"));
    assert_eq!(late(&store), [Some(8), Some(1)], "in a process that never wrote the run");
}

/// Two writers one after another while a cursor lives: what the first one's items came to counts with the second's.
#[test]
fn a_cursor_goes_on_with_the_writer_that_reopened_its_run() {
    let mut run = Run::of(&[HOST]);
    let track = run.tracks[0].id;
    run.tracks[0].push(&[100, 10, 20]);
    let mut cursor = run.cursor(Pressure::Everything);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 0..1, OPEN)]);
    run.close(CloseAs::Closed);
    let id = run.writer.id();
    let options = RunOptions { window: 0, ..RunOptions::deterministic() };
    run.writer = run.store.reopen(id, options).expect("reopened");
    let number = run.writer.track_number(track).expect("the track in the reopened run");
    run.tracks[0].writer = Some(run.writer.events(number).expect("its handle"));
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), NOTHING);
    assert_eq!(cursor.late_items(track), Some(2), "nothing came late since");
    run.tracks[0].push(&[200, 30]);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 1..2, OPEN)]);
    assert_eq!(cursor.late_items(track), Some(3));
    assert_eq!(cursor.end(), None);
    run.close(CloseAs::Closed);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 2..2, END)]);
    assert_eq!(cursor.late_items(track), Some(3));
}

#[test]
fn a_cursor_that_saw_the_end_does_not_go_on_when_the_run_is_reopened() {
    let mut run = Run::of(&[HOST, HOST]);
    let tracks = [(run.tracks[0].id, 0)];
    run.tracks[0].push(&[10]);
    let mut cursor = run.cursor(Pressure::Everything);
    let mut one = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &tracks, Pressure::Everything).expect("a cursor");
    run.close(CloseAs::Closed);
    // the item it saw open when it was made, then the end of one track of two: the other has not said its end yet
    let first: Vec<_> = (0..2).map(|_| next(&mut cursor, OpenItems::Take).expect("an item or an end")).collect();
    assert_eq!(cursor.end(), Some(RunEnd::Closed));
    assert_eq!(run.drain(&mut one, OpenItems::Take), [(0, 0..1, OPEN), (0, 1..1, END)]);
    let options = RunOptions { window: 0, ..RunOptions::deterministic() };
    run.writer = run.store.reopen(run.writer.id(), options).expect("reopened");
    let number = run.writer.track_number(run.tracks[0].id).expect("the track in the reopened run");
    run.tracks[0].writer = Some(run.writer.events(number).expect("its handle"));
    run.tracks[0].push(&[20]);
    let mut given: Vec<_> = first.iter().map(|items| run.given(items)).collect();
    given.extend(run.drain(&mut cursor, OpenItems::Take));
    given.sort_by_key(|(track, items, what)| (*track, items.start, *what));
    assert_eq!(given, [(0, 0..1, OPEN), (0, 1..1, END), (1, 0..0, END)], "each track ends, and once");
    assert_eq!(run.drain(&mut one, OpenItems::Take), NOTHING);
    assert_eq!((cursor.end(), one.end()), (Some(RunEnd::Closed), Some(RunEnd::Closed)));
    let mut new = run.cursor_from(&[1, 0], Pressure::Everything);
    assert_eq!(run.drain(&mut new, OpenItems::Take), [(0, 1..2, OPEN)], "a new cursor reads on");
    assert_eq!(new.end(), None);
}

/// The bytes of a bundle that no run has by itself.
const BUNDLE: &[u8] = &[7; 64];

#[test]
fn a_definition_added_is_a_change_of_the_run_and_one_held_already_is_none() {
    let mut run = Run::of(&[HOST, DEV]);
    let told = Change::Covered { run: run.writer.id() };
    let mut sub = run.store.subscribe();
    sub.take();
    for (held, step) in [(false, "new"), (true, "held already")] {
        run.writer.add_map(&dev_to_host()).expect("a map");
        assert_eq!(sub.take().contains(&told), !held, "a map {step}");
        run.writer.add_bundle(&ww_self::signature::api_hash(BUNDLE), BUNDLE).expect("a bundle");
        assert_eq!(sub.take().contains(&told), !held, "a bundle {step}");
    }
    let segment = MapSegment::new(Tick(0), None, Tick(700), Ratio64::ONE, 0).expect("a segment");
    run.writer.add_map(&ClockMap::new(DEV, HOST, vec![segment]).expect("a map")).expect("a map");
    assert!(sub.take().contains(&told), "another map between the two");
    run.writer.add_clock(&common::clock(ClockKey(77), "third")).expect("a clock");
    assert!(sub.take().contains(&told), "a clock");
}

#[test]
fn a_definition_added_wakes_a_cursor_that_waits_and_is_counted() {
    let mut run = Run::of(&[HOST, DEV]);
    let mut cursor = run.cursor(Pressure::Everything);
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let grew = |cursor: &mut RunCursor, what: &str, woke: bool| {
        assert_eq!(woken.0.swap(false, Ordering::AcqRel), woke, "{what}");
        let before = cursor.definitions();
        assert!(cursor.poll_next(&mut Context::from_waker(&waker), OpenItems::Take).is_pending());
        cursor.definitions() > before
    };
    grew(&mut cursor, "the first poll", false);
    run.writer.add_clock(&common::clock(ClockKey(77), "third")).expect("a clock");
    assert!(grew(&mut cursor, "a clock", true));
    run.writer.add_map(&dev_to_host()).expect("a map");
    assert!(grew(&mut cursor, "a map", true));
    run.writer.add_bundle(&ww_self::signature::api_hash(BUNDLE), BUNDLE).expect("a bundle");
    assert!(grew(&mut cursor, "a bundle", true));
    assert!(!grew(&mut cursor, "nothing", false));
    run.writer.add_bundle(&ww_self::signature::api_hash(BUNDLE), BUNDLE).expect("held already");
    assert!(!grew(&mut cursor, "a bundle held already", false));
    let live = cursor.definitions();
    run.close(CloseAs::Closed);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 0..0, END), (1, 0..0, END)]);
    assert!(cursor.definitions() >= live, "it does not go back at the close");
    let closed = run.cursor(Pressure::Everything);
    assert!(closed.definitions() > 0, "a closed run has them too");
}

#[test]
fn an_item_is_given_once_it_is_final() {
    let mut run = Run::begin(memory(), &[HOST], 3);
    let mut cursor = run.cursor(Pressure::Everything);
    run.tracks[0].push(&[10, 20, 30]);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), NOTHING);
    run.tracks[0].push(&[40, 15]);
    // 15 went before 20, and three items after it are there
    let items = next(&mut cursor, OpenItems::Take).expect("two are final");
    let CursorHeld::Events(open) = items.what else {
        panic!("they are open")
    };
    assert_eq!((items.items, open.starts), (0..2, vec![10, 15]));
    assert_eq!(cursor.final_items(run.tracks[0].id).expect("read"), Some(2));
}

#[test]
fn a_cursor_goes_on_within_a_chunk() {
    let mut run = Run::of(&[HOST]);
    run.tracks[0].step_chunk();
    run.tracks[0].step_chunk();
    let mut cursor = run.cursor_from(&[5], Pressure::Everything);
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), [(0, 5..10, CHUNK), (0, 10..20, CHUNK)]);
}

#[test]
fn a_track_the_run_does_not_have_is_refused() {
    let run = Run::of(&[HOST]);
    let cursor = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &[(TrackId(1), 0)], Pressure::Everything);
    assert!(matches!(cursor, Err(StoreError::Refused(Refused::UnknownTrackId { id: TrackId(1) }))), "{cursor:?}");
}

#[test]
fn a_track_named_twice_is_refused() {
    let run = Run::of(&[HOST, HOST]);
    let tracks = [(run.tracks[1].id, 0), (run.tracks[0].id, 0), (run.tracks[1].id, 5)];
    let held = run.store.read_run(run.writer.id()).expect("the run reads");
    let def = held.chain_of(run.tracks[1].id).described().track_by_id(run.tracks[1].id);
    let twice = def.expect("the track in the files").number.get();
    let cursor = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &tracks, Pressure::Everything);
    assert!(
        matches!(cursor, Err(StoreError::Refused(Refused::TrackHeld { number })) if number == twice),
        "track {twice} of the files: {cursor:?}"
    );
    assert_eq!(run.store.readers(), []);
}

#[test]
fn a_state_track_is_refused() {
    let mut run = Run::of(&[HOST]);
    let def = common::state_track();
    let state = run.writer.add_events_track(&def).expect("a state track");
    let tracks = [(run.tracks[0].id, 0), (common::state_id(), 0)];
    let cursor = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &tracks, Pressure::Everything);
    assert!(matches!(cursor, Err(StoreError::Refused(Refused::WrongKind { .. }))), "{cursor:?}");
    assert_eq!(run.store.readers(), []);
    drop(state);
}

#[test]
fn a_track_is_complete_to_what_is_given_and_what_the_writer_covered() {
    let mut run = Run::of(&[HOST]);
    let host = common::clock(HOST, "host");
    let track = run.tracks[0].id;
    let mut cursor = run.cursor(Pressure::Everything);
    assert_eq!(cursor.complete_to(track), None, "nothing is known");
    run.writer.cover_to(&host, Tick(100));
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), NOTHING);
    assert_eq!(cursor.complete_to(track), Some(Tick(100)), "a quiet track goes on with its writer");
    run.tracks[0].push(&[150, 160]);
    run.writer.cover_to(&host, Tick(500));
    assert_eq!(run.drain(&mut cursor, OpenItems::Leave), NOTHING);
    assert_eq!(cursor.complete_to(track), Some(Tick(150)), "the item at 150 is still to be given");
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 0..2, OPEN)]);
    assert_eq!(cursor.complete_to(track), Some(Tick(500)));
    run.tracks[0].push(&[600]);
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), [(0, 2..3, OPEN)]);
    assert_eq!(cursor.complete_to(track), Some(Tick(600)), "nothing earlier than the newest is of this run");
}

#[test]
fn a_track_is_not_complete_past_an_item_that_is_not_final() {
    let mut run = Run::begin(memory(), &[HOST], 3);
    let track = run.tracks[0].id;
    let mut cursor = run.cursor(Pressure::Everything);
    run.tracks[0].push(&[10, 20]);
    run.writer.cover_to(&common::clock(HOST, "host"), Tick(500));
    assert_eq!(run.drain(&mut cursor, OpenItems::Take), NOTHING);
    assert_eq!(cursor.complete_to(track), Some(Tick(10)));
}

#[test]
fn a_backfill_run_is_never_complete_before_its_end() {
    let mut run = Run::of(&[HOST]);
    run.tracks[0].push(&[100, 50, 20, 70]);
    let track = run.tracks[0].id;
    let backfill = run.close(CloseAs::Closed).backfill.expect("items came late").id;
    let mut cursor = RunCursor::new(Arc::clone(&run.store), backfill, &[(track, 0)], Pressure::Everything).expect("a cursor");
    let mut items = 0;
    while let Some(given) = next(&mut cursor, OpenItems::Leave) {
        items = given.items.end;
        assert_eq!(cursor.complete_to(track), None);
    }
    assert_eq!(items, 3);
}

#[test]
fn a_store_lists_its_cursors_for_as_long_as_they_are_there() {
    let run = Run::of(&[HOST]);
    assert_eq!(run.store.readers(), []);
    let cursor = run.cursor(behind_items(5));
    let readers = run.store.readers();
    assert_eq!(readers.len(), 1);
    assert_eq!((readers[0].run, readers[0].pressure), (run.writer.id(), behind_items(5)));
    drop(cursor);
    assert_eq!(run.store.readers(), []);
}

/// Nobody polls the cursor after it is made, and the list still tells how far behind it is.
#[test]
fn the_list_shows_a_stuck_cursor_falling_behind() {
    let mut run = Run::of(&[HOST]);
    let cursor = run.cursor(Pressure::Everything);
    assert_eq!(run.lag(0).behind(), 0);
    run.tracks[0].step_chunk();
    assert_eq!(run.lag(0).behind(), 10);
    run.tracks[0].step(4);
    let lag = run.lag(0);
    assert_eq!((lag.next_item, lag.final_items, lag.behind()), (0, 14, 14));
    drop(cursor);
}

#[test]
fn a_stuck_cursor_is_as_far_behind_once_its_run_is_closed() {
    let mut run = Run::of(&[HOST]);
    let def = voltage();
    let codec = default_codec(ElementDesc::of(Element::I32));
    let mut samples = run.writer.add_series_track(&def, Tick(0), Some(codec), SeriesChain::Shared).expect("a series");
    let tracks = [(run.tracks[0].id, 0), (id(&def), 0)];
    let cursor = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &tracks, Pressure::Everything).expect("a cursor");
    run.tracks[0].step(4);
    samples.push_samples(&[1_i32; 30]).expect("samples");
    samples.seal().expect("sealed");
    let behind = |run: &Run| [run.lag(0).behind(), run.lag(1).behind()];
    assert_eq!(behind(&run), [4, 30], "all sealed or open, nothing read");
    drop(samples);
    run.tracks[0].writer = None;
    run.writer.close(CloseAs::Closed).expect("closed");
    assert_eq!(behind(&run), [4, 30], "the run is closed, nothing read");
    drop(cursor);
}

#[test]
fn every_item_of_a_run_whose_writer_went_counts_as_final() {
    let mut run = Run::begin(memory(), &[HOST], 3);
    let cursor = run.cursor(Pressure::Everything);
    run.tracks[0].step(5);
    assert_eq!(run.lag(0).behind(), 2, "three may still move");
    let Run { store, writer, tracks } = run;
    drop(writer);
    assert_eq!(store.readers()[0].tracks[0].behind(), 5);
    drop((cursor, tracks));
}

/// Items the writer of the tests below pushes.
const PUSHES: i64 = 20_000;

/// Allocations and nanoseconds per item of a writer whose run is read by nobody, or by a cursor that is stuck.
fn cost_of_writing(stuck: Option<Pressure>) -> ((u64, u64), u128) {
    let mut run = Run::of(&[HOST]);
    let cursor = stuck.map(|pressure| run.cursor(pressure));
    // the first push tells the cursor that something changed; nothing is told until it looks
    run.tracks[0].step_chunk();
    let (before, began) = (crate::alloc::counts(), Instant::now());
    for start in 100..100 + PUSHES {
        run.tracks[0].writer().push(Tick(start * STEP), Tick(start * STEP), 0, &[1; 16]).expect("an item");
    }
    let (took, after) = (began.elapsed(), crate::alloc::counts());
    drop(cursor);
    ((after.0 - before.0, after.1 - before.1), took.as_nanos() / u128::from(PUSHES.unsigned_abs()))
}

#[test]
fn a_stuck_cursor_makes_its_writer_allocate_nothing_more() {
    let (alone, _) = cost_of_writing(None);
    for pressure in [Pressure::Everything, behind_items(5)] {
        assert_eq!(cost_of_writing(Some(pressure)).0, alone, "allocations and their bytes, {pressure:?}");
    }
}

/// Allocations of a writer of a series (`series`) or an events track whose items a cursor over it took a copy of and
/// left open before it got stuck, or that nobody reads.
fn cost_beside_items_left_open(stuck: Option<Pressure>, series: bool) -> (u64, u64) {
    const PUSHES: i64 = 1000;
    let (mut run, samples_id, mut samples) = with_samples(3);
    let def = common::track(1, 1, "rx", "a", EventsDef::INSTANTS);
    let options = EventsOptions { window: Some(0), ..EventsOptions::default() };
    let mut events = run.writer.add_events_track_with(&def, options).expect("a track");
    let mut push = |n: i64| {
        if series {
            samples.push_samples(&[1_i32]).expect("a sample");
        } else {
            events.push(Tick(n), Tick(n), 0, &[1; 16]).expect("an item");
        }
    };
    (0..3).for_each(&mut push);
    let track = if series { samples_id } else { id(&def) };
    let cursor = stuck.map(|pressure| {
        let store = Arc::clone(&run.store);
        let mut cursor = RunCursor::new(store, run.writer.id(), &[(track, 0)], pressure).expect("a cursor");
        assert!(next(&mut cursor, OpenItems::Leave).is_none(), "no chunk is sealed");
        assert!(cursor.has_open(), "it holds what lies open");
        cursor
    });
    // the first push tells the cursor that something changed; nothing is told until it looks
    push(3);
    let before = crate::alloc::counts();
    (4..4 + PUSHES).for_each(&mut push);
    let after = crate::alloc::counts();
    drop(cursor);
    (after.0 - before.0, after.1 - before.1)
}

#[test]
fn a_cursor_stuck_on_items_left_open_makes_its_writer_allocate_nothing_more() {
    for series in [false, true] {
        let alone = cost_beside_items_left_open(None, series);
        for pressure in [Pressure::Everything, behind_items(10)] {
            let beside = cost_beside_items_left_open(Some(pressure), series);
            assert_eq!(beside, alone, "allocations and their bytes, {pressure:?}, a series: {series}");
        }
    }
}

/// Bytes a cursor over the first of two series allocates in one poll that finds nothing to give, after its own series
/// got a sample if `own`, else after another run got an item; `open` samples lie open in each series.
fn bytes_of_a_poll(open: [i32; 2], own: bool) -> u64 {
    let (mut run, first, mut samples) = with_samples(open[0]);
    let codec = default_codec(ElementDesc::of(Element::I32));
    let mut unread = run
        .writer
        .add_series_track(&other_series(), Tick(0), Some(codec), SeriesChain::Shared)
        .expect("a series");
    if open[1] > 0 {
        unread.push_samples(&(0..open[1]).collect::<Vec<i32>>()).expect("samples");
    }
    let mut elsewhere = run.store.begin_run(&common::run_record(2), RunOptions::deterministic()).expect("another run");
    elsewhere.add_clock(&common::clock(HOST, "host")).expect("a clock");
    let mut item = elsewhere.add_events_track(&common::track(1, 1, "far", "a", EventsDef::INSTANTS)).expect("a track");
    let mut cursor = RunCursor::new(Arc::clone(&run.store), run.writer.id(), &[(first, 0)], Pressure::Everything).expect("a cursor");
    assert_eq!(std::iter::from_fn(|| next(&mut cursor, OpenItems::Leave)).count(), 0, "nothing is sealed");
    if own {
        samples.push_samples(&[1_i32]).expect("a sample");
    } else {
        item.push(Tick(1), Tick(1), 0, b"x").expect("an item");
    }
    let before = crate::alloc::counts().1;
    assert!(next(&mut cursor, OpenItems::Leave).is_none());
    crate::alloc::counts().1 - before
}

/// A second series of a run beside [voltage].
fn other_series() -> ww_tape::TrackDefOwned {
    let shape = ww_tape::SampleShape::scalar(ElementDesc::of(Element::I32));
    let period = Ratio64::new(1000, 1).expect("positive");
    crate::series::series_track(20, 1, "adc.other", shape, period, exact_units::Magnitude::ONE)
}

/// Samples [bytes_of_a_poll] leaves open, and the bytes a copy of them takes at least.
const MANY: i32 = 4000;
const MANY_BYTES: u64 = 16_000;

/// A look copies the samples that lie open, so how much a poll allocates tells whether it looked.
#[test]
fn what_another_run_gets_makes_a_cursor_look_at_nothing() {
    let (few, many) = (bytes_of_a_poll([1, 0], false), bytes_of_a_poll([MANY, 0], false));
    assert!(many < few + MANY_BYTES / 2, "{few} bytes with 1 sample open, {many} with {MANY}");
    let looked = bytes_of_a_poll([MANY, 0], true);
    assert!(looked >= MANY_BYTES, "its own run makes it look: {looked} bytes");
}

#[test]
fn a_cursor_takes_no_open_samples_of_a_series_it_does_not_read() {
    let (few, many) = (bytes_of_a_poll([1, 0], true), bytes_of_a_poll([1, MANY], true));
    assert!(many < few + MANY_BYTES / 2, "{few} bytes without samples in the other series, {many} with {MANY}");
}

/// The time a push takes beside a stuck cursor and without one: read it, it decides nothing.
#[test]
#[ignore = "FEED-4: a measurement, run it in a release build with --no-capture"]
fn measure_what_a_stuck_cursor_costs_its_writer() {
    const ROUNDS: usize = 20;
    let least = |stuck| (0..ROUNDS).map(|_| cost_of_writing(stuck).1).min().expect("rounds");
    let (alone, stuck) = (least(None), least(Some(Pressure::Everything)));
    println!("{PUSHES} pushes, least of {ROUNDS} rounds: {alone} ns each without a cursor, {stuck} ns with one that is stuck");
}

/// What a cursor over the pruned series, the pruned events and the whole notes of a run gives, each from an item.
fn over_pruned(store: &Arc<Store>, run: RunId, from: [u64; 3]) -> Vec<(TrackId, Range<u64>, &'static str)> {
    let ids = [id(&prune::volts()), id(&prune::packets()), id(&prune::notes())];
    let tracks: Vec<(TrackId, u64)> = ids.into_iter().zip(from).collect();
    let mut cursor = RunCursor::new(Arc::clone(store), run, &tracks, Pressure::Everything).expect("a cursor over a pruned track");
    std::iter::from_fn(|| next(&mut cursor, OpenItems::Leave))
        .map(|i| (i.track, i.items.clone(), kind(&i.what)))
        .collect()
}

crate::common::on_both_layouts! {
fn the_items_of_a_pruned_track_are_named_and_the_others_come() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Arc::new(Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("a store"));
    let run = prune::write(&store, 1);
    let [volts, packets, notes] = [id(&prune::volts()), id(&prune::packets()), id(&prune::notes())];
    store.prune_track(run, volts).expect("pruned");
    store.prune_track(run, packets).expect("pruned");
    for (from, left) in [([0; 3], [0..20_000, 0..3_000]), ([5_001, 7, 0], [5_001..20_000, 7..3_000])] {
        let given = over_pruned(&store, run, from);
        let of = |track| given.iter().filter(|g| g.0 == track).map(|g| (g.1.clone(), g.2)).collect::<Vec<_>>();
        assert_eq!(of(volts), [(left[0].clone(), "pruned"), (20_000..20_000, END)]);
        assert_eq!(of(packets), [(left[1].clone(), "pruned"), (3_000..3_000, END)]);
        assert_eq!(of(notes).iter().filter(|(_, what)| *what == CHUNK).map(|(i, _)| i.end - i.start).sum::<u64>(), 100);
    }
    let ended = over_pruned(&store, run, [20_000, 3_000, 100]);
    assert!(ended.iter().all(|(.., what)| *what == END), "nothing of it is left to name: {ended:?}");
}
}
