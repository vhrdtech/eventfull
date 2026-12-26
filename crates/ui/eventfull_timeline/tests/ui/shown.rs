//! A lane whose items a host shows (TL-375): plain fields first, the answer once it is there, and plain fields again with
//! the reason in the head once the host failed.

use std::sync::{Arc, Mutex};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use eventfull_core::TrackId;
use eventfull_samples::callsites::MARKS;
use eventfull_samples::store::SampleStore;
use eventfull_show_api::{Severity as Bad, ShownBatchOwned, ShownItemOwned};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_view::decode::{Decoders, ShowAsk, ShowHost, ShowReply, ShowWhat, ShownBy};
use eventfull_view::events::Severity;
use eventfull_view::{ViewState, Window};

use crate::widget::{State, harness_of, lane_frames, settle, state_of};

/// Keeps what it is asked until the test answers.
#[derive(Default)]
struct Held(Mutex<Vec<(ShowAsk, ShowReply)>>);

impl ShowHost for Held {
    fn ask(&self, ask: ShowAsk, reply: ShowReply) {
        self.0.lock().expect("held").push((ask, reply));
    }
}

impl Held {
    /// Answers all that is asked, also what is asked on an answer: each item is `named`, and an error.
    fn answer(&self, named: &str) {
        loop {
            let asks = std::mem::take(&mut *self.0.lock().expect("held"));
            if asks.is_empty() {
                return;
            }
            for (ask, reply) in asks {
                let ShowWhat::Items(batch) = ask.what else {
                    panic!("no group is pointed at")
                };
                let item = ShownItemOwned { severity: Bad::Error, ..ShownItemOwned::of(named) };
                reply.items(ShownBatchOwned { items: vec![item; batch.items.len()] });
            }
        }
    }
}

/// The marks of the callsites' runs in a harness, shown by a host.
fn marks() -> (Harness<'static, State>, TrackId, Arc<Held>) {
    let sample = SampleStore::with_callsites(2).expect("sample store");
    let runs = sample.callsites.expect("the callsites' runs");
    let held = sample.store.read_run(runs[0]).expect("the first run");
    let marks: TrackId = held.events.tracks().find(|(_, d)| d.is_some_and(|d| d.label == MARKS)).expect("the marks").0;
    drop(held);
    let mut state = state_of(sample);
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(-5e-9), FloatSecs::of(130e-9)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    let mut h = harness_of(state);
    let host = Arc::new(Held::default());
    let mut decoders = Decoders::default();
    decoders.show_track(marks, ShownBy::new(Arc::clone(&host) as Arc<dyn ShowHost>, || {}));
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(Arc::new(decoders));
    rest_while_asking(&mut h, 8);
    (h, marks, host)
}

/// Steps until the timeline asks for no frame though its host has not answered, at most `max` frames past the lanes'
/// motion: a slow host must not keep the window drawing.
fn rest_while_asking(h: &mut Harness<'_, State>, max: usize) {
    for _ in 0..max + lane_frames() {
        h.step();
        if !h.ctx.has_requested_repaint() {
            let timeline = h.state().timeline.as_ref().expect("timeline");
            assert!(!timeline.settled(), "a picture waits for the host");
            return;
        }
    }
    panic!("the timeline asks for frames while it waits for the host");
}

/// The labels of the lane of `track`, and how many of its marks are errors.
fn drawn(h: &Harness<'_, State>, track: TrackId) -> (Vec<String>, usize) {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    let labels = lane.labels.iter().map(|l| lane.text(l).to_owned()).collect();
    (labels, lane.marks.iter().filter(|m| m.severity == Severity::Error).count())
}

#[test]
fn a_lane_shows_plain_fields_then_the_answer() {
    let (mut h, track, host) = marks();
    let (plain, errors) = drawn(&h, track);
    assert!(!plain.is_empty(), "nothing waits for the host");
    assert!(!plain.iter().any(|label| label == "shown"), "{plain:?}");
    assert_eq!(errors, 0);
    host.answer("shown");
    settle(&mut h, 8);
    assert!(h.state().timeline.as_ref().expect("timeline").settled());
    let (labels, errors) = drawn(&h, track);
    assert!(!labels.is_empty(), "drawn");
    assert!(labels.iter().all(|label| label == "shown"), "{labels:?}");
    assert!(errors > 0, "marks drawn alone have the severity of the answer");
    assert!(h.query_by_label_contains("plain fields").is_none(), "nothing failed");
}

#[test]
fn a_lane_says_in_its_head_why_a_host_failed() {
    let (mut h, track, host) = marks();
    let (plain, _) = drawn(&h, track);
    let (_, reply) = host.0.lock().expect("held").remove(0);
    reply.failed("line 3: no such field");
    settle(&mut h, 8);
    assert_eq!(drawn(&h, track).0, plain, "the items stay");
    assert!(
        h.query_by_label_contains("plain fields \u{b7} line 3: no such field").is_some(),
        "its head says why"
    );
}
