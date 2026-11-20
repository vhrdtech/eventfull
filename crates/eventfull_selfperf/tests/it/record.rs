//! Frames recorded and read back: the tracks appear with the values the frames had, off writes nothing, and warm
//! frames stay within the cost bound. Time, memory and store times come from a manual host unless a test is about
//! the system's.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ProducerOwned, TrackId};
use eventfull_selfperf::host::{ManualHost, SystemHost};
use eventfull_selfperf::tracks::{FRAME, HITCH, INGEST, MEMORY, STORE};
use eventfull_selfperf::{
    BYTES_PER_FRAME_MAX, Frame, HITCH_CPU, HITCH_LATE, Hitch, LANE_NAME_BYTES_MAX, LaneCost, SelfPerf, SelfPerfError, Settings,
    WARM_ALLOCATIONS_MAX,
};
use eventfull_store::{ChainReader, EventItem, PieceFiles, ReadMode, ReadTimes, RunOptions, counts_read_times};
use eventfull_time::Tick;
use stats_alloc::Region;
use ww_version::{FullVersionOwned, VersionOwned};

const MS: i64 = 1_000_000;

fn producer() -> ProducerOwned {
    ProducerOwned {
        id: "selfperf-test".into(),
        version: FullVersionOwned::new("eventfull_selfperf".into(), VersionOwned::new(0, 1, 0)),
        git_sha: String::new(),
    }
}

fn on() -> Settings {
    Settings { enabled: true, ..Settings::default() }
}

/// A manual host at tick 0 whose clock moves 7 µs at each reading, resident set 1 MiB.
fn manual() -> Arc<ManualHost> {
    let h = ManualHost::new(Tick(0));
    h.step(7_000);
    h.set_resident(Some(1 << 20));
    Arc::new(h)
}

/// A recorder of `settings` under `root` reading `host`, its run the same bytes for the same frames.
fn recorder(root: &Path, settings: &Settings, host: Arc<ManualHost>) -> SelfPerf {
    let options = RunOptions { nonce: 0, ..eventfull_selfperf::run_options() };
    SelfPerf::create_with(root, producer(), settings, host, options).expect("create")
}

/// Frame `i` of a 60 Hz app whose UI pass takes `cpu_ms`, from tick `base`.
fn frame(base: i64, i: i64, cpu_ms: i64, items: u64) -> Frame<'static> {
    let start = base + i * 16 * MS;
    Frame {
        start: Tick(start),
        end: Tick(start + cpu_ms * MS),
        continuous: true,
        layout_ns: 2 * MS as u64,
        caches_bytes: 4096,
        group_sums_bytes: 512,
        ingested_items: items,
        slowest_lane: Some(LaneCost { name: "phase.current", ns: 3 * MS as u64 }),
    }
}

fn track(r: &ChainReader<PieceFiles>, label: &str) -> TrackId {
    r.tracks()
        .find(|(_, d)| d.is_some_and(|d| d.label == label))
        .map(|(t, _)| t)
        .unwrap_or_else(|| panic!("track {label} in the run"))
}

fn samples<T: ww_tape::Sample>(r: &ChainReader<PieceFiles>, label: &str) -> Vec<T> {
    let read = r.samples::<T>(track(r, label), None).expect("samples");
    assert!(read.stopped.is_none(), "{label} reads to its end");
    read.runs.into_iter().flat_map(|run| run.values).collect()
}

/// The stretches of series `label`: each one's first tick and samples, the grid a millisecond.
fn stretches(r: &ChainReader<PieceFiles>, label: &str) -> Vec<(i64, u64)> {
    let (timeline, damage) = r.series_timeline(track(r, label)).expect("timeline");
    assert!(damage.is_empty(), "{damage:?}");
    let ms = |items: u64| i64::try_from(items).expect("a few samples") * MS;
    timeline
        .stretches()
        .iter()
        .map(|s| (s.grid.grid_tick + ms(s.first_item - s.grid.grid_index), s.end_item - s.first_item))
        .collect()
}

/// Closes `perf` and opens its run's chain.
fn close_and_read(mut perf: SelfPerf) -> ChainReader<PieceFiles> {
    let dir = perf.run_dir().expect("on").events();
    perf.close().expect("close");
    ChainReader::open_dir(&dir, ReadMode::Prefix).expect("open")
}

