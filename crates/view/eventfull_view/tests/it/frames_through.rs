//! A video on its media clock beside a sensor on the host's clock, lined up by a clock map (TL-38, CORE-28).

use std::sync::{Arc, OnceLock};

use eventfull_datagen::series::Stretch;
use eventfull_picture::{FixedRate, FrameIndex, Picture};
use eventfull_samples::ns_clock;
use eventfull_samples::series::{SeriesRun, stretches_run};
use eventfull_time::{At, Clock, ClockKey, ClockMap, FloatSecs, MapSegment, Period, Ratio64, Rounding, SeriesTiming, Tick};
use eventfull_view::frames::{FrameSource, FrameView, FramesError, PictureLane, PictureLaneInput, PictureSize};
use eventfull_view::series::{self, Channels, SeriesLane, SeriesLaneInput, SeriesTrack};
use eventfull_view::{LaneMap, Orientation, TimeAxis};

use crate::events::axis;

/// The proxy's media clock: 1 ns from the start of the file.
const MEDIA: ClockKey = ClockKey(0x3ed1a);
/// Host ticks where the proxy's frame 0 shows.
const AT_NS: i64 = 10_000_000_000;
/// The frame the scene flashes in, 16.68 s into the proxy.
const FLASH: u64 = 1_000;
const LANE_PX: f64 = 2_000.0;

/// The camera's clock runs 80 ppm slow against the host's: 12 501 host ticks per 12 500 media ticks.
fn drift() -> Ratio64 {
    Ratio64::new(12_501, 12_500).expect("positive")
}

/// 1200 frames at 60000/1001 fps on the media clock, a key every 60, no pictures decoded.
struct Proxy(FixedRate);

impl Proxy {
    fn new() -> Self {
        let period = Period::new(Ratio64::new(1_001_000_000, 60).expect("a fraction"));
        Self(FixedRate {
            timing: SeriesTiming { start: Tick(0), period },
            len: 1_200,
            keyframe_every: 60,
        })
    }
}

impl FrameSource for Proxy {
    fn clock(&self) -> ClockKey {
        MEDIA
    }
    fn index(&self) -> &dyn FrameIndex {
        &self.0
    }
    fn size(&self) -> [u32; 2] {
        [640, 360]
    }
    fn picture(&self, _: u64, _: PictureSize) -> Option<Arc<Picture>> {
        None
    }
}

fn media() -> Clock {
    eventfull_samples::clock(MEDIA, exact_units::Magnitude::pow10(9), "media").expect("a clock")
}

/// The map from the media clock to the host's: frame 0 at [AT_NS], `slope` host ticks per media tick.
fn map(slope: Ratio64) -> ClockMap {
    let seg = MapSegment::new(Tick(0), None, Tick(AT_NS), slope, 0).expect("a segment");
    ClockMap::new(MEDIA, ns_clock().expect("host").key(), vec![seg]).expect("a map")
}

/// Host ticks where the flash frame starts.
fn flash_ns() -> i64 {
    let start = Proxy::new().0.frame(FLASH).expect("indexed").span.start();
    map(drift()).convert(At::new(MEDIA, start), Rounding::Floor).expect("mapped").at.tick.0
}

