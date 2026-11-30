//! Video frames from the host (TL-38): pictures checked, the fixed-rate index, the picture lane at zoom and the frame
//! view at the cursor.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use eventfull_time::{ClockKey, Period, Ratio64, SeriesTiming, Tick};
use eventfull_view::frames::{
    FixedRate, FrameRef, FrameSource, FrameView, FramesError, Picture, PictureError, PictureLane, PictureLaneInput, PictureSize,
    PixelFormat, Plane, YuvColour,
};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport};

use crate::{ns, view};

const NS: i64 = 1_000_000_000;

fn plane(w: u32, h: u32) -> Plane {
    Plane { data: vec![128; (w * h) as usize], stride: w }
}

fn picture() -> Arc<Picture> {
    Arc::new(Picture::new(4, 2, PixelFormat::I420, YuvColour::default(), vec![plane(4, 2), plane(2, 1), plane(2, 1)]).expect("valid"))
}

/// Frames at a fixed rate on the ns clock, pictures only for the ordinals marked decoded; every ask is logged.
struct Video {
    index: FixedRate,
    decoded: Mutex<Option<BTreeSet<u64>>>,
    asked: Mutex<Vec<(u64, PictureSize)>>,
    picture: Arc<Picture>,
}

impl Video {
    /// `len` frames at `num / den` ns a frame from `start`, all decoded.
    fn new(start: i64, (num, den): (u64, u64), len: u64) -> Self {
        let period = Period::new(Ratio64::new(num, den).expect("a fraction"));
        Self {
            index: FixedRate {
                timing: SeriesTiming { start: Tick(start), period },
                len,
                keyframe_every: 0,
            },
            decoded: Mutex::new(None),
            asked: Mutex::new(Vec::new()),
            picture: picture(),
        }
    }

    fn only(&self, decoded: impl IntoIterator<Item = u64>) {
        *self.decoded.lock().expect("lock") = Some(decoded.into_iter().collect());
    }

    fn asked(&self) -> Vec<(u64, PictureSize)> {
        core::mem::take(&mut *self.asked.lock().expect("lock"))
    }
}

impl FrameSource for Video {
    fn clock(&self) -> ClockKey {
        ClockKey(1)
    }
    fn len(&self) -> u64 {
        self.index.len
    }
    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.index.frame(ordinal)
    }
    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.index.ordinal_at(t)
    }
    fn size(&self) -> [u32; 2] {
        [160, 90]
    }
    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>> {
        self.asked.lock().expect("lock").push((ordinal, size));
        let decoded = self.decoded.lock().expect("lock");
        (ordinal < self.index.len && decoded.as_ref().is_none_or(|d| d.contains(&ordinal))).then(|| Arc::clone(&self.picture))
    }
}

