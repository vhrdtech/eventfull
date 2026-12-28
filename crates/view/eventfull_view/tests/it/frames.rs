//! Video frames from the host (TL-38): the fixed-rate index, the picture lane at zoom and the frame
//! view at the cursor.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::task::Poll;

use eventfull_picture::{FixedRate, FrameIndex, FrameRef, KeyRef, Picture, PixelFormat, Plane, YuvColour};
use eventfull_time::{ClockKey, Period, Ratio64, SeriesTiming, Tick};
use eventfull_view::frames::{
    FrameSource, FrameView, FramesError, FullPicture, PICTURE_ZOOM_MAX, PictureLane, PictureLaneInput, PictureSize, PictureZoom,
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
    fn index(&self) -> &dyn FrameIndex {
        &self.index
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

fn lane(video: &dyn FrameSource, (start_s, span_s): (f64, f64), len_px: f64, o: Orientation, cursor: Option<Tick>) -> PictureLane {
    let v = view(start_s, span_s);
    let axis = TimeAxis::new(v.clock(), v.window(), Viewport::new(len_px).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let mut lane = PictureLane::default();
    let input = PictureLaneInput {
        clock: v.clock(),
        map: None,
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
fn a_fixed_rate_index_tiles_time_without_gaps_at_59_94_fps() {
    // 60000/1001 fps on a 1 ns clock: 1001/60 ms a frame, 16 683 333.3 ns
    let v = Video::new(1_000, (1_001_000_000, 60), 1_000).index;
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
    let source = Video::new(1_000, (1_001_000_000, 60), 1_000);
    assert_eq!(source.poll_frame_at(Tick(NS * 100)), Poll::Ready(None), "but nothing is shown there");
    assert_eq!(v.frame(1_000), None);
    let keys = FixedRate { keyframe_every: 30, ..v };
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
        assert_eq!(t.ordinal, i as u64);
        assert!((t.along0 - 160.0 * i as f64).abs() < 1e-6 && (t.along1 - t.along0 - 160.0).abs() < 1e-6, "{t:?}");
        assert_eq!(t.picture_end(l.tile_along), t.along0 + 80.0, "the picture at its aspect, the rest of the cell bare");
    }
    let at: Vec<u64> = l.tiles.iter().filter(|t| t.at_cursor).map(|t| t.ordinal).collect();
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
    let firsts: Vec<u64> = l.tiles.iter().map(|t| t.ordinal).collect();
    assert!(firsts.iter().all(|o| o % 128 == 0), "{firsts:?}");
    assert!(
        l.tiles.first().is_some_and(|t| t.along0 <= 0.0) && l.tiles.last().is_some_and(|t| t.along1 >= 800.0),
        "the window covered"
    );
    assert!(l.tiles.iter().all(|t| t.frames == 128));
    let panned = lane(&video, (103.0, 40.0), 800.0, Orientation::Horizontal, None);
    let shared: Vec<u64> = panned.tiles.iter().map(|t| t.ordinal).filter(|o| firsts.contains(o)).collect();
    assert!(shared.len() >= firsts.len() - 1, "a pan keeps the frames: {firsts:?} then {:?}", panned.tiles);
    let second = *shared.get(1).expect("two shared");
    let moved = panned.tiles.iter().find(|t| t.ordinal == second).expect("shared");
    let was = l.tiles.iter().find(|t| t.ordinal == second).expect("shared");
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
    assert!(l.tiles.iter().filter(|t| t.picture.is_some()).map(|t| t.ordinal).eq([0, 2]));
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
        fn index(&self) -> &dyn FrameIndex {
            self.0.index()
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
        map: None,
        axis: &axis,
        orientation: Orientation::Horizontal,
        thickness: 45.0,
        pixels_per_point: 1.0,
        cursor: None,
    };
    let refused = PictureLane::default().layout(&Other(Video::new(0, (1, 1), 1)), &input);
    assert_eq!(refused, Err(FramesError::Clock { view: ClockKey(1), source: ClockKey(9) }));
}

/// A video whose frames show a stand-in until their own picture is given.
struct Previewed {
    video: Video,
    own: Mutex<Option<Arc<Picture>>>,
}

impl FrameSource for Previewed {
    fn clock(&self) -> ClockKey {
        self.video.clock()
    }
    fn index(&self) -> &dyn FrameIndex {
        self.video.index()
    }
    fn size(&self) -> [u32; 2] {
        self.video.size()
    }
    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>> {
        self.full_picture(ordinal).filter(|_| size == PictureSize::Full).map(|f| f.picture)
    }
    fn full_picture(&self, ordinal: u64) -> Option<FullPicture> {
        let own = self.own.lock().expect("lock").clone();
        let stand_in = own.is_none();
        let picture = own.or_else(|| self.video.picture(ordinal, PictureSize::Full))?;
        Some(FullPicture { picture, stand_in })
    }
}

#[test]
fn the_frame_view_replaces_a_stand_in_with_the_frames_own_picture() {
    let source = Previewed {
        video: Video::new(0, (40_000_000, 1), 100),
        own: Mutex::new(None),
    };
    let mut fv = FrameView::new();
    let s = fv.update(&source, Some(Tick(45_000_000))).expect("the stand-in");
    assert_eq!((s.frame.ordinal, s.current, s.stand_in), (1, true, true));
    let stand_in = Arc::clone(&s.picture);
    let s = fv.update(&source, Some(Tick(45_000_000))).expect("still the stand-in");
    assert!(s.stand_in && Arc::ptr_eq(&s.picture, &stand_in), "asked again, the same stand-in");
    *source.own.lock().expect("lock") = Some(picture());
    let s = fv.update(&source, Some(Tick(45_000_000))).expect("its own picture");
    assert!(!s.stand_in && !Arc::ptr_eq(&s.picture, &stand_in), "the frame's own picture replaces it");
    source.video.asked();
    fv.update(&source, Some(Tick(46_000_000)));
    assert!(source.video.asked().is_empty(), "the frame's own picture asks nothing again");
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

/// A video whose index reads its groups as a file-backed one does: a frame answers from memory once its group (the
/// frames from one key to the next) is released, the keys and the last group always. Its blocking calls panic, so a
/// layout that waited for a read fails.
struct Gated {
    video: Video,
    released: Mutex<bool>,
    asked: Mutex<BTreeSet<u64>>,
    /// Whether its keys are numbered: one that reads them still answers pending for each.
    numbered: bool,
}

impl Gated {
    /// `len` frames at 25 fps, a key every `every`.
    fn new(every: u64, len: u64) -> Self {
        let mut video = Video::new(0, (40_000_000, 1), len);
        video.index.keyframe_every = every;
        Self {
            video,
            released: Mutex::new(false),
            asked: Mutex::new(BTreeSet::new()),
            numbered: true,
        }
    }

    fn release(&self) {
        *self.released.lock().expect("lock") = true;
    }

    fn asked(&self) -> BTreeSet<u64> {
        core::mem::take(&mut *self.asked.lock().expect("lock"))
    }

    /// Whether frame `o` is in memory; its group asked where not.
    fn held(&self, o: u64) -> bool {
        let every = self.video.index.keyframe_every;
        let (g, last) = (o / every, (self.video.index.len - 1) / every);
        let held = *self.released.lock().expect("lock") || g == last;
        if !held {
            self.asked.lock().expect("lock").insert(g);
        }
        held
    }
}

impl FrameIndex for Gated {
    fn len(&self) -> u64 {
        self.video.index.len
    }
    fn frame(&self, _: u64) -> Option<FrameRef> {
        panic!("a blocking call: the layout waited for a read")
    }
    fn ordinal_at(&self, _: Tick) -> Option<u64> {
        panic!("a blocking call: the layout waited for a read")
    }
    fn poll_frame(&self, ordinal: u64) -> Poll<Option<FrameRef>> {
        let f = self.video.index.frame(ordinal);
        if f.is_some() && !self.held(ordinal) {
            Poll::Pending
        } else {
            Poll::Ready(f)
        }
    }
    fn poll_ordinal_at(&self, t: Tick) -> Poll<Option<u64>> {
        match self.video.index.ordinal_at(t) {
            Some(o) if !self.held(o) => Poll::Pending,
            o => Poll::Ready(o),
        }
    }
    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        if !self.numbered {
            return Poll::Pending;
        }
        self.video.index.poll_keys_len()
    }
    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        if !self.numbered {
            return Poll::Pending;
        }
        self.video.index.poll_key(index)
    }
    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        if !self.numbered {
            return Poll::Pending;
        }
        self.video.index.poll_key_at(t)
    }
}

impl FrameSource for Gated {
    fn clock(&self) -> ClockKey {
        ClockKey(1)
    }
    fn index(&self) -> &dyn FrameIndex {
        self
    }
    fn size(&self) -> [u32; 2] {
        self.video.size()
    }
    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>> {
        self.video.picture(ordinal, size)
    }
}

/// Where each tile is: its frame, its frames, its cell.
fn cells(l: &PictureLane) -> Vec<(u64, u64, f64, f64)> {
    l.tiles.iter().map(|t| (t.ordinal, t.frames, t.along0, t.along1)).collect()
}

#[test]
fn a_layout_never_waits_for_a_read_and_lays_out_what_is_read() {
    // 25 fps, a key every 50 frames; 10 s on 1000 points: 6 keys under 12 tiles of 80 points, so by frames
    let gated = Gated::new(50, 10_000);
    let l = lane(&gated, (100.0, 10.0), 1_000.0, Orientation::Horizontal, None);
    assert!(!l.by_keys, "a tile is less than a key");
    assert!(l.tiles.is_empty() && l.reading > 0, "nothing read yet: {} reading", l.reading);
    let asked = gated.asked();
    assert!(
        !asked.is_empty() && asked.iter().all(|g| (49..=56).contains(g)),
        "the groups of the tiles about the window asked: {asked:?}"
    );
    gated.release();
    let read = lane(&gated, (100.0, 10.0), 1_000.0, Orientation::Horizontal, None);
    assert_eq!(read.reading, 0);
    let mut whole = Video::new(0, (40_000_000, 1), 10_000);
    whole.index.keyframe_every = 50;
    let plain = lane(&whole, (100.0, 10.0), 1_000.0, Orientation::Horizontal, None);
    assert_eq!((read.step, cells(&read)), (plain.step, cells(&plain)), "once read, as from an index in memory");
}

#[test]
fn while_the_keys_are_read_a_lane_zoomed_in_is_tiled_by_frames_and_one_zoomed_out_waits() {
    // 25 fps, a key every 50 frames, tiles of 80 points on 1000: 2 s are 4 frames a tile
    let near = (100.0, 2.0);
    let mut gated = Gated::new(50, 25 * 4_000);
    let plain = {
        gated.release();
        lane(&gated, near, 1_000.0, Orientation::Horizontal, None)
    };
    gated.numbered = false;
    let l = lane(&gated, near, 1_000.0, Orientation::Horizontal, None);
    assert!(!l.tiles.is_empty(), "tiles while the keys are read");
    assert_eq!((l.by_keys, l.step, l.reading, cells(&l)), (false, plain.step, 0, cells(&plain)));

    // 600 s are 32 keys a tile: tiles by frames would ask for a group each, so none is asked but those at the ends
    let mut gated = Gated::new(50, 25 * 4_000);
    gated.numbered = false;
    for released in [false, true] {
        if released {
            gated.release();
        }
        let far = lane(&gated, (1_000.0, 600.0), 800.0, Orientation::Horizontal, None);
        assert!(far.tiles.is_empty() && far.reading > 0, "it waits: {far:?}");
        assert!(gated.asked().len() <= 2, "the groups at the window's ends");
    }
    gated.numbered = true;
    let far = lane(&gated, (1_000.0, 600.0), 800.0, Orientation::Horizontal, None);
    assert_eq!((far.by_keys, far.step, far.reading), (true, 32, 0), "once numbered, by keys");
}

/// Tiles of `l` that `panned` keeps, each checked to have moved back by `points`.
fn kept_under_pan(l: &PictureLane, panned: &PictureLane, points: f64) -> usize {
    let moved: Vec<(u64, f64)> = panned.tiles.iter().map(|t| (t.ordinal, t.along0)).collect();
    let mut shared = 0;
    for t in &l.tiles {
        if let Some((_, along0)) = moved.iter().find(|(o, _)| *o == t.ordinal) {
            assert!((t.along0 - along0 - points).abs() < 1e-6, "moved by {points} points: {t:?} at {along0}");
            shared += 1;
        }
    }
    shared
}

#[test]
fn zoomed_out_past_a_key_a_tile_tiles_stand_for_keys_and_a_pan_keeps_them() {
    // 25 fps, a key every 2 s; 600 s on 800 points: 300 keys over 10 tiles of 80 points, 30 a tile, so 32
    let gated = Gated::new(50, 25 * 4_000);
    let cursor = Tick(1_300 * NS);
    let l = lane(&gated, (1_000.0, 600.0), 800.0, Orientation::Horizontal, Some(cursor));
    assert!(l.by_keys);
    assert_eq!((l.step, l.reading, l.waiting), (32, 0, 0));
    assert!(gated.asked().is_empty(), "no frame between keys asked");
    let per_tile = 32.0 * 2.0 * 800.0 / 600.0;
    for t in &l.tiles {
        assert_eq!((t.ordinal % 1_600, t.frames), (0, 1_600), "{t:?}");
        assert!((t.along1 - t.along0 - per_tile).abs() < 1e-6, "a cell from a key to the next tile's: {t:?}");
    }
    assert!(
        l.tiles.first().is_some_and(|t| t.along0 <= 0.0) && l.tiles.last().is_some_and(|t| t.along1 >= 800.0),
        "the window covered"
    );
    let at: Vec<u64> = l.tiles.iter().filter(|t| t.at_cursor).map(|t| t.ordinal).collect();
    assert_eq!(at, [1_300 * 25 / 1_600 * 1_600], "the cursor's tile");
    let panned = lane(&gated, (1_007.0, 600.0), 800.0, Orientation::Horizontal, None);
    let shared = kept_under_pan(&l, &panned, 7.0 * 800.0 / 600.0);
    assert!(shared + 1 >= l.tiles.len(), "a pan keeps the tiles: {shared} of {}", l.tiles.len());
    // the whole video: the last tile ends with the last frame
    let whole = lane(&gated, (0.0, 4_000.0), 800.0, Orientation::Horizontal, None);
    let last = whole.tiles.last().expect("tiles");
    assert_eq!(last.ordinal + last.frames, 100_000, "{last:?}");
    assert!((last.along1 - 800.0).abs() < 1e-6, "{last:?}");
    assert!(gated.asked().is_empty());
}

#[test]
fn tiles_whose_frame_step_reaches_a_key_stand_for_keys() {
    // 25 fps, a key every 2 s, tiles of 80 points on 1000: 20 s is 40 frames a tile, a step of 64 past a key's 50
    let gated = Gated::new(50, 25 * 600);
    let l = lane(&gated, (100.0, 20.0), 1_000.0, Orientation::Horizontal, None);
    assert!(l.by_keys, "{l:?}");
    assert_eq!((l.step, l.reading), (1, 0));
    assert!(gated.asked().is_empty(), "no frame between keys asked");
    assert!(l.tiles.iter().all(|t| t.ordinal % 50 == 0 && t.frames == 50), "a tile a key: {:?}", cells(&l));
    assert!(
        l.tiles.first().is_some_and(|t| t.along0 <= 0.0) && l.tiles.last().is_some_and(|t| t.along1 >= 1_000.0),
        "the window covered"
    );
    // 12 s is 24 frames a tile, a step of 32 short of a key: by frames
    let finer = lane(&gated, (100.0, 12.0), 1_000.0, Orientation::Horizontal, None);
    assert!(!finer.by_keys, "{finer:?}");
}

#[test]
fn the_frame_view_holds_its_picture_while_the_cursors_frame_is_read() {
    let gated = Gated::new(50, 1_000);
    let mut fv = FrameView::new();
    let s = fv.update(&gated, Some(Tick(39 * NS))).expect("the last group is in memory");
    assert_eq!((s.frame.ordinal, s.current), (975, true));
    assert!(fv.update(&gated, Some(Tick(NS))).is_some_and(|s| !s.current && s.frame.ordinal == 975), "held");
    assert!(fv.reading() && fv.waiting().is_none(), "frame 25 is read");
    gated.release();
    let s = fv.update(&gated, Some(Tick(NS))).expect("read");
    assert_eq!((s.frame.ordinal, s.current, fv.reading()), (25, true, false));
}

/// An index that grew past the length it gave: its frames answer up to `answered`, its length says `len`.
struct GrewMidLayout {
    video: Video,
    len: u64,
}

impl FrameIndex for GrewMidLayout {
    fn len(&self) -> u64 {
        self.len
    }
    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.video.index.frame(ordinal)
    }
    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.video.index.ordinal_at(t)
    }
    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        self.video.index.poll_keys_len()
    }
    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        self.video.index.poll_key(index)
    }
    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        self.video.index.poll_key_at(t)
    }
}