fn hitches(r: &ChainReader<PieceFiles>) -> Vec<EventItem> {
    r.items(track(r, HITCH), None).expect("hitches").items
}

/// 100 frames of 4 ms each 16 ms, one of 40 ms among them: every series holds a point a millisecond from the first
/// frame's start to the last one's end; a frame's points hold its values, the points after it up to the next frame
/// still hold them, and the long frame is one hitch naming its lane.
#[test]
fn tracks_appear_and_read_back() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = recorder(root.path(), &on(), manual());
    let base = 1000 * MS;
    for i in 0..100 {
        let cpu = if i == 50 { 40 } else { 4 };
        perf.frame(&frame(base, i, cpu, 16)).expect("frame");
    }
    let r = close_and_read(perf);

    let points = (99 * 16 + 4) as usize + 1;
    let frame = samples::<f32>(&r, FRAME);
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
    assert_eq!(samples::<f32>(&r, STORE).len(), points * 2, "two channels");
    let memory = samples::<u64>(&r, MEMORY);
    assert_eq!(memory.len(), points * 3);
    assert_eq!(memory[..3], [1 << 20, 4096, 512], "resident, caches and group sums as the host and the frame said");
    let ingest = samples::<f32>(&r, INGEST);
    assert_eq!(ingest.len(), points);
    assert_eq!(ingest[100], 1000.0, "16 items over 16 ms");

    assert_one_hitch(&r, base);
}

/// `r` holds one hitch: the long frame at `base` + 50 frames, naming its lane.
fn assert_one_hitch(r: &ChainReader<PieceFiles>, base: i64) {
    assert_eq!(track(r, HITCH), eventfull_selfperf::tracks::hitch_id(), "the hitch track's id is known before it");
    let hitches = hitches(r);
    assert_eq!(hitches.len(), 1, "one frame over budget");
    let h = &hitches[0];
    assert_eq!((h.start, h.end, h.flags), (base + 50 * 16 * MS, base + 50 * 16 * MS + 40 * MS, HITCH_CPU));
    let p = Hitch::decode(&h.payload).expect("a hitch payload");
    assert_eq!(
        (p.cpu_ns, p.interval_ns, p.lane_ns, p.lane),
        (40 * MS as u64, 16 * MS as u64, 3 * MS as u64, "phase.current")
    );
}

/// The store's read and parse times since the frame before go to their own channels of the store track.
#[test]
fn store_times_go_to_their_channels() {
    let root = tempfile::tempdir().expect("scratch");
    let host = manual();
    let mut perf = recorder(root.path(), &on(), Arc::clone(&host));
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    host.add_read_times(ReadTimes {
        read_ns: 2 * MS as u64,
        parse_ns: 5 * MS as u64,
        ..ReadTimes::default()
    });
    perf.frame(&frame(0, 1, 4, 0)).expect("frame");
    let r = close_and_read(perf);
    let store = samples::<f32>(&r, STORE);
    assert_eq!(store[..2], [0.0, 0.0], "nothing read during the first frame");
    assert_eq!(store[16 * 2..16 * 2 + 2], [2.0, 5.0], "read, then parse, ms");
}

/// The same frames on the same host clock give the same run, byte for byte.
#[test]
fn the_same_frames_give_the_same_bytes() {
    let run = || {
        let root = tempfile::tempdir().expect("scratch");
        let mut perf = recorder(root.path(), &on(), manual());
        for i in 0..300 {
            perf.frame(&frame(MS, i, if i % 60 == 0 { 20 } else { 4 }, 16)).expect("frame");
        }
        let dir = perf.run_dir().expect("on").events();
        perf.close().expect("close");
        let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
            .expect("chain")
            .map(|e| {
                let e = e.expect("entry");
                (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).expect("piece"))
            })
            .collect();
        files.sort();
        files
    };
    let (a, b) = (run(), run());
    assert!(!a.is_empty(), "pieces written");
    assert_eq!(a, b, "the same pieces, the same bytes");
}

/// A pause longer than the longest hold starts a new stretch: no points between, the frame after starts it.
#[test]
fn a_pause_is_no_points() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = recorder(root.path(), &on(), manual());
    let base = 1000 * MS;
    perf.frame(&frame(base, 0, 4, 0)).expect("frame");
    perf.frame(&frame(base + 5000 * MS, 0, 4, 0)).expect("frame after 5 s");
    let r = close_and_read(perf);
    assert_eq!(
        stretches(&r, FRAME),
        [(base, 5), (base + 5000 * MS, 5)],
        "5 points of each frame, none in the pause"
    );
}

