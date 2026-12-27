//! The timeline over a project on another PC (TL-378), through the real remote files and a link in memory: no read of a
//! frame waits, what is not here is marked as loading and drawn once it came, and a lost link takes nothing away.
//!
//! A read that waited behind the shut gate would hang the test: the frames that end have shown that none did.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::channel;

use egui::pos2;
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_remote_store::{Bell, FakeHome, LONG, RemoteStoreFiles};
use eventfull_samples::store::SampleStore;
use eventfull_store::{Follow, Missed, Store, StoreFiles as _, StoreOptions};
use eventfull_time::FloatSecs;
use eventfull_timeline::surface::Body;
use eventfull_view::Window;
use eventfull_view::series::SeriesLane;

use crate::widget::{State, harness_of, lane_frames, state, state_of};

/// Samples of the lane tested: 100 s at 10 kHz, two bytes each.
const SAMPLES: usize = 1_000_000;
/// Two windows far apart in it, start and span in seconds, each narrow enough to read the samples themselves.
const HERE: (f64, f64) = (40.0, 0.05);
const THERE: (f64, f64) = (70.0, 0.05);

/// Where the other PC's folder is shown: nothing is there on this PC.
const SHOWN: &str = "/other-pc/project";

/// A project with a long series, read here and through a link.
struct Both {
    /// The project's owner on this PC.
    near: SampleStore,
    track: TrackId,
    home: FakeHome,
    files: Arc<RemoteStoreFiles>,
    bell: Bell,
    /// The folder of the block cache.
    _cache: tempfile::TempDir,
}

fn both() -> Both {
    let near = SampleStore::short(1).expect("a sample store");
    let track = near.noise_series("mic.level", SAMPLES, 7).expect("a series");
    near.store.project().flush().expect("on disk");
    let dir = near.project_path().parent().expect("a folder");
    let home = FakeHome::of(dir).expect("its files");
    let cache = tempfile::tempdir().expect("a scratch folder");
    let files = home.files(cache.path(), Path::new(SHOWN), LONG);
    let bell = Bell::of(&files);
    Both { near, track, home, files, bell, _cache: cache }
}

impl Both {
    /// The timeline over the link, its store open and no lane read yet.
    fn far(&self) -> Harness<'static, State> {
        let name = self.near.project_path().file_name().expect("a name");
        let options = StoreOptions { files: self.files.clone(), ..StoreOptions::deterministic() };
        let store = Store::open_read(&Path::new(SHOWN).join(name), options, Follow::OnRefresh).expect("the project over the link");
        // the harness reads the store of a sample: here the one over the link
        let mut sample = SampleStore::short(2).expect("a sample store");
        sample.store = Arc::new(store);
        let mut h = harness_of(state_of(sample));
        show(&mut h, HERE);
        h
    }

    /// The lane as it is drawn over the files of this PC, in `window`.
    fn local(&self, window: (f64, f64)) -> SeriesLane {
        let mut s = state(3);
        s.sample.store = Arc::clone(&self.near.store);
        let mut h = harness_of(s);
        show(&mut h, window);
        rest(&mut h);
        assert_eq!(timeline_missed(&h), None, "files of this PC are never away");
        lane(&h, self.track)
    }

    /// Steps as bytes come until the timeline lacks none.
    fn complete(&self, h: &mut Harness<'_, State>) {
        self.bell.until(|| {
            rest(h);
            (timeline_missed(h).is_none() && lacks(h, self.track).is_none()).then_some(())
        });
    }

    /// Takes the link down or brings it back, and waits until the files know.
    fn set_down(&self, down: bool) {
        self.home.set_down(down);
        self.bell.until(|| (self.files.link_error().is_some() == down).then_some(()));
    }
}

fn show(h: &mut Harness<'_, State>, (start, span): (f64, f64)) {
    let view = &mut h.state_mut().view;
    let window = Window::new(view.window().anchor(), FloatSecs::of(start), FloatSecs::of(span)).expect("a window");
    view.set_window(window).expect("shown");
}

