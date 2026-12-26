//! Decoders made per run in the widget (TL-90): one marks track in two runs, ids 1 and 2 naming other callsites in
//! each; the lane names each mark from its own run, and the factory runs once per run, not per frame. A stream's
//! items decode by the bundle their run carries (TL-93).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eventfull_core::TrackId;
use eventfull_sample_decoders::callsites::{Callsites, mark_type};
use eventfull_samples::callsites::{MARKS, NAMES};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_view::decode::{Decoder, DecoderFactory, Decoders, RunAt};
use eventfull_view::{ViewState, Window};

use crate::widget::{harness_of, settle, state_of};

/// [Callsites], counting the runs it was asked for.
#[derive(Default)]
struct Counted(AtomicUsize);

impl DecoderFactory for Counted {
    fn for_run(&self, run: RunAt<'_>) -> Option<Arc<dyn Decoder>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Callsites.for_run(run)
    }
}

#[test]
fn a_lane_of_two_runs_names_each_mark_from_its_run() {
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
    let counted = Arc::new(Counted::default());
    let mut decoders = Decoders::default();
    decoders.register_per_run(mark_type(), counted.clone());
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(Arc::new(decoders));
    settle(&mut h, 8);

    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(marks) else {
        panic!("laid out: {:?}", t.lane_error(marks))
    };
    let texts: Vec<&str> = lane.labels.iter().map(|l| lane.text(l)).collect();
    let [[a1, a2], [b1, b2]] = NAMES;
    assert_eq!(texts, [a1, a2, a1, b1, b2, b1], "each mark named from its run's callsites");
    assert_eq!(counted.0.load(Ordering::Relaxed), 2, "the factory ran once for each run");
    h.run_steps(20);
    assert_eq!(counted.0.load(Ordering::Relaxed), 2, "not again on the frames after");
}

/// The texts of the lane of the track `write` writes, its first items in the window.
fn lane_texts(write: impl FnOnce(&eventfull_store::Store) -> TrackId) -> Vec<String> {
    let sample = SampleStore::new(2).expect("sample store");
    let track = write(&sample.store);
    let mut state = state_of(sample);
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(-5e-9), FloatSecs::of(130e-9)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    let mut h = harness_of(state);
    settle(&mut h, 8);

    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    lane.labels.iter().map(|l| lane.text(l).to_owned()).collect()
}

/// The host gives no bundle and the track names no item type: the run's bundle and the track's path tell it.
#[test]
fn a_recorded_streams_values_show_by_its_runs_bundle() {
    let texts = lane_texts(|store| eventfull_samples::streams::write_run(store).expect("the run").1);
    assert_eq!(texts, ["level 300", "level 301", "level 65\u{2009}535"]);
}

/// The same for a property: an observed voltage reads in volts, not as bytes.
#[test]
fn the_values_of_a_recorded_property_show_with_their_unit() {
    let units = crate::inspector::exact_units();
    let texts = lane_texts(|store| eventfull_samples::streams::write_voltages(store, units).expect("the run").1);
    assert_eq!(texts, ["3.30 V", "3.25 V", "\u{2212}1.50 V"]);
}