/// A frame longer than the most points a frame fills keeps its last points; the earlier ones are a gap, counted.
#[test]
fn a_long_frame_is_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let settings = Settings { frame_points_max: 1000, ..on() };
    let mut perf = recorder(root.path(), &settings, manual());
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    perf.frame(&frame(16 * MS, 0, 5000, 0)).expect("a 5 s frame");
    let cut = perf.counts().cut_points;
    let r = close_and_read(perf);
    // the first frame's 16 points (5 its own, 11 held), then the long frame's last 1000 of its 5001
    assert_eq!(stretches(&r, FRAME), [(0, 16), (16 * MS + 4001 * MS, 1000)], "two stretches");
    assert_eq!(cut, 4001, "the points left out are counted");
}

/// Off, frames write nothing, the root stays empty and the store's read times are not counted.
#[test]
fn off_writes_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = SelfPerf::create(root.path(), producer(), &Settings::default(), Arc::new(SystemHost::new())).expect("create");
    assert!(!perf.is_on(), "off by default");
    assert!(!counts_read_times(), "off counts no read times");
    for i in 0..100 {
        perf.frame(&frame(0, i, 40, 1)).expect("frame");
    }
    perf.close().expect("close");
    assert_eq!(std::fs::read_dir(root.path()).expect("root").count(), 0, "nothing in the root");
}

/// On the system host, the store's read times are counted while the recorder lives: closed or dropped, no more.
#[test]
fn read_times_are_counted_while_it_records() {
    let root = tempfile::tempdir().expect("scratch");
    let host = Arc::new(SystemHost::new());
    let mut perf = SelfPerf::create(root.path(), producer(), &on(), host.clone()).expect("create");
    assert!(counts_read_times(), "counted while on");
    perf.close().expect("close");
    assert!(!counts_read_times(), "not once closed");
    let perf = SelfPerf::create(root.path(), producer(), &on(), host).expect("create");
    assert!(counts_read_times(), "counted while on");
    drop(perf);
    assert!(!counts_read_times(), "not once dropped");
}

/// Frames out of order are left out and counted; recording goes on.
#[test]
fn frames_out_of_order_are_counted() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = recorder(root.path(), &on(), manual());
    perf.frame(&frame(MS, 1, 4, 0)).expect("frame");
    perf.frame(&frame(MS, 0, 4, 0)).expect("a frame before the last");
    let mut back = frame(MS, 2, 4, 0);
    back.end = Tick(back.start.0 - 1);
    perf.frame(&back).expect("a frame ending before it starts");
    perf.frame(&frame(MS, 3, 4, 0)).expect("a frame in order");
    assert_eq!(perf.counts().refused_frames, 2);
    let r = close_and_read(perf);
    assert_eq!(samples::<f32>(&r, FRAME).len() / 4, 2 * 16 + 5, "the frames in order are recorded");
}

/// A frame late after one that asked for it at once is a late hitch from the frame before's start; one after a
/// frame that did not ask is no hitch.
#[test]
fn a_late_hitch_needs_a_continuous_frame() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = recorder(root.path(), &on(), manual());
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    let idle = Frame { continuous: false, ..frame(0, 3, 4, 0) };
    perf.frame(&idle).expect("48 ms later, not asked for");
    let late = frame(0, 6, 4, 0);
    perf.frame(&late).expect("48 ms later, asked for");
    let r = close_and_read(perf);
    let hitches = hitches(&r);
    assert_eq!(hitches.len(), 1, "one late hitch: {hitches:?}");
    let h = &hitches[0];
    assert_eq!((h.start, h.end, h.flags), (48 * MS, 6 * 16 * MS + 4 * MS, HITCH_LATE));
}

