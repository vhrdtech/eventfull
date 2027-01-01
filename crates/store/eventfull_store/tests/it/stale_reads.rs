//! A result that read all of its input, by what the input holds: events, late ones too, a state, a series, a grid. It
//! is stale once the input keeps more than it did when the result closed, never because the input is still open or
//! closed later.

use eventfull_core::{InputReadOwned, RunId, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::{CloseAs, Stale, Storage, Store, StoreOptions};
use eventfull_time::Tick;
use ww_tape::{ElementDesc, TrackDefOwned};

use crate::common::{self, HOST, W, on_both, state_track};
use crate::live::options;
use crate::timeline::{begin_derived, whys};

type Written = W<eventfull_store::StoreWriter>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input {
    Events,
    /// Events, the second round before the first: they go to the backfill run
    Late,
    State,
    Series,
    Grid,
}

const ALL: [Input; 5] = [Input::Events, Input::Late, Input::State, Input::Series, Input::Grid];

impl Input {
    fn def(self) -> TrackDefOwned {
        match self {
            Self::Events | Self::Late => common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS),
            Self::State => state_track(),
            Self::Series => crate::series::voltage(),
            Self::Grid => crate::grid_tracks::grid(12, crate::grid_tracks::frequency()),
        }
    }

    /// A run of the input with its track and round 0 written and sealed.
    fn begin(self, store: &Store) -> Written {
        let mut w = W::new(store.begin_run(&common::run_record(1), options(4, 0)).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        let def = self.def();
        match self {
            Self::Events | Self::Late | Self::State => w.add_events_track(&def).expect("track"),
            Self::Series => {
                let codec = eventfull_store::default_codec(ElementDesc::of(ww_tape::Element::I32));
                w.add_series_track(&def, Tick(1000), codec).expect("track");
            }
            Self::Grid => drop(w.add_grid_track::<f32>(&def, Tick(1000), None).expect("track")),
        }
        self.write(&mut w, 0);
        w.seal_all().expect("seal");
        w
    }

    /// Round `n` of its items, left open where a track keeps items open.
    fn write(self, w: &mut Written, n: i64) {
        let number = self.def().number.get();
        let at = |i: i64| match self {
            Self::Late => 1000 - 100 * n + i,
            _ => 1000 + 100 * n + i,
        };
        match self {
            Self::Events | Self::Late | Self::State => {
                for i in 0..3 {
                    w.push(number, Tick(at(i)), Tick(at(i)), 0, &[n.to_le_bytes()[0], i.to_le_bytes()[0]])
                        .expect("push");
                }
            }
            Self::Series => w.push_samples(number, &[1i32, 2, 3]).expect("samples"),
            Self::Grid => {
                let mut g = w.grid::<f32>(number).expect("the grid");
                g.push(&vec![1.0; g.step_len()]).expect("a step");
            }
        }
    }

    /// A closed result over all of `input`, shown on the track `all`.
    fn result(self, store: &Store, input: RunId) -> RunId {
        let def = self.def();
        let dimensions = def.dimensions.iter().map(|d| (d.name.clone(), d.value.clone()));
        let identity = TrackIdentityOwned::new(def.key.get(), dimensions).expect("unique names");
        assert_eq!(identity.id(), eventfull_store::describe::track_def_id(&def));
        let mut rec = common::run_record(2);
        rec.inputs.push(InputReadOwned {
            run: input,
            tracks: vec![TrackReadOwned { identity, range: None }],
            last_close: None,
        });
        let mut w = begin_derived(store, (&rec, Storage::default()), "all");
        // a late item: the result has a backfill run, so it can be straightened
        w.push(2, Tick(0), Tick(0), 0, b"late").expect("push");
        let id = w.id();
        store.set_current(id).expect("current");
        w.close(CloseAs::Closed).expect("close");
        id
    }
}

fn open(at: &common::At) -> common::Opened {
    at.store(StoreOptions::deterministic())
}

crate::common::on_both_and_folder! {
fn a_result_stays_fresh_when_its_input_closes_with_nothing_more(b) {
    for kind in ALL {
        let root = common::At::new(b);
        let store = open(&root);
        let input = kind.begin(&store);
        store.set_current(input.id()).expect("current");
        kind.result(&store, input.id());
        assert_eq!(whys(&store, "all"), [], "{kind:?}: the input is open");
        input.close(CloseAs::Closed).expect("close");
        assert_eq!(whys(&store, "all"), [], "{kind:?}: the input closed");
        store.close().expect("close");
        assert_eq!(whys(&open(&root), "all"), [], "{kind:?}: in the next open");
    }
}
}

crate::common::on_both_and_folder! {
fn a_result_is_stale_once_its_input_keeps_more(b) {
    for kind in ALL {
        let root = common::At::new(b);
        let store = open(&root);
        let mut input = kind.begin(&store);
        store.set_current(input.id()).expect("current");
        kind.result(&store, input.id());
        kind.write(&mut input, 1);
        input.seal_all().expect("seal");
        assert_eq!(whys(&store, "all"), [Stale::Grew], "{kind:?}: the input is open");
        input.close(CloseAs::Closed).expect("close");
        assert_eq!(whys(&store, "all"), [Stale::Grew], "{kind:?}: the input closed");
        store.close().expect("close");
        assert_eq!(whys(&open(&root), "all"), [Stale::Grew], "{kind:?}: in the next open");
    }
}
}

crate::common::on_both_and_folder! {
fn items_open_when_a_result_closed_make_it_stale_once_sealed(b) {
    for kind in [Input::Events, Input::Series, Input::Grid] {
        let root = common::At::new(b);
        let store = open(&root);
        let mut input = kind.begin(&store);
        store.set_current(input.id()).expect("current");
        // open: no producer reads them yet
        kind.write(&mut input, 1);
        kind.result(&store, input.id());
        assert_eq!(whys(&store, "all"), [], "{kind:?}");
        input.close(CloseAs::Closed).expect("close");
        assert_eq!(whys(&store, "all"), [Stale::Grew], "{kind:?}: sealed at the close");
    }
}
}

on_both! {
fn a_result_reopened_and_closed_over_a_grown_input_is_fresh(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut input = Input::Events.begin(&store);
    store.set_current(input.id()).expect("current");
    let result = Input::Events.result(&store, input.id());
    Input::Events.write(&mut input, 1);
    input.close(CloseAs::Closed).expect("close");
    assert_eq!(whys(&store, "all"), [Stale::Grew]);
    let mut again = store.reopen(result, options(4, 0)).expect("reopen");
    assert_eq!(whys(&store, "all"), [], "it reads on");
    again.close(CloseAs::Closed).expect("close");
    assert_eq!(whys(&store, "all"), []);
}
}

on_both! {
fn a_straightened_copy_of_a_stale_result_is_stale(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut input = Input::Events.begin(&store);
    store.set_current(input.id()).expect("current");
    let result = Input::Events.result(&store, input.id());
    Input::Events.write(&mut input, 1);
    input.seal_all().expect("seal");
    let copy = store.straighten(result).expect("straighten").expect("there was a backfill run").run;
    store.set_current(copy).expect("current");
    assert_eq!(whys(&store, "all"), [Stale::Grew], "it read what the result read");
}
}

on_both! {
fn a_result_over_a_run_still_written_and_never_put_is_fresh(b) {
    let root = common::At::new(b);
    let store = open(&root);
    // a run being written shows itself: nothing puts it before it closes
    let mut input = Input::Events.begin(&store);
    Input::Events.result(&store, input.id());
    assert_eq!(whys(&store, "all"), [], "its input shows, and holds what it held");
    Input::Events.write(&mut input, 1);
    input.seal_all().expect("seal");
    assert_eq!(whys(&store, "all"), [Stale::Grew]);
    input.close(CloseAs::Closed).expect("close");
    assert_eq!(whys(&store, "all"), [Stale::NoPointer], "closed and not put: it is off the timeline");
}
}
