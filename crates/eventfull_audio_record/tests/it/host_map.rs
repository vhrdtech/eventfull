//! The map from the device's clock to the host's that a recording's run gets when it finishes (AUD-6).

use eventfull_audio_in::Container;
use eventfull_audio_in::{Block, BlockFlags, Captured, EventOwned, Format, SourceOwned};
use eventfull_audio_record::{Finished, HOST, NoMap, Recorder, RecorderOptions, Recording};
use eventfull_store::{RunOptions, Store};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Rounding, Tick};
use exact_units::{Count, Index, Magnitude, Nanos};
use shrink_wrap::prelude::RefVec;

use super::{FORMAT, device, memory, open};

/// 8 kHz mono, so minutes of blocks stay small.
const RATE: u32 = 8_000;
/// Frames a block: 10 ms.
const FRAMES: u32 = 80;
/// The UMC202HD's rate by the host clock, measured over 300 s.
const PPM: f64 = -191.9;
/// The host time of the stream's first frame.
const H0: f64 = 5_000_000_000.0;

/// A source of 8 kHz mono 16-bit blocks of [FRAMES].
fn source() -> SourceOwned {
    let (_stream, mut source) = open(device(1, &[]), FORMAT);
    source.stream.format = Format::int(RATE, 1, Container::bounded(16), 16).with_mask(0x4);
    source.stream.buffer = Count::new(FRAMES);
    source
}

/// The host nanoseconds at device frame `frame` of a device `ppm` off its rate, `gap` nanoseconds later than from the
/// start, stepped down to whole `step`s.
fn host_at(frame: u64, ppm: f64, gap: f64, step: u64) -> u64 {
    let exact = H0 + gap + frame as f64 / (f64::from(RATE) * (1.0 + ppm / 1e6)) * 1e9;
    exact as u64 / step * step
}

/// A block of silence-free samples at device position `position`, stamped at its end with `host`.
fn block(samples: &[u8], position: u64, host: u64, flags: BlockFlags) -> Captured<'_> {
    Captured::Block(Block {
        position: Index::new(position),
        frames: Count::new(FRAMES),
        host_time: Nanos::new(host),
        read_time: Nanos::new(host + 200_000),
        flags,
        samples: RefVec::new_bytes(samples),
        queued: None,
    })
}

/// The pairs given, (segment, device tick, host tick), and the run.
struct Recorded {
    pairs: Vec<(usize, i64, u64)>,
    finished: Finished,
}

/// The device tick of frame `frame`, as the run counts: 1 ns at the nominal rate, rounded down.
fn tick(frame: u64) -> i64 {
    i64::try_from(frame * 1_000_000_000 / u64::from(RATE)).expect("in range")
}

/// Records `blocks` blocks stamped at their end: block `k` at host `host(k)`; positions jump back to 0 at `restart`.
fn record(store: &Store, options: RecorderOptions, blocks: u64, restart: Option<u64>, host: impl Fn(u64) -> u64) -> Recorded {
    let mut recorder = Recorder::begin(store, &source(), options).expect("begins");
    let samples = vec![0x11_u8; FRAMES as usize * 2];
    recorder
        .take(&Captured::Event(EventOwned::StartOffset { frames: Count::new(u64::from(FRAMES)) }))
        .expect("takes");
    let mut pairs = Vec::new();
    for k in 0..blocks {
        let device = restart.map_or(k, |r| if k >= r { k - r } else { k });
        let position = (device + 1) * u64::from(FRAMES);
        recorder.take(&block(&samples, position, host(k), BlockFlags::default())).expect("takes");
        let segment = usize::from(restart.is_some_and(|r| k >= r));
        pairs.push((segment, tick((k + 1) * u64::from(FRAMES)), host(k)));
    }
    Recorded { pairs, finished: recorder.finish().expect("closes") }
}

/// Every pair lies within the bound of the segment fitted to it, and the bound is no wider than the farthest pair
/// needs, a tick for the rounding of the source ticks aside.
///
/// A block's host time belongs to the frame after it, so the last block before positions go back is stamped at the
/// first tick of the next segment, on the line of its own.
fn assert_bounds(map: &ClockMap, pairs: &[(usize, i64, u64)]) {
    let mut farthest = vec![0_u64; map.segments().len()];
    for &(index, a, b) in pairs {
        let s = segment(map, index);
        let low = s.map_line(Tick(a), Rounding::Floor).expect("maps").0.unsigned_abs();
        let high = s.map_line(Tick(a), Rounding::Ceil).expect("maps").0.unsigned_abs();
        let off = b.saturating_sub(low).max(high.saturating_sub(b));
        assert!(off <= s.error(), "pair ({a}, {b}) is {off} off segment {index}, bound {}", s.error());
        let far = farthest.get_mut(index).expect("a segment");
        *far = (*far).max(off);
    }
    for (s, far) in map.segments().iter().zip(farthest) {
        assert!(s.error() <= far + 1, "bound {} for pairs at most {far} off", s.error());
    }
}

/// `map`'s segment `index`.
fn segment(map: &ClockMap, index: usize) -> MapSegment {
    *map.segments().get(index).expect("a segment")
}

/// The device's rate against its nominal one by `map`'s segment `index`, in parts per million.
fn ppm(map: &ClockMap, index: usize) -> f64 {
    let (num, den) = segment(map, index).slope().parts();
    (den as f64 / num as f64 - 1.0) * 1e6
}