/// A photodiode at 1 kHz on the host clock from tick 0: dark, then lit from the flash frame on.
fn photodiode() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let lit_ms = (flash_ns() + 999_999) / 1_000_000;
        let counts = (0..30_000).map(|ms| i16::from(ms >= lit_ms)).collect();
        let stretch = Stretch { start: Some(FloatSecs::of(0.0)), per_count: (1, 1), counts };
        let run = stretches_run(ns_clock().expect("host"), "photodiode", 1, 1_000, &[stretch]).expect("a run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

fn sensor_lane(axis: &TimeAxis) -> SeriesLane {
    let (run, track) = photodiode();
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: series::Digits::DEFAULT,
        digits_from: series::DigitsFrom::Span,
        width: series::NumberWidth::Natural,
        readout: series::CursorReadout::Held,
        end: None,
        axis,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 72.0,
        channels: Channels::Overlay,
        unit: "".into(),
        names: &[],
        value: &Default::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    series::layout(run.chain(), track, &input).expect("a lane")
}

fn picture_lane(axis: &TimeAxis, m: Option<LaneMap<'_>>, cursor: Option<Tick>) -> Result<PictureLane, FramesError> {
    let mut lane = PictureLane::default();
    let input = PictureLaneInput {
        clock: &media(),
        map: m,
        axis,
        orientation: Orientation::Horizontal,
        thickness: 45.0,
        pixels_per_point: 1.0,
        cursor,
    };
    lane.layout(&Proxy::new(), &input).map(|()| lane)
}

#[test]
fn a_59_94_fps_proxy_lines_up_with_a_sensor_series_by_its_map() {
    let host = ns_clock().expect("host");
    let flash = flash_ns();
    // 100 ms about the flash on 2000 points: 20 points a millisecond, a frame 334
    let a = axis(&host, flash as f64 * 1e-9 - 0.05, 0.1, LANE_PX);
    let m = map(drift());
    let cursor = Tick(flash + 8_000_000);
    let lane = picture_lane(&a, Some(LaneMap { map: &m, axis_clock: &host }), Some(cursor)).expect("laid out");
    assert_eq!(lane.step, 1, "zoomed in: a tile a frame");
    let tile = lane.tiles.iter().find(|t| t.ordinal == FLASH).expect("the flash frame's tile");
    let flash_along = a.offset_of(&host, Tick(flash)).map(|s| a.along_clamped(s)).expect("on the axis");
    // the map's line, not its floored tick: within a host tick, 2e-5 points
    assert!(
        (tile.along0 - flash_along).abs() < 2e-5,
        "the flash frame at {} on the axis, {flash_along} on the map",
        tile.along0
    );
    assert!(
        tile.at_cursor && lane.tiles.iter().filter(|t| t.at_cursor).count() == 1,
        "the host cursor in the flash frame"
    );
    // the photodiode lights at the first sample from the flash on: within a sample, 20 points, after the tile starts
    let sensor = sensor_lane(&a);
    let trace = sensor.traces.first().expect("a trace");
    let lit = sensor.points_of(trace).iter().find(|p| p.value > 0.5).expect("a lit sample");
    let lag = lit.along - tile.along0;
    assert!((0.0..20.0).contains(&lag), "the sensor lights {lag} points after the flash frame starts");
    // 80 ppm over 16.68 s is 1.33 ms: a map without the drift puts the frame 27 points early
    let offset = map(Ratio64::ONE);
    let wrong = picture_lane(&a, Some(LaneMap { map: &offset, axis_clock: &host }), None).expect("laid out");
    let early = wrong.tiles.iter().find(|t| t.ordinal == FLASH).expect("the flash frame's tile");
    assert!(
        lit.along - early.along0 > 20.0,
        "without the drift the sensor misses the frame by {}",
        lit.along - early.along0
    );
}

#[test]
fn the_frame_view_takes_the_host_cursor_through_the_maps_inverse() {
    let host = ns_clock().expect("host");
    let back = map(drift()).inverse().expect("a two-way map inverts");
    let cursor = At::new(host.key(), Tick(flash_ns() + 8_000_000));
    let t = back.convert(cursor, Rounding::Floor).expect("on the media clock").at.tick;
    let mut view = FrameView::new();
    assert!(view.update(&Proxy::new(), Some(t)).is_none(), "nothing decoded");
    assert_eq!(view.waiting().map(|f| f.ordinal), Some(FLASH), "the flash frame is asked for");
}

#[test]
fn a_replay_of_an_edit_tiles_its_frames_twice() {
    let host = ns_clock().expect("host");
    // host [10, 11) s shows media [0, 1) s; host [10.5, 11) s shows media [1, 2) s again, at double speed
    let seg = |a0: i64, b0: i64, slope: Ratio64| {
        MapSegment::new(Tick(a0), Some(Tick(a0 + 1_000_000_000)), Tick(b0), slope, 0).expect("a segment")
    };
    let half = Ratio64::new(1, 2).expect("positive");
    let edit = ClockMap::one_way(MEDIA, host.key(), vec![seg(0, AT_NS, Ratio64::ONE), seg(1_000_000_000, 10_500_000_000, half)]);
    let edit = edit.expect("an edit");
    // host [10.5, 11.5) s: media [0.5, 1) s, and in the replay media [1, 2) s, both on the first 1000 points
    let a = axis(&host, 10.5, 1.0, LANE_PX);
    let lane = picture_lane(&a, Some(LaneMap { map: &edit, axis_clock: &host }), None).expect("laid out");
    let first = lane.tiles.iter().filter(|t| t.ordinal < 59).count();
    let replay: Vec<_> = lane.tiles.iter().filter(|t| t.ordinal >= 64).collect();
    assert!(first > 0 && !replay.is_empty(), "both pieces tiled: {:?}", lane.tiles);
    assert!(replay.iter().all(|t| t.along0 < 1_000.0), "the replay on host [10.5, 11) s: {replay:?}");
    assert!(
        lane.tiles.windows(2).all(|w| matches!(w, [p, n] if p.along0 <= n.along0)),
        "tiles in order along the axis"
    );
    let wrong = ClockMap::offset(host.key(), MEDIA, Tick(0), Tick(0));
    let refused = picture_lane(&a, Some(LaneMap { map: &wrong, axis_clock: &host }), None);
    assert!(
        matches!(refused, Err(FramesError::Map { .. })),
        "a map from the host to the media clock: {refused:?}"
    );
    assert!(matches!(picture_lane(&a, None, None), Err(FramesError::Clock { .. })), "no map");
}
