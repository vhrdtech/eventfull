//! Frames recorded into a run lent to the recorder and read back: the tracks appear with the values the frames had,
//! off declares nothing, and warm frames stay within the cost bound. Time, memory and store times come from a manual host unless a test is about
//! the system's.

use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunRecordOwned, TrackId};
use eventfull_selfperf::host::{ManualHost, SystemHost};
use eventfull_selfperf::tracks::{FRAME, HITCH, INGEST, MEMORY, SERIES, STORE};
use eventfull_selfperf::{
    BYTES_PER_FRAME_MAX, Frame, HITCH_CPU, HITCH_LATE, Hitch, LANE_NAME_BYTES_MAX, LaneCost, SelfPerf, SelfPerfError, Settings, Tracks,
    WARM_ALLOCATIONS_MAX,
};
use eventfull_store::{
    ChainReader, CloseAs, EventItem, MemoryBound, MemoryChain, ProjectOptions, ReadMode, ReadTimes, Refused, RunFile, RunOptions,
    StoreError, counts_read_times,
};
use eventfull_time::{Tick, Ticks};
use exact_units::{Micros, Millis, Nanos};
use ww_version::{FullVersionOwned, VersionOwned};

const MS: i64 = 1_000_000;

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "selfperf-test".into(),
            version: FullVersionOwned::new("eventfull_selfperf".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// No sync, no lineage, nonce 0: the same frames give the same bytes.
fn options() -> RunOptions {
    RunOptions {
        nonce: 0,
        lineage: None,
        live_log: None,
        sync: ww_tape::SyncPolicy::None,
        // every close writes a fact with its wall time
        wall: eventfull_store::WallClock::Fixed(0),
        ..RunOptions::live()
    }
}

/// A run in memory at the default bound, as an app lends the recorder.
fn memory_run() -> RunFile {
    RunFile::memory(ProjectOptions::deterministic(), MemoryBound::default(), &record(), options()).expect("a run in memory")
}

/// A manual host at tick 0 whose clock moves 7 µs at each reading, resident set 1 MiB.
fn manual() -> Arc<ManualHost> {
    let h = ManualHost::new(Tick(0));
    h.step(Ticks(7_000));
    h.set_resident(Some(1 << 20));
    Arc::new(h)
}

/// A recorder of `settings` attached to a run in memory, reading `host`.
fn recorder(settings: &Settings, host: Arc<ManualHost>) -> (RunFile, SelfPerf) {
    let mut run = memory_run();
    let perf = SelfPerf::attach(&mut run, settings, host).expect("attach");
    (run, perf)
}

/// Frame `i` of a 60 Hz app whose UI pass takes `cpu_ms`, from tick `base`.
fn frame(base: i64, i: i64, cpu_ms: i64, items: u64) -> Frame<'static> {
    let start = base + i * 16 * MS;
    Frame {
        start: Tick(start),
        end: Tick(start + cpu_ms * MS),
        continuous: true,
        layout: Nanos::new(2 * MS as u64),
        caches_bytes: 4096,
        group_sums_bytes: 512,
        ingested_items: items,
        slowest_lane: Some(LaneCost { name: "phase.current", time: Nanos::new(3 * MS as u64) }),
    }
}

/// The run read back after the recorder closed, and the recorder's tracks.
struct Read {
    r: ChainReader<MemoryChain>,
    tracks: Tracks,
}

impl Read {
    fn track(&self, label: &str) -> TrackId {
        let t = self.tracks;
        match label {
            HITCH => t.hitch,
            l => *t.series().get(SERIES.iter().position(|s| *s == l).expect("a series label")).expect("four series"),
        }
    }

    fn samples<T: ww_tape::Sample>(&self, label: &str) -> Vec<T> {
        let read = self.r.samples::<T>(self.track(label), None).expect("samples");
        assert!(read.stopped.is_none(), "{label} reads to its end");
        read.runs.into_iter().flat_map(|run| run.values).collect()
    }

    /// The stretches of series `label`: each one's first tick and samples, the grid a millisecond.
    fn stretches(&self, label: &str) -> Vec<(i64, u64)> {
        let (timeline, damage) = self.r.series_timeline(self.track(label)).expect("timeline");
        assert!(damage.is_empty(), "{damage:?}");
        let ms = |items: u64| i64::try_from(items).expect("a few samples") * MS;
        timeline
            .stretches()
            .iter()
            .map(|s| (s.grid.grid_tick + ms(s.first_item.get() - s.grid.grid_index), s.end_item.get() - s.first_item.get()))
            .collect()
    }