impl FrameSource for GrewMidLayout {
    fn clock(&self) -> ClockKey {
        ClockKey(1)
    }
    fn index(&self) -> &dyn FrameIndex {
        self
    }
    fn size(&self) -> [u32; 2] {
        self.video.size()
    }
    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>> {
        self.video.picture(ordinal, size)
    }
}

#[test]
fn frames_past_the_length_a_layout_was_given_wait_for_the_next() {
    // 25 fps, a key every 2 s, frames to 4 s answered, a length of 2 s: by frames, the window's tiles stop at frame 49
    let mut video = Video::new(0, (40_000_000, 1), 100);
    video.index.keyframe_every = 50;
    let grew = GrewMidLayout { video, len: 50 };
    let l = lane(&grew, (1.5, 2.0), 1_000.0, Orientation::Horizontal, None);
    assert!(!l.by_keys && l.step > 1, "{l:?}");
    let last = l.tiles.last().expect("tiles");
    assert!(last.ordinal + last.frames <= 50, "{last:?}");
}

/// The part of the picture under the view's point `at`, as fractions of the picture.
fn under(zoom: &PictureZoom, view: [f64; 2], size: [u32; 2], at: [f64; 2]) -> [f64; 2] {
    let [x, y, w, h] = zoom.placed(view, size).expect("placed");
    [(at[0] - x) / w, (at[1] - y) / h]
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
}