/// A lane's name is cut to [LANE_NAME_BYTES_MAX] bytes, at a character boundary.
#[test]
fn lane_names_are_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = recorder(root.path(), &on(), manual());
    let long = "x".repeat(100);
    let multi = format!("{}é", "y".repeat(LANE_NAME_BYTES_MAX - 1));
    for (i, name) in [(0, long.as_str()), (1, multi.as_str())] {
        let f = Frame {
            slowest_lane: Some(LaneCost { name, ns: 1 }),
            ..frame(0, i, 40, 0)
        };
        perf.frame(&f).expect("frame");
    }
    let r = close_and_read(perf);
    let lanes: Vec<String> = hitches(&r).iter().map(|h| Hitch::decode(&h.payload).expect("a hitch").lane.to_owned()).collect();
    assert_eq!(lanes, ["x".repeat(LANE_NAME_BYTES_MAX), "y".repeat(LANE_NAME_BYTES_MAX - 1)]);
}

/// A run folder removed while recording is a typed error at the next flush.
#[test]
fn a_removed_run_is_an_error() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = recorder(root.path(), &on(), manual());
    perf.frame(&frame(0, 0, 4, 0)).expect("frame");
    let dir = perf.run_dir().expect("on").path().to_owned();
    std::fs::remove_dir_all(&dir).expect("remove the run");
    assert!(matches!(perf.flush(), Err(SelfPerfError::RunRemoved(d)) if d == dir));
}

/// Settings out of their ranges are refused.
#[test]
fn settings_out_of_range_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    for s in [
        Settings { sample_period_us: 5, ..on() },
        Settings { sample_period_us: 2_000_000, ..on() },
        Settings { hold_ms_max: 0, ..on() },
        Settings {
            hold_ms_max: 120_000,
            frame_points_max: 100_000,
            sample_period_us: 10_000,
            ..on()
        },
        Settings { flush_ms: 3_600_000, ..on() },
        Settings { memory_period_ms: 3_600_000, ..on() },
        Settings { frame_points_max: 0, ..on() },
        Settings { frame_points_max: 500, ..on() },
    ] {
        let r = SelfPerf::create_with(root.path(), producer(), &s, manual(), eventfull_selfperf::run_options());
        assert!(matches!(r, Err(SelfPerfError::Settings(_))), "{s:?}");
    }
}

/// Ten minutes of 60 Hz frames, a hitch each second: warm frames allocate at most [WARM_ALLOCATIONS_MAX] in all
/// (the store's chunks sealed at each flush), and the run takes at most [BYTES_PER_FRAME_MAX] bytes a frame.
#[test]
fn warm_frames_stay_within_the_cost_bound() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = SelfPerf::create(root.path(), producer(), &on(), Arc::new(SystemHost::new())).expect("create");
    let frames = 36_000;
    let warm = 600;
    let cpu = |i: i64| if i % 60 == 0 { 20 } else { 4 };
    for i in 0..warm {
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
    }
    let region = Region::new(crate::GLOBAL);
    for i in warm..frames {
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
    }
    let change = region.change();
    let flushes = perf.counts().flushes;
    let dir = perf.run_dir().expect("on").events();
    perf.close().expect("close");
    let allocations = change.allocations + change.reallocations;
    let per_flush = allocations as f64 / flushes as f64;
    assert!(
        per_flush <= WARM_ALLOCATIONS_MAX as f64,
        "{allocations} allocations over {} warm frames, {flushes} flushes: {per_flush:.1} a flush",
        frames - warm
    );
    let bytes: u64 = std::fs::read_dir(&dir)
        .expect("chain")
        .map(|e| e.expect("entry").metadata().expect("size").len())
        .sum();
    let per_frame = bytes / frames as u64;
    assert!(per_frame <= BYTES_PER_FRAME_MAX, "{bytes} bytes, {per_frame} a frame");
}

/// A minute of warm 60 Hz frames, a hitch each second: every frame that does not flush allocates nothing.
#[test]
fn a_warm_frame_allocates_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let mut perf = SelfPerf::create(root.path(), producer(), &on(), Arc::new(SystemHost::new())).expect("create");
    let cpu = |i: i64| if i % 60 == 0 { 20 } else { 4 };
    for i in 0..600 {
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
    }
    let mut allocating = Vec::new();
    for i in 600..4200 {
        let flushes = perf.counts().flushes;
        let region = Region::new(crate::GLOBAL);
        perf.frame(&frame(MS, i, cpu(i), 16)).expect("frame");
        let c = region.change();
        if perf.counts().flushes == flushes && c.allocations + c.reallocations > 0 {
            allocating.push((i, c.allocations, c.reallocations));
        }
    }
    assert!(allocating.is_empty(), "frames that allocated without a flush: {allocating:?}");
}