    fn hitches(&self) -> Vec<EventItem> {
        self.r.items(self.tracks.hitch, None).expect("hitches").items
    }
}

/// Closes `perf`, reads `run` through its memory chain, then finishes the run as the app does.
fn close_and_read((run, mut perf): (RunFile, SelfPerf)) -> Read {
    let tracks = perf.tracks().expect("attached");
    perf.close().expect("close");
    assert!(!perf.is_on(), "closed");
    let r = ChainReader::open_as(run.memory_chain().expect("listed").expect("in memory"), ReadMode::Prefix, run.owner()).expect("open");
    run.close(CloseAs::Closed).expect("the handles were given back: the app finishes the run");
    Read { r, tracks }
}

/// 100 frames of 4 ms each 16 ms, one of 40 ms among them: every series holds a point a millisecond from the first
/// frame's start to the last one's end; a frame's points hold its values, the points after it up to the next frame
/// still hold them, and the long frame is one hitch naming its lane.
#[test]
fn tracks_appear_and_read_back() {
    let (run, mut perf) = recorder(&Settings::default(), manual());
    let base = 1000 * MS;
    for i in 0..100 {
        let cpu = if i == 50 { 40 } else { 4 };
        perf.frame(&frame(base, i, cpu, 16)).expect("frame");
    }
    let r = close_and_read((run, perf));

    let points = (99 * 16 + 4) as usize + 1;
    let frame = r.samples::<f32>(FRAME);
    assert_eq!(frame.len(), points * 4, "a point a millisecond, four channels");
    let at = |ms: usize| &frame[ms * 4..ms * 4 + 4];
    assert_eq!(at(0), [4.0, 0.0, 2.0, 0.0], "the first frame: cpu, no interval, layout, no recorder time yet");
    assert_eq!(at(10), [4.0, 0.0, 2.0, 0.0], "a point after the first frame holds it");
    assert_eq!(
        at(20),
        [4.0, 16.0, 2.0, 0.007],
        "the second frame: its interval and the recorder's 7 us on the first"
    );
    assert_eq!(at(50 * 16 + 20)[0], 40.0, "the long frame's points hold its 40 ms");
    assert_eq!(STORE, "selfperf.store");
    assert_eq!(r.samples::<f32>(STORE).len(), points * 2, "two channels");
    let memory = r.samples::<u64>(MEMORY);
    assert_eq!(memory.len(), points * 3);
    assert_eq!(memory[..3], [1 << 20, 4096, 512], "resident, caches and group sums as the host and the frame said");
    let ingest = r.samples::<f32>(INGEST);
    assert_eq!(ingest.len(), points);
    assert_eq!(ingest[100], 1000.0, "16 items over 16 ms");
    one_hitch_at(&r, base + 50 * 16 * MS);
}

/// `r` holds one hitch, a 40 ms frame from `start` naming its lane.
fn one_hitch_at(r: &Read, start: i64) {
    let hitches = r.hitches();
    assert_eq!(hitches.len(), 1, "one frame over budget");
    let h = &hitches[0];
    assert_eq!((h.start, h.end, h.flags), (start, start + 40 * MS, HITCH_CPU));
    let p = Hitch::decode(&h.payload).expect("a hitch payload");
    assert_eq!(
        (p.cpu, p.interval, p.lane_time, p.lane),
        (Nanos::new(40 * MS as u64), Nanos::new(16 * MS as u64), Nanos::new(3 * MS as u64), "phase.current")
    );
}

/// The store's read and parse times since the frame before go to their own channels of the store track.
#[test]
fn store_times_go_to_their_channels() {
    let host = manual();
    let (run, mut perf) = recorder(&Settings::default(), Arc::clone(&host));
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    host.add_read_times(ReadTimes {
        read_time: Nanos::new(2 * MS as u64),
        parse_time: Nanos::new(5 * MS as u64),
        ..ReadTimes::default()
    });
    perf.frame(&frame(0, 1, 4, 0)).expect("frame");
    let r = close_and_read((run, perf));
    let store = r.samples::<f32>(STORE);
    assert_eq!(store[..2], [0.0, 0.0], "nothing read during the first frame");
    assert_eq!(store[16 * 2..16 * 2 + 2], [2.0, 5.0], "read, then parse, ms");
}