#[test]
fn a_picture_zooms_about_a_point_pans_to_its_edges_and_fits_again() {
    let (view, size) = ([300.0, 200.0], [16, 8]);
    let mut z = PictureZoom::default();
    assert_eq!(z.placed(view, size), Some([0.0, 25.0, 300.0, 150.0]), "fitted and centred");
    let at = [90.0, 80.0];
    let was = under(&z, view, size, at);
    z.zoom_about(view, size, at, 2.0);
    assert_eq!(z.zoom(), 2.0);
    assert!(near(under(&z, view, size, at), was), "the point under the pointer stays");
    z.pan(view, size, [10_000.0, 10_000.0]);
    assert_eq!(z.placed(view, size), Some([0.0, 0.0, 600.0, 300.0]), "no gap at the left and top");
    z.pan(view, size, [-10_000.0, -10_000.0]);
    let [x, y, w, h] = z.placed(view, size).expect("placed");
    assert!(
        near([x, y], [-300.0, -100.0]) && near([w, h], [600.0, 300.0]),
        "nor at the right and bottom: {x} {y}"
    );
    z.zoom_about(view, size, at, 1e9);
    assert!((z.zoom() - PICTURE_ZOOM_MAX).abs() < 1e-9, "{}", z.zoom());
    z.zoom_about(view, size, at, 1e-9);
    assert!(z.is_fit());
    assert_eq!(z.placed(view, size), Some([0.0, 25.0, 300.0, 150.0]), "zoomed out it is fitted");
    z.zoom_about(view, size, at, 3.0);
    z.fit();
    assert_eq!(z, PictureZoom::default());
}

#[test]
fn a_picture_zoom_ignores_what_has_no_place() {
    let mut z = PictureZoom::default();
    assert_eq!(z.placed([0.0, 200.0], [16, 8]), None);
    for factor in [f64::NAN, 0.0, -2.0, f64::INFINITY] {
        z.zoom_about([300.0, 200.0], [16, 8], [1.0, 1.0], factor);
    }
    assert_eq!(z, PictureZoom::default());
}