#[test]
fn a_drifting_device_is_mapped_to_the_host_within_the_bound_its_blocks_need() {
    let store = memory();
    // 300 s of blocks stamped in whole USB frames of 1 ms
    let options = RecorderOptions::new(RunOptions::deterministic(), 1);
    let recorded = record(&store, options, 30_000, None, |k| host_at((k + 1) * u64::from(FRAMES), PPM, 0.0, 1_000_000));
    let map = recorded.finished.host_map.clone().expect("a map");
    assert_eq!((map.to(), map.segments().len()), (HOST, 1));
    assert_eq!((segment(&map, 0).a0(), segment(&map, 0).a1()), (Tick(0), None), "the whole run");
    assert!((ppm(&map, 0) - PPM).abs() < 1.0, "{} ppm", ppm(&map, 0));
    // times stepped to 1 ms lie up to half of it either side of the line
    assert!(segment(&map, 0).error() <= 600_000, "{map:?}");
    assert_bounds(&map, &recorded.pairs);

    let recording = Recording::open(&store, recorded.finished.run).expect("opens");
    assert_eq!(recording.host_map(), Some(&map), "kept on the run");
    let described = store.described(recorded.finished.run).expect("described");
    assert!(described.clocks.values().any(|c| c.key() == HOST), "the host clock is on the run");
    // the frame of the middle block's stamp maps to its host time within the bound
    let at = recording.host_time(15_000 * u64::from(FRAMES)).expect("mapped");
    let host = host_at(15_000 * u64::from(FRAMES), PPM, 0.0, 1_000_000);
    assert!(at.at.tick.0.unsigned_abs().abs_diff(host) <= at.error, "{at:?} against {host}");
    assert_eq!(at.at.clock, HOST);
}

#[test]
fn a_device_on_time_maps_exactly() {
    let store = memory();
    let options = RecorderOptions::new(RunOptions::deterministic(), 1);
    let recorded = record(&store, options, 500, None, |k| 5_000_000_000 + tick((k + 1) * u64::from(FRAMES)).unsigned_abs());
    let map = recorded.finished.host_map.expect("a map");
    let s = segment(&map, 0);
    assert_eq!((s.a0(), s.b0(), s.slope().parts(), s.error()), (Tick(0), Tick(5_000_000_000), (1, 1), 1));
}

#[test]
fn positions_going_back_start_a_segment_where_the_host_times_land() {
    let store = memory();
    // the device restarts its count at block 200, 50 ms of host time lost
    let host = |k: u64| {
        let gap = if k >= 200 { 50e6 } else { 0.0 };
        host_at((k + 1) * u64::from(FRAMES), PPM, gap, 1_000_000)
    };
    let recorded = record(&store, RecorderOptions::new(RunOptions::deterministic(), 1), 400, Some(200), host);
    let map = recorded.finished.host_map.clone().expect("a map");
    assert_eq!(map.segments().len(), 2, "{map:?}");
    let restart = Tick(tick(200 * u64::from(FRAMES)));
    assert_eq!(
        (segment(&map, 0).a1(), segment(&map, 1).a0(), segment(&map, 1).a1()),
        (Some(restart), restart, None)
    );
    assert_bounds(&map, &recorded.pairs);
    // the host time of the restart's first frame: about 2 s and 50 ms after the start
    let lands = segment(&map, 1).b0().0 as f64 - H0;
    assert!((lands - (2e9 / (1.0 + PPM / 1e6) + 50e6)).abs() < 2e6, "lands {lands}");
}

#[test]
fn blocks_without_a_timestamp_are_left_out() {
    let store = memory();
    let mut recorder = Recorder::begin(&store, &source(), RecorderOptions::new(RunOptions::deterministic(), 1)).expect("begins");
    let samples = vec![0_u8; FRAMES as usize * 2];
    let mut pairs = Vec::new();
    for k in 0..100 {
        let position = k * u64::from(FRAMES);
        let flags = BlockFlags { timestamp_error: k == 50, ..BlockFlags::default() };
        let host = if k == 50 { 0 } else { host_at(position, PPM, 0.0, 1) };
        recorder.take(&block(&samples, position, host, flags)).expect("takes");
        if k != 50 {
            pairs.push((0, tick(position), host));
        }
    }
    let map = recorder.finish().expect("closes").host_map.expect("a map");
    assert!(segment(&map, 0).error() <= 3, "{map:?}");
    assert_bounds(&map, &pairs);
}

#[test]
fn a_recording_of_two_blocks_gets_no_map() {
    let store = memory();
    let options = RecorderOptions::new(RunOptions::deterministic(), 1);
    let recorded = record(&store, options, 2, None, |k| host_at((k + 1) * u64::from(FRAMES), PPM, 0.0, 1));
    assert_eq!(recorded.finished.host_map, Err(NoMap::TooFewBlocks));
    let described = store.described(recorded.finished.run).expect("described");
    assert!(described.clocks.values().all(|c| c.key() != HOST), "no host clock");
    assert!(described.maps.is_empty(), "no map");
    assert_eq!(Recording::open(&store, recorded.finished.run).expect("opens").host_map(), None);
}

#[test]
fn the_map_goes_to_the_host_clock_the_app_names() {
    let store = memory();
    let mut options = RecorderOptions::new(RunOptions::deterministic(), 1);
    options.host =
        Clock::with_tick_resolution(ClockKey(0xB0B), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "pc".to_owned()).expect("a clock");
    let recorded = record(&store, options, 10, None, |k| host_at((k + 1) * u64::from(FRAMES), PPM, 0.0, 1));
    assert_eq!(recorded.finished.host_map.expect("a map").to(), ClockKey(0xB0B));
}