/// The same frames on the same host clock give the same run, byte for byte; the recorder takes a run in a folder as
/// it takes one in memory.
#[test]
fn the_same_frames_give_the_same_bytes() {
    let run = || {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("run.wwt");
        let mut run = RunFile::create(&path, ProjectOptions::deterministic(), &record(), options()).expect("a run in a file");
        let mut perf = SelfPerf::attach(&mut run, &Settings::default(), manual()).expect("attach");
        for i in 0..300 {
            perf.frame(&frame(MS, i, if i % 60 == 0 { 20 } else { 4 }, 16)).expect("frame");
        }
        perf.close().expect("close");
        run.close(CloseAs::Closed).expect("close");
        std::fs::read(&path).expect("the project file")
    };
    let (a, b) = (run(), run());
    assert!(!a.is_empty(), "the run written");
    assert_eq!(a, b, "the same file, the same bytes");
}

/// A pause longer than the longest hold starts a new stretch: no points between, the frame after starts it.
#[test]
fn a_pause_is_no_points() {
    let (run, mut perf) = recorder(&Settings::default(), manual());
    let base = 1000 * MS;
    perf.frame(&frame(base, 0, 4, 0)).expect("frame");
    perf.frame(&frame(base + 5000 * MS, 0, 4, 0)).expect("frame after 5 s");
    let r = close_and_read((run, perf));
    assert_eq!(r.stretches(FRAME), [(base, 5), (base + 5000 * MS, 5)], "5 points of each frame, none in the pause");
}

/// A frame longer than the most points a frame fills keeps its last points; the earlier ones are a gap, counted.
#[test]
fn a_long_frame_is_cut() {
    let settings = Settings { frame_points_max: 1000, ..Settings::default() };
    let (run, mut perf) = recorder(&settings, manual());
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    perf.frame(&frame(16 * MS, 0, 5000, 0)).expect("a 5 s frame");
    let cut = perf.counts().cut_points;
    let r = close_and_read((run, perf));
    // the first frame's 16 points (5 its own, 11 held), then the long frame's last 1000 of its 5001
    assert_eq!(r.stretches(FRAME), [(0, 16), (16 * MS + 4001 * MS, 1000)], "two stretches");
    assert_eq!(cut, 4001, "the points left out are counted");
}

/// Off, with no run lent: frames declare nothing, count nothing, and the store's read times are not counted.
#[test]
fn off_writes_nothing() {
    let mut perf = SelfPerf::default();
    assert!(!perf.is_on(), "off by default");
    assert!(!counts_read_times(), "off counts no read times");
    for i in 0..100 {
        perf.frame(&frame(0, i, 40, 1)).expect("frame");
    }
    perf.flush().expect("flush");
    perf.close().expect("close");
    assert_eq!(perf.tracks(), None, "no tracks");
    assert_eq!(perf.counts(), eventfull_selfperf::Counts::default(), "nothing counted");
}

/// The recorder adds its tracks after the run's own, from the next free number, and takes the run's host clock.
#[test]
fn it_joins_a_run_with_tracks_of_its_own() {
    let mut run = memory_run();
    let clock = run.add_clock(&eventfull_selfperf::host::clock().expect("the host clock")).expect("clock");
    let mut own = run.add_events_track(&own_track(1, clock)).expect("the app's track");
    let perf = SelfPerf::attach(&mut run, &Settings::default(), manual()).expect("attach");
    let tracks = perf.tracks().expect("attached");
    assert_eq!(tracks.clock, clock, "the run's host clock");
    own.push(Tick(0), Tick(0), 0, b"x").expect("the app writes on");
    assert_eq!(run.next_track_number().expect("a number"), 7, "the app's track 1, the recorder's 2 to 6");
    let second = SelfPerf::attach(&mut run, &Settings::default(), manual());
    assert!(
        matches!(second, Err(SelfPerfError::Store(StoreError::Refused(Refused::TrackNumberTaken { .. })))),
        "a second recorder's tracks are the first's: {second:?}"
    );
}