/// Steps until the timeline asks for no frame of its own accord.
fn rest(h: &mut Harness<'_, State>) {
    for _ in 0..200 + lane_frames() {
        h.step();
        if h.state().timeline.is_some() && !h.ctx.has_requested_repaint() {
            return;
        }
    }
    panic!("the timeline asks for frame after frame");
}

fn timeline_missed(h: &Harness<'_, State>) -> Option<Missed> {
    h.state().timeline.as_ref().expect("a timeline").missed()
}

/// Why the lane of `track` lacks data.
fn lacks(h: &Harness<'_, State>, track: TrackId) -> Option<Missed> {
    h.state().timeline.as_ref().expect("a timeline").lane_lacks(track).map(|l| l.why)
}

fn lane(h: &Harness<'_, State>, track: TrackId) -> SeriesLane {
    let t = h.state().timeline.as_ref().expect("a timeline");
    match t.body(track) {
        Some(Body::Series(lane)) => lane.clone(),
        other => panic!("a series lane: {other:?}, {:?}", t.lane_error(track)),
    }
}

/// The other PC never answers: the whole widget is laid out and drawn, with the pointer over it, through jumps and zooms,
/// and no read of it waited. It says what it lacks, and once at rest it asks for no frame.
#[test]
fn nothing_drawn_waits_for_a_pc_that_never_answers() {
    let b = both();
    let mut h = b.far();
    b.home.shut();
    let given = b.home.given().len();
    for window in [HERE, THERE, (0.0, 100.0), (69.0, 2.0), HERE] {
        show(&mut h, window);
        rest(&mut h);
        for y in [10.0, 40.0, 120.0, 240.0, 400.0, 690.0] {
            h.hover_at(pos2(600.0, y));
            h.run_steps(3);
        }
    }
    assert_eq!(lacks(&h, b.track), Some(Missed::NotHere), "the lane says that its data is on its way");
    assert!(h.state().timeline.as_ref().is_some_and(|t| t.lane_error(b.track).is_none()), "no fault of the lane");
    assert_eq!(b.home.given().len(), given, "not one answer came, and every frame ended");

    h.remove_cursor();
    rest(&mut h);
    h.step();
    assert!(!h.ctx.has_requested_repaint(), "waiting asks for no frame");
    b.home.open_gate();
}

/// Bytes that come ask for a frame, and the lane is then the one drawn over the files of this PC.
#[test]
fn a_lane_completes_as_its_bytes_come() {
    let b = both();
    let mut h = b.far();
    b.home.shut();
    rest(&mut h);
    assert_eq!(lacks(&h, b.track), Some(Missed::NotHere));
    let (tell, told) = channel();
    // the context may outlive the test's interest in it
    h.ctx.set_request_repaint_callback(move |_| tell.send(()).unwrap_or_default());
    b.home.open_gate();
    told.recv_timeout(LONG).expect("the bytes that came ask for a frame");
    b.complete(&mut h);
    assert_eq!(lane(&h, b.track), b.local(HERE), "the lane over the files of this PC");
}

/// A lost link leaves what is drawn, a place not read yet says that the other PC is not reached, and once it is back the
/// lane completes by itself.
#[test]
fn a_lane_outlives_a_lost_link() {
    let b = both();
    let mut h = b.far();
    b.complete(&mut h);
    let here = b.local(HERE);
    assert_eq!(lane(&h, b.track), here);

    b.set_down(true);
    rest(&mut h);
    assert_eq!(lane(&h, b.track), here, "what was read stays");
    assert_eq!(lacks(&h, b.track), None, "and lacks nothing");

    show(&mut h, THERE);
    rest(&mut h);
    assert_eq!(lacks(&h, b.track), Some(Missed::Link), "the other PC is not reached");
    show(&mut h, HERE);
    rest(&mut h);
    assert_eq!(lane(&h, b.track), here, "what was read is drawn again without the link");

    show(&mut h, THERE);
    rest(&mut h);
    b.set_down(false);
    b.complete(&mut h);
    assert_eq!(lane(&h, b.track), b.local(THERE), "nothing of the lost link is kept");
}