fn lane(video: &Video, (start_s, span_s): (f64, f64), len_px: f64, o: Orientation, cursor: Option<Tick>) -> PictureLane {
    let v = view(start_s, span_s);
    let axis = TimeAxis::new(v.clock(), v.window(), Viewport::new(len_px).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let mut lane = PictureLane::default();
    let input = PictureLaneInput {
        clock: v.clock(),
        axis: &axis,
        orientation: o,
        thickness: 45.0,
        pixels_per_point: 2.0,
        cursor,
    };
    lane.layout(video, &input).expect("laid out");
    lane
}

#[test]
fn a_picture_is_refused_unless_its_planes_hold_its_rows() {
    let ok = |w, h, planes| Picture::new(w, h, PixelFormat::I420, YuvColour::default(), planes);
    assert!(ok(5, 3, vec![plane(5, 3), plane(3, 2), plane(3, 2)]).is_ok(), "odd sides round chroma up");
    assert_eq!(ok(0, 3, vec![]).err(), Some(PictureError::Size { width: 0, height: 3 }));
    assert_eq!(ok(4, 2, vec![plane(4, 2)]).err(), Some(PictureError::Planes { want: 3, got: 1 }));
    let short = Plane { data: vec![0; 7], stride: 4 };
    assert_eq!(
        ok(4, 2, vec![short, plane(2, 1), plane(2, 1)]).err(),
        Some(PictureError::Short { plane: 0, len: 7, need: 8 })
    );
    let narrow = Plane { data: vec![0; 8], stride: 3 };
    assert_eq!(
        ok(4, 2, vec![narrow, plane(2, 1), plane(2, 1)]).err(),
        Some(PictureError::Stride { plane: 0, stride: 3, row_bytes: 4 })
    );
    let nv12 = Picture::new(4, 2, PixelFormat::Nv12, YuvColour::default(), vec![plane(4, 2), plane(2, 1)]);
    assert_eq!(
        nv12.err(),
        Some(PictureError::Stride { plane: 1, stride: 2, row_bytes: 4 }),
        "NV12's chroma is two bytes a texel"
    );
    let padded = Plane { data: vec![0; 2 * 8 - 4], stride: 8 };
    assert!(ok(4, 2, vec![padded, plane(2, 1), plane(2, 1)]).is_ok(), "the last row needs no padding");
}

#[test]
fn a_fixed_rate_index_tiles_time_without_gaps_at_59_94_fps() {
    // 60000/1001 fps on a 1 ns clock: 1001/60 ms a frame, 16 683 333.3 ns
    let v = Video::new(1_000, (1_001_000_000, 60), 1_000);
    let mut end = Tick(1_000);
    for i in 0..1_000 {
        let f = v.frame(i).expect("indexed");
        assert_eq!(f.span.start(), end, "frame {i} starts where {} ended", i.saturating_sub(1));
        assert_eq!(v.ordinal_at(f.span.start()), Some(i), "its own start");
        assert_eq!(v.ordinal_at(Tick(f.span.end().0 - 1)), Some(i), "its last tick");
        end = f.span.end();
    }
    assert_eq!(end, Tick(1_000 + 16_683_333_333), "1000 frames are 16.683 s, rounded down");
    assert_eq!(v.ordinal_at(Tick(999)), None, "before frame 0");
    assert_eq!(v.ordinal_at(Tick(NS * 100)), Some(999), "past the end: the last");
    assert_eq!(v.frame_at(Tick(NS * 100)), None, "but nothing is shown there");
    assert_eq!(v.frame(1_000), None);
    let keys = FixedRate { keyframe_every: 30, ..v.index };
    assert!(keys.frame(60).is_some_and(|f| f.keyframe) && keys.frame(61).is_some_and(|f| !f.keyframe));
}

#[test]
fn zoomed_in_each_frame_has_its_own_tile_at_its_time() {
    // 25 fps, 250 ms on 1000 points: a frame is 160 points, a 16:9 tile at 45 points 80
    let video = Video::new(0, (40_000_000, 1), 1_000);
    let l = lane(&video, (0.0, 0.25), 1_000.0, Orientation::Horizontal, Some(Tick(50_000_000)));
    assert_eq!(l.step, 1);
    assert_eq!(l.tile_along, 80.0);
    assert_eq!(l.tiles.len(), 7, "frames 0 to 6 over 250 ms; 6 starts at 240 ms");
    for (i, t) in l.tiles.iter().enumerate() {
        assert_eq!(t.frame.ordinal, i as u64);
        assert!((t.along0 - 160.0 * i as f64).abs() < 1e-6 && (t.along1 - t.along0 - 160.0).abs() < 1e-6, "{t:?}");
        assert_eq!(t.picture_end(l.tile_along), t.along0 + 80.0, "the picture at its aspect, the rest of the cell bare");
    }
    let at: Vec<u64> = l.tiles.iter().filter(|t| t.at_cursor).map(|t| t.frame.ordinal).collect();
    assert_eq!(at, [1], "50 ms is in frame 1");
    let asked = video.asked();
    assert!(
        asked.iter().all(|(_, s)| *s == PictureSize::Thumb { height_px: 90 }),
        "the lane's height in pixels: {asked:?}"
    );
}

#[test]
fn zoomed_out_a_tile_stands_for_a_power_of_two_of_frames_and_a_pan_keeps_them() {
    // 25 fps, 40 s on 800 points: 1000 frames over 10 tiles of 80 points, 100 a tile, so 128
    let video = Video::new(0, (40_000_000, 1), 10_000);
    let l = lane(&video, (100.0, 40.0), 800.0, Orientation::Horizontal, None);
    assert_eq!(l.step, 128);
    let firsts: Vec<u64> = l.tiles.iter().map(|t| t.frame.ordinal).collect();
    assert!(firsts.iter().all(|o| o % 128 == 0), "{firsts:?}");
    assert!(
        l.tiles.first().is_some_and(|t| t.along0 <= 0.0) && l.tiles.last().is_some_and(|t| t.along1 >= 800.0),
        "the window covered"
    );
    assert!(l.tiles.iter().all(|t| t.frames == 128));
    let panned = lane(&video, (103.0, 40.0), 800.0, Orientation::Horizontal, None);
    let shared: Vec<u64> = panned.tiles.iter().map(|t| t.frame.ordinal).filter(|o| firsts.contains(o)).collect();
    assert!(shared.len() >= firsts.len() - 1, "a pan keeps the frames: {firsts:?} then {:?}", panned.tiles);
    let second = *shared.get(1).expect("two shared");
    let moved = panned.tiles.iter().find(|t| t.frame.ordinal == second).expect("shared");
    let was = l.tiles.iter().find(|t| t.frame.ordinal == second).expect("shared");
    assert!((was.along0 - moved.along0 - 60.0).abs() < 1e-6, "3 s is 60 points: {was:?} {moved:?}");
}

#[test]
fn time_down_a_tile_is_as_long_as_the_picture_is_high() {
    let video = Video::new(0, (40_000_000, 1), 1_000);
    let l = lane(&video, (0.0, 1.0), 1_000.0, Orientation::Vertical, None);
    assert!((l.tile_along - 45.0 * 90.0 / 160.0).abs() < 1e-9, "{}", l.tile_along);
    assert_eq!(l.step, 1, "a frame is 40 points along, the picture 25");
    let asked = video.asked();
    assert!(asked.iter().all(|(_, s)| *s == PictureSize::Thumb { height_px: 51 }), "{asked:?}");
}

#[test]
fn tiles_waiting_for_their_picture_are_counted_and_the_lane_stays_bounded() {
    let video = Video::new(0, (40_000_000, 1), 1_000);
    video.only([0, 2]);
    let l = lane(&video, (0.0, 0.25), 1_000.0, Orientation::Horizontal, None);
    assert_eq!(l.waiting, 5);
    assert!(l.tiles.iter().filter(|t| t.picture.is_some()).map(|t| t.frame.ordinal).eq([0, 2]));
    let huge = Video::new(0, (1, 1), u64::MAX / 2);
    let wide = lane(&huge, (0.0, 1e9), 1e6, Orientation::Horizontal, None);
    assert!(wide.tiles.len() <= eventfull_view::frames::TILES_MAX, "{}", wide.tiles.len());
}

#[test]
fn a_source_on_another_clock_is_refused() {
    struct Other(Video);
    impl FrameSource for Other {
        fn clock(&self) -> ClockKey {
            ClockKey(9)
        }
        fn len(&self) -> u64 {
            self.0.len()
        }
        fn frame(&self, o: u64) -> Option<FrameRef> {
            self.0.frame(o)
        }
        fn ordinal_at(&self, t: Tick) -> Option<u64> {
            self.0.ordinal_at(t)
        }
        fn size(&self) -> [u32; 2] {
            self.0.size()
        }
        fn picture(&self, o: u64, s: PictureSize) -> Option<Arc<Picture>> {
            self.0.picture(o, s)
        }
    }
    let v = view(0.0, 1.0);
    let axis = TimeAxis::new(v.clock(), v.window(), Viewport::new(100.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let input = PictureLaneInput {
        clock: &ns(),
        axis: &axis,
        orientation: Orientation::Horizontal,
        thickness: 45.0,
        pixels_per_point: 1.0,
        cursor: None,
    };
    let refused = PictureLane::default().layout(&Other(Video::new(0, (1, 1), 1)), &input);
    assert_eq!(refused, Err(FramesError::Clock { view: ClockKey(1), source: ClockKey(9) }));
}

#[test]
fn the_frame_view_holds_the_last_picture_while_the_cursors_frame_decodes() {
    let video = Video::new(0, (40_000_000, 1), 100);
    let mut fv = FrameView::new();
    assert!(fv.update(&video, None).is_none(), "no cursor, nothing");
    let s = fv.update(&video, Some(Tick(45_000_000))).expect("frame 1");
    assert_eq!((s.frame.ordinal, s.current), (1, true));
    assert_eq!(video.asked(), [(1, PictureSize::Full)]);
    fv.update(&video, Some(Tick(46_000_000)));
    assert!(video.asked().is_empty(), "the same frame asks nothing again");
    video.only([1]);
    let s = fv.update(&video, Some(Tick(85_000_000))).expect("held");
    assert_eq!((s.frame.ordinal, s.current), (1, false), "frame 2 decodes; frame 1 is held");
    assert_eq!(fv.waiting().map(|f| f.ordinal), Some(2));
    video.only([1, 2]);
    let s = fv.update(&video, Some(Tick(85_000_000))).expect("frame 2");
    assert_eq!((s.frame.ordinal, s.current), (2, true));
    assert!(fv.update(&video, Some(Tick(NS * 10))).is_none(), "past the last frame, nothing");
    assert!(fv.update(&video, Some(Tick(-1))).is_none(), "before the first");
}
