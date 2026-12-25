//! Lanes of a camera on its media clock, mapped to the view's host clock by a map track (TL-23): drawn through the
//! store's route, in the view's own lane group. The host hands the camera's frames for its frames track, whose lane
//! then shows them as tiles (TL-38).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_picture::{FrameIndex, Picture};
use eventfull_sample_decoders::video::SampleVideo;
use eventfull_samples::store::{MEDIA_AT, MEDIA_CLOCK, MEDIA_FRAME, MEDIA_FRAMES, MEDIA_SLOPE, SampleStore};
use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, SampleRate, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;
use eventfull_view::Window;
use eventfull_view::frames::{FrameSource, PictureSize};
use exact_units::Magnitude;

use crate::widget::{State, harness_of, settle, state_of};

/// Where the window starts on the host clock, ns.
const WINDOW_AT_NS: i64 = 300_000_000;
/// The window's span, s: a hundred of the level's samples, drawn as lines through them.
const WINDOW_S: f64 = 0.1;

/// The harness over the camera's store, its window [WINDOW_S] from [WINDOW_AT_NS] on the host clock.
fn camera() -> egui_kittest::Harness<'static, State> {
    let mut h = harness_of(state_of(SampleStore::with_media_clock(4).expect("sample store")));
    let host = h.state().view.clock().key();
    let w = Window::new(AxisAnchor::new(host, Tick(WINDOW_AT_NS)), FloatSecs::of(0.0), FloatSecs::of(WINDOW_S)).expect("a window");
    h.state_mut().view.set_window(w).expect("set");
    settle(&mut h, 8);
    h
}

/// Points along the body `t` gives `track` of media tick `t`, through the camera's map.
fn along_of(t: &Timeline, track: eventfull_core::TrackId, media: i64) -> f64 {
    let w = f64::from(t.lane_rect(track).expect("on screen").width());
    let (num, den) = MEDIA_SLOPE;
    let host = MEDIA_AT.0 as f64 + media as f64 * num as f64 / den as f64;
    (host - WINDOW_AT_NS as f64) * 1e-9 / WINDOW_S * w
}

/// The camera's sound level, on its media clock, is drawn in the view's group through the map: each sample at its
/// host time, the media clock's 0.1 % drift included, which a bare offset would miss by up to a point.
#[test]
fn a_series_on_a_mapped_clock_is_drawn_through_its_route() {
    let h = camera();
    let [_, level] = h.state().sample.media.expect("the camera's tracks");
    let t = h.state().timeline.as_ref().expect("timeline");
    let groups = &t.lanes().groups;
    assert!(
        groups.iter().all(|g| g.clock != MEDIA_CLOCK),
        "no group of its own: the media clock maps to the host's"
    );
    let Some(Body::Series(lane)) = t.body(level) else {
        panic!("the level laid out: {:?}", t.lane_error(level))
    };
    assert!(lane.points.len() > 90, "lines through the window's samples: {}", lane.points.len());
    let mut worst: f64 = 0.0;
    for p in &lane.points {
        worst = worst.max((p.along - along_of(t, level, p.tick)).abs());
    }
    assert!(worst < 0.01, "each sample at its mapped time, off by {worst} points at most");
    let last = lane.points.last().expect("points");
    let offset_only = along_of(t, level, 0) + (last.tick as f64) * 1e-9 / WINDOW_S * f64::from(t.lane_rect(level).expect("lane").width());
    assert!((last.along - offset_only).abs() > 0.5, "the drift counts: {} vs {offset_only}", last.along);
}

/// The camera's frames, 25 a second on its media clock from its start, 160 × 90.
pub(crate) fn video() -> Arc<SampleVideo> {
    let clock = eventfull_samples::store::media_clock().expect("the media clock");
    let rate = SampleRate::new(Magnitude::ratio(25, 1));
    Arc::new(SampleVideo::new(&clock, Tick(0), rate, MEDIA_FRAMES.cast_unsigned(), [160, 90]).expect("an exact period"))
}

/// The camera's frames track, once the host handed `frames` for it and the timeline settled.
pub(crate) fn with_frames(h: &mut egui_kittest::Harness<'static, State>, frames: Option<Arc<dyn FrameSource>>) -> eventfull_core::TrackId {
    let [track, _] = h.state().sample.media.expect("the camera's tracks");
    h.state_mut().timeline.as_mut().expect("timeline").set_frames(track, frames);
    settle(h, 8);
    track
}

