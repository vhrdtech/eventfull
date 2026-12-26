//! A lane of items whose run keeps their look (MOD-21): the errors and warnings of the look, with nothing registered by the app.

use eventfull_core::{ClockSpan, TickSpan, TrackId};
use eventfull_datagen::bundled::{self, Id, Msg};
use eventfull_look::{
    CRATE, FLAG_ERROR, LookOwned, RUN_LOOK_PATH, RunLookOwned, SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE, Severity as Bad, VERSION,
};
use eventfull_samples::store::SampleStore;
use eventfull_samples::{HOST, frames, ns_clock};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, RunOptions};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_view::events::Severity;
use eventfull_view::{ViewState, Window};
use shrink_wrap::prelude::*;
use ww_tape::{TrackDefOwned, TrackKey, TypeRefOwned, TypedItemOwned};

use crate::widget::{harness_of, settle, state_of};

/// The key of the track.
const KEY: u64 = 0x100c;

/// The look of the track's items: a remote frame is an error.
fn look() -> TypedItemOwned {
    let ty = bundled::type_ref();
    let look = RunLookOwned {
        run_record: [0; 16],
        run_nonce: 0,
        output: "messages".into(),
        place: 0,
        track_key: KEY,
        bundle: ty.bundle,
        krate: ty.krate,
        path: ty.path,
        look: LookOwned::line("at {level}").severity("id", "Remote", Bad::Error),
    };
    let ty = TypeRefOwned {
        bundle: SNAPSHOT_API_HASH.to_vec(),
        krate: CRATE.make_owned(),
        path: RUN_LOOK_PATH.into(),
        wire: Some(VERSION),
    };
    TypedItemOwned { ty, value: look.to_ww_bytes_owned().expect("writes") }
}

/// Writes a run of two items, the second an error, and puts its track on the timeline.
fn write(sample: &SampleStore) -> TrackId {
    let store = &sample.store;
    let mut record = store.run_record(sample.run).expect("a record");
    (record.producer.git_sha, record.inputs, record.covers) = ("messages".to_owned(), Vec::new(), None);
    let mut options = RunOptions::deterministic();
    options.bundles.push((bundled::HASH.to_vec(), bundled::bundle()));
    options.bundles.push((SNAPSHOT_API_HASH.to_vec(), SNAPSHOT_BUNDLE.to_vec()));
    let mut w = store.begin_run(&record, options).expect("a run");
    let clock = w.add_clock(&ns_clock().expect("a clock")).expect("added");
    w.typed_item(&look()).expect("kept");
    let def = TrackDefOwned {
        key: TrackKey::new(KEY),
        label: "messages".into(),
        ..frames::frames_def(clock)
    };
    let mut track = w.add_events_track(&def).expect("a track");
    let items = [
        (Msg { id: Id::Standard(5), level: 0.25 }, 0),
        (Msg { id: Id::Remote { len: 3 }, level: 0.75 }, FLAG_ERROR),
    ];
    for (at, (msg, flags)) in [0, 1000].into_iter().zip(items) {
        track
            .push(Tick(at), Tick(at + 10), flags, &msg.to_ww_bytes_owned().expect("writes"))
            .expect("an item");
    }
    drop(track);
    let run = w.close(CloseAs::Closed).expect("closed").id;
    let track = track_def_id(&def);
    let span = TickSpan::new(Tick(0), Tick(1010)).expect("a span");
    store.put(run, &[track], Some(ClockSpan { clock: HOST, span }), Aborted::Refuse).expect("put");
    track
}

#[test]
fn a_lane_draws_the_errors_of_the_look_its_run_keeps() {
    let sample = SampleStore::new(2).expect("sample store");
    let track = write(&sample);
    let mut state = state_of(sample);
    let clock = ns_clock().expect("a clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(-1e-7), FloatSecs::of(2e-6)).expect("a window");
    state.view = ViewState::new(clock, window).expect("a view");
    let mut h = harness_of(state);
    settle(&mut h, 8);

    let t = h.state().timeline.as_ref().expect("a timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    let (normal, errors) = lane.marks.split_at(lane.errors_from);
    assert_eq!(normal.iter().map(|mark| mark.severity).collect::<Vec<_>>(), [Severity::Normal]);
    assert_eq!(errors.iter().map(|mark| mark.severity).collect::<Vec<_>>(), [Severity::Error]);
}