/// An events track of the app's, number `number` on clock `clock`.
fn own_track(number: u32, clock: u32) -> ww_tape::TrackDefOwned {
    use shrink_wrap::prelude::UNib32;
    ww_tape::TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("app")]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("app".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(number)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: "app".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(eventfull_core::EventsDef::INSTANTS),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// On the system host, the store's read times are counted while the recorder lives: closed or dropped, no more.
#[test]
fn read_times_are_counted_while_it_records() {
    let host = Arc::new(SystemHost::new());
    let mut run = memory_run();
    let mut perf = SelfPerf::attach(&mut run, &Settings::default(), host.clone()).expect("attach");
    assert!(counts_read_times(), "counted while on");
    perf.close().expect("close");
    assert!(!counts_read_times(), "not once closed");
    let mut run = memory_run();
    let perf = SelfPerf::attach(&mut run, &Settings::default(), host).expect("attach");
    assert!(counts_read_times(), "counted while on");
    drop(perf);
    assert!(!counts_read_times(), "not once dropped");
}

/// A write the store refuses (the app ended the run) stops the recorder: counted, its error returned once.
#[test]
fn a_refused_write_stops_it() {
    let (run, mut perf) = recorder(&Settings::default(), manual());
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    run.close(CloseAs::Aborted { why: "the app ended it" }).expect("close");
    let e = perf.frame(&frame(0, 1, 4, 0));
    assert!(matches!(e, Err(SelfPerfError::Store(StoreError::Refused(Refused::Closed)))), "{e:?}");
    assert!(!perf.is_on(), "stopped");
    assert_eq!(perf.counts().refused_writes, 1);
    perf.frame(&frame(0, 2, 4, 0)).expect("stopped: nothing more");
    assert_eq!(perf.counts().refused_writes, 1, "counted once");
    assert!(perf.tracks().is_some(), "its tracks still named");
}

/// Frames out of order are left out and counted; recording goes on.
#[test]
fn frames_out_of_order_are_counted() {
    let (run, mut perf) = recorder(&Settings::default(), manual());
    perf.frame(&frame(MS, 1, 4, 0)).expect("frame");
    perf.frame(&frame(MS, 0, 4, 0)).expect("a frame before the last");
    let mut back = frame(MS, 2, 4, 0);
    back.end = Tick(back.start.0 - 1);
    perf.frame(&back).expect("a frame ending before it starts");
    perf.frame(&frame(MS, 3, 4, 0)).expect("a frame in order");
    assert_eq!(perf.counts().refused_frames, 2);
    let r = close_and_read((run, perf));
    assert_eq!(r.samples::<f32>(FRAME).len() / 4, 2 * 16 + 5, "the frames in order are recorded");
}

/// A frame late after one that asked for it at once is a late hitch from the frame before's start; one after a
/// frame that did not ask is no hitch.
#[test]
fn a_late_hitch_needs_a_continuous_frame() {
    let (run, mut perf) = recorder(&Settings::default(), manual());
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    let idle = Frame { continuous: false, ..frame(0, 3, 4, 0) };
    perf.frame(&idle).expect("48 ms later, not asked for");
    let late = frame(0, 6, 4, 0);
    perf.frame(&late).expect("48 ms later, asked for");
    assert_eq!(perf.counts().hitches, 1);
    let r = close_and_read((run, perf));
    let hitches = r.hitches();
    assert_eq!(hitches.len(), 1, "one late hitch: {hitches:?}");
    let h = &hitches[0];
    assert_eq!((h.start, h.end, h.flags), (48 * MS, 6 * 16 * MS + 4 * MS, HITCH_LATE));
}

/// A lane's name is cut to [LANE_NAME_BYTES_MAX] bytes, at a character boundary.
#[test]
fn lane_names_are_cut() {
    let (run, mut perf) = recorder(&Settings::default(), manual());
    let long = "x".repeat(100);
    let multi = format!("{}é", "y".repeat(LANE_NAME_BYTES_MAX - 1));
    for (i, name) in [(0, long.as_str()), (1, multi.as_str())] {
        let f = Frame {
            slowest_lane: Some(LaneCost { name, time: Nanos::new(1) }),
            ..frame(0, i, 40, 0)
        };
        perf.frame(&f).expect("frame");
    }
    let r = close_and_read((run, perf));
    let lanes: Vec<String> = r.hitches().iter().map(|h| Hitch::decode(&h.payload).expect("a hitch").lane.to_owned()).collect();
    assert_eq!(lanes, ["x".repeat(LANE_NAME_BYTES_MAX), "y".repeat(LANE_NAME_BYTES_MAX - 1)]);
}

/// Settings out of their ranges are refused.
#[test]
fn settings_out_of_range_are_refused() {
    for s in [
        Settings { sample_period: Micros::new(5), ..Settings::default() },
        Settings { sample_period: Micros::new(2_000_000), ..Settings::default() },
        Settings { hold_max: Millis::new(0), ..Settings::default() },
        Settings {
            hold_max: Millis::new(120_000),
            frame_points_max: 100_000,
            sample_period: Micros::new(10_000),
            ..Settings::default()
        },
        Settings { flush_period: Millis::new(3_600_000), ..Settings::default() },
        Settings { memory_period: Millis::new(3_600_000), ..Settings::default() },
        Settings { frame_points_max: 0, ..Settings::default() },
        Settings { frame_points_max: 500, ..Settings::default() },
    ] {
        let mut run = memory_run();
        let r = SelfPerf::attach(&mut run, &s, manual());
        assert!(matches!(r, Err(SelfPerfError::Settings(_))), "{s:?}");
        assert_eq!(run.next_track_number().expect("a number"), 1, "{s:?}: nothing declared");
    }
}

/// Ten minutes of 60 Hz frames, a hitch each second: warm frames allocate at most [WARM_ALLOCATIONS_MAX] in all
/// (the store's chunks sealed at each flush), and the recorder adds at most [BYTES_PER_FRAME_MAX] bytes a frame.
#[test]
fn warm_frames_stay_within_the_cost_bound() {
    let mut run = memory_run();
    let before = run.memory_held().expect("in memory").expect("held").bytes;
    let mut perf = SelfPerf::attach(&mut run, &Settings::default(), Arc::new(SystemHost::new())).expect("attach");
    let frames = 36_000;
    let warm = 600;
    let cpu = |i: i64| if i % 60 == 0 { 20 } else { 4 };
    for i in 0..warm {
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
    }
    let allocs_before = ve_alloc_count::totals().expect("CountingAlloc is the global allocator");
    for i in warm..frames {
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
    }
    let allocs_after = ve_alloc_count::totals().expect("CountingAlloc is the global allocator");
    let flushes = perf.counts().flushes;
    perf.close().expect("close");
    let allocations = allocs_after.0 - allocs_before.0;
    let per_flush = allocations as f64 / flushes as f64;
    assert!(
        per_flush <= WARM_ALLOCATIONS_MAX as f64,
        "{allocations} allocations over {} warm frames, {flushes} flushes: {per_flush:.1} a flush",
        frames - warm
    );
    let held = run.memory_held().expect("in memory").expect("held");
    assert_eq!(held.dropped_pieces, 0, "ten minutes stay within the bound");
    let bytes = held.bytes - before;
    let per_frame = bytes / frames as u64;
    assert!(per_frame <= BYTES_PER_FRAME_MAX, "{bytes} bytes, {per_frame} a frame");
}

/// A minute of warm 60 Hz frames, a hitch each second: every frame that does not flush allocates nothing.
#[test]
fn a_warm_frame_allocates_nothing() {
    let mut run = memory_run();
    let mut perf = SelfPerf::attach(&mut run, &Settings::default(), Arc::new(SystemHost::new())).expect("attach");
    let cpu = |i: i64| if i % 60 == 0 { 20 } else { 4 };
    for i in 0..600 {
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
    }
    let mut allocating = Vec::new();
    for i in 600..4200 {
        let flushes = perf.counts().flushes;
        let before = ve_alloc_count::totals().expect("CountingAlloc is the global allocator");
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
        let after = ve_alloc_count::totals().expect("CountingAlloc is the global allocator");
        let allocations = after.0 - before.0;
        if perf.counts().flushes == flushes && allocations > 0 {
            allocating.push((i, allocations));
        }
    }
    assert!(allocating.is_empty(), "frames that allocated without a flush: {allocating:?}");
}