/// The host hands the camera's frames for its frames track: the lane shows them as tiles, each frame's at its host
/// time through the map, the cursor's frame outlined, as large as the level's lane; taken back, the lane is the
/// track's events lane again, drawn through the route too (CORE-28).
#[test]
fn a_track_with_frames_shows_them_through_its_route() {
    let mut h = camera();
    let [frames, level] = h.state().sample.media.expect("the camera's tracks");
    let t = h.state().timeline.as_ref().expect("timeline");
    let events = |t: &Timeline| match t.body(frames) {
        Some(Body::Events(lane)) => Some(lane.marks.len()),
        _ => None,
    };
    let before = events(t);
    assert!(before.is_some_and(|n| n > 0), "its events lane through the route: {:?}", t.lane_error(frames));
    // host 0.35 s is media 99.9 ms: frame 2
    h.state_mut().view.set_cursor(Some(Tick(350_000_000)));
    with_frames(&mut h, Some(video()));
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Pictures(lane)) = t.body(frames) else {
        panic!("a picture lane: {:?}", t.lane_error(frames))
    };
    assert!(lane.tiles.len() >= 3, "the window's frames: {:?}", lane.tiles.len());
    assert_eq!(lane.step, 1, "zoomed in, a tile shows its own frame");
    for tile in &lane.tiles {
        let want = along_of(t, frames, tile.ordinal.cast_signed() * MEDIA_FRAME.0);
        assert!((tile.along0 - want).abs() < 0.01, "frame {} at {} points, {want} wanted", tile.ordinal, tile.along0);
        assert!(tile.picture.is_some(), "frame {} shows its picture", tile.ordinal);
    }
    let at: Vec<u64> = lane.tiles.iter().filter(|t| t.at_cursor).map(|t| t.ordinal).collect();
    assert!(!at.is_empty() && at.iter().all(|o| *o == 2), "the cursor's frame outlined: {at:?}");
    let height = |track| t.lane_rect(track).expect("on screen").height();
    assert_eq!(height(frames), height(level), "as large as a series lane");
    with_frames(&mut h, None);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(events(t), before, "its events lane again");
}

/// The camera's frames, their pictures given only once [Self::ready] is set: a host still decoding.
struct Late {
    video: Arc<SampleVideo>,
    ready: AtomicBool,
}

impl FrameSource for Late {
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
        self.ready.load(Ordering::Relaxed).then(|| self.video.picture(ordinal, size)).flatten()
    }
}

/// A picture the host decodes after the lane was laid out shows on the next frame, as the host's repaint asks: the
/// lane is tiled each frame, though the draw list is not laid out again.
#[test]
fn a_picture_decoded_later_shows_on_the_next_frame() {
    let mut h = camera();
    let late = Arc::new(Late { video: video(), ready: AtomicBool::new(false) });
    let frames = with_frames(&mut h, Some(Arc::clone(&late) as Arc<dyn FrameSource>));
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Pictures(lane)) = t.body(frames) else {
        panic!("a picture lane: {:?}", t.lane_error(frames))
    };
    assert!(lane.waiting > 0 && lane.tiles.iter().all(|t| t.picture.is_none()), "still decoding");
    late.ready.store(true, Ordering::Relaxed);
    h.step();
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Pictures(lane)) = t.body(frames) else {
        panic!("a picture lane")
    };
    assert!(
        lane.waiting == 0 && lane.tiles.iter().all(|t| t.picture.is_some()),
        "decoded: {} waiting",
        lane.waiting
    );
}

/// The camera's picture lane over a window of a second from `at_ns` on the host clock.
fn pictures_at(h: &mut egui_kittest::Harness<'static, State>, frames: eventfull_core::TrackId, at_ns: i64) -> (u64, bool) {
    let host = h.state().view.clock().key();
    let w = Window::new(AxisAnchor::new(host, Tick(at_ns)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("a window");
    h.state_mut().view.set_window(w).expect("set");
    settle(h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Pictures(lane)) = t.body(frames) else {
        panic!("a picture lane: {:?}", t.lane_error(frames))
    };
    (lane.step, lane.by_keys)
}

/// A pan at the same zoom keeps the rung (TL-209): with half the window past the last frame, a tile still stands for
/// as many frames, so the tiles keep their frames and their pictures, and the lane does not go bare as it follows a
/// playhead to the recording's end.
#[test]
fn a_pan_past_the_last_frame_keeps_the_rung() {
    let mut h = camera();
    let frames = with_frames(&mut h, Some(video()));
    let inside = pictures_at(&mut h, frames, 400_000_000);
    assert!(inside.0 > 1, "zoomed out, a tile stands for several frames: {inside:?}");
    let past = pictures_at(&mut h, frames, 1_350_000_000);
    assert_eq!(past, inside, "half the window past the last frame, the same rung");
    let before = pictures_at(&mut h, frames, -250_000_000);
    assert_eq!(before, inside, "half the window before the first frame, the same rung");
}
