//! What a window's small lanes read their store through (TL-377), as its host sees it: when it asks for a frame, and
//! what a frame without a change costs. What it opens and lays out is tested beside its code.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use egui::{Context, vec2};
use egui_kittest::Harness;
use eventfull_samples::ns_clock;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{LaneSource, LaneState, SmallLane};
use eventfull_timeline::surface::{Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;

/// The time of every frame here: 8 s, so the first items are in a lane's default window.
const NOW: Tick = Tick(8_000_000_000);
/// Frames a lane is drawn before it is at rest.
const FRAMES_TO_REST: usize = 10;

/// Draws no bodies: a test here reads what the reader does.
struct Nobody;

impl SurfaceProvider for Nobody {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, _surface: &Surface<'_>) {}
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}

fn reader(sample: &SampleStore) -> LaneReader {
    LaneReader::new(Arc::clone(&sample.store), ns_clock().expect("a clock"))
}

/// Hears each repaint asked of `ctx` from now on.
fn wakes(ctx: &Context) -> Receiver<()> {
    let (tell, told) = channel();
    // a context may outlive the test's interest in it
    ctx.set_request_repaint_callback(move |_| tell.send(()).unwrap_or_default());
    told
}

#[test]
fn a_write_from_a_thread_asks_for_a_frame_and_following_asks_for_none() {
    let sample = SampleStore::short(1).expect("a store");
    let mut live = sample.live("live").expect("a run");
    live.push(5).expect("items");
    let mut reader = reader(&sample);
    let ctx = Context::default();
    let woken = wakes(&ctx);
    for _ in 0..3 {
        reader.follow(&ctx, NOW);
    }
    assert!(woken.try_recv().is_err(), "following a store asks for no frame");

    std::thread::scope(|s| {
        s.spawn(|| live.push(1).expect("an item"));
    });
    assert!(woken.try_recv().is_ok(), "the write asked for a frame before its thread ended");
}

#[test]
fn a_write_wakes_the_window_followed_last() {
    let sample = SampleStore::short(1).expect("a store");
    let mut live = sample.live("live").expect("a run");
    let mut reader = reader(&sample);
    let (first, second) = (Context::default(), Context::default());
    reader.follow(&first, NOW);
    reader.follow(&second, NOW);
    let (left, here) = (wakes(&first), wakes(&second));
    live.push(1).expect("an item");
    assert!(here.try_recv().is_ok(), "the window the lanes are in now is drawn again");
    assert!(left.try_recv().is_err(), "the one they left is not");
}

/// What a frame of the lanes left behind.
#[derive(Default)]
struct Drawn {
    /// Allocations of the last call of [LaneReader::follow].
    follow_allocations: u64,
    /// The state of each lane.
    states: Vec<LaneState>,
}

#[test]
fn a_frame_without_a_change_follows_the_store_without_an_allocation() {
    let sample = SampleStore::short(1).expect("a store");
    let mut live = sample.live("live").expect("a run");
    live.push(5).expect("items");
    let tracks = [live.track, sample.tracks[0], sample.tracks[2]];
    let sources = tracks.map(|t| LaneSource { track: LaneTrack::of(t), field: None });
    let mut reader = reader(&sample);
    let mut h = Harness::builder().with_size(vec2(400.0, 200.0)).build_ui_state(
        move |ui, drawn: &mut Drawn| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let before = crate::alloc::count();
            reader.follow(ui.ctx(), NOW);
            drawn.follow_allocations = crate::alloc::count() - before;
            let theme = Theme::for_egui(egui::Theme::Light);
            drawn.states.clear();
            for (source, name) in sources.iter().zip(["live", "frames", "current"]) {
                drawn.states.push(SmallLane::new(source, name).show(ui, &mut reader, &mut Nobody, &theme).state);
            }
        },
        Drawn::default(),
    );
    h.run_steps(FRAMES_TO_REST);
    assert_eq!(h.state().follow_allocations, 0, "nothing changed: {:?}", h.state().states);
    live.push(1).expect("an item");
    h.run_steps(1);
    assert!(h.state().follow_allocations > 0, "the count sees a frame that takes in a change");
    h.run_steps(FRAMES_TO_REST);
    assert_eq!(h.state().follow_allocations, 0, "at rest again");
}
