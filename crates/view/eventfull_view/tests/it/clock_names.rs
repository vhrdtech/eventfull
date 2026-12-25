//! Views go on with their clock when the names of the runs' clocks change (CORE-235).

use eventfull_core::{Actor, ActorId, ClockRef};
use eventfull_store::{ProjectOptions, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, FloatSecs, MapSegment, Rate, Ratio64, Tick};
use eventfull_view::edit::{EditCommand, Editor, Target};
use eventfull_view::{ClockMatch, ClockRefOwned, LayoutOwned, ViewContext, ViewState, Window};
use exact_units::Magnitude;

use crate::heatmap_levels::record;

const KEY: ClockKey = ClockKey(1);
const OTHER: ClockKey = ClockKey(2);

fn clock(key: ClockKey, exponent: i8) -> Clock {
    Clock::with_tick_resolution(key, ClockOrigin::Boot, Rate::new(Magnitude::pow10(exponent)), "device".into()).expect("a clock")
}

fn run(store: &Store, name: &str, module: bool, clocks: &[Clock]) -> StoreWriter {
    let mut w = store.begin_run(&record(name), RunOptions::deterministic()).expect("a run");
    if module {
        w.mark_by_module().expect("marks");
    }
    for c in clocks {
        w.add_clock(c).expect("added");
    }
    w
}

fn window(clock: ClockKey, start: f64) -> Window {
    Window::new(AxisAnchor::new(clock, Tick(0)), FloatSecs::of(start), FloatSecs::of(1.0)).expect("a window")
}

/// A recording takes the key that a module's clock went by: the views on the module's clock, linked on it and through a map,
/// go on with it under its new name, and what is saved from one is the module's clock.
#[test]
fn a_view_goes_on_with_its_clock_when_another_takes_the_name() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let module = run(&store, "module", true, &[clock(KEY, 9), clock(OTHER, 9)]);
    let names = store.clock_names();
    assert_eq!(names.name(module.id(), KEY), KEY, "no other clock has the key");

    let ctx = ViewContext::new(KEY);
    let view = || ViewState::new(clock(KEY, 9), window(KEY, 0.0)).expect("a view");
    let (mut one, mut two) = (view(), view());
    let mut through = ViewState::new(clock(OTHER, 9), window(OTHER, 0.0)).expect("a view");
    let segment = MapSegment::new(Tick(0), None, Tick(0), Ratio64::ONE, 0).expect("not empty");
    one.link(&ctx).expect("links");
    two.link(&ctx).expect("links");
    let map = ClockMap::new(OTHER, KEY, vec![segment]).expect("a map");
    through.link_through(&ctx, &clock(KEY, 9), map).expect("links");
    for v in [&mut one, &mut two, &mut through] {
        assert!(!v.follow_names(&names), "the names it was made with");
    }

    let recording = run(&store, "recording", false, &[clock(KEY, 6)]);
    let names = store.clock_names();
    assert_eq!(names.name(recording.id(), KEY), KEY, "a recording goes before a module");
    let now = names.name(module.id(), KEY);
    assert_ne!(now, KEY);
    assert!(one.follow_names(&names));
    assert!(!one.follow_names(&names), "once");
    one.set_window(window(now, 3.0)).expect("the clock's new name");
    assert!(two.follow_names(&names));
    assert!(!through.follow_names(&names), "its own clock keeps its name");
    two.sync();
    through.sync();
    let starts = [&one, &two, &through].map(|v| (v.clock().key(), v.window().clock(), v.window().start().get()));
    assert_eq!(starts[..2], [(now, now, 3.0); 2], "the linked view hears it");
    assert_eq!((starts[2].0, starts[2].1), (OTHER, OTHER));
    let t = through.window().visible(&clock(OTHER, 9)).expect("visible").start();
    assert_eq!(t, Tick(3_000_000_000), "and the one linked through a map");
    assert_eq!(ctx.clock(), now);
    assert_eq!(names.saved(one.clock().key()), ClockRef { key: KEY, run: Some(module.id()) });
}

/// Comments copied in one project and pasted in another of other runs: on the clock that a run there agrees on, else on none.
#[test]
fn items_pasted_from_another_project_land_on_the_clock_they_were_on() {
    let root = tempfile::tempdir().expect("scratch");
    let options = StoreOptions::new(ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() });
    let open = |name: &str| Store::open(&root.path().join(name), options.clone()).expect("a store");
    let (from, here) = (open("from.wwt"), open("here.wwt"));
    let actor = Actor { id: ActorId(7), session: 1 };
    let [from_slow, from_fast] = [6, 9].map(|exponent| run(&from, &format!("from {exponent}"), false, &[clock(KEY, exponent)]));
    let [_other, here_fast] = [3, 9].map(|exponent| run(&here, &format!("here {exponent}"), false, &[clock(KEY, exponent)]));
    let there = from.clock_names();
    let copied = |of: &StoreWriter| {
        let mut editor = Editor::new(actor, there.name(of.id(), KEY));
        let at = Target { cursor: Some(Tick(5)), ..Target::default() };
        let id = editor.command(&from, EditCommand::Flag, &at).expect("made").expect("an entry");
        assert!(editor.copy(&[id]));
        editor.clipboard().clone()
    };
    let names = here.clock_names();
    let mut editor = Editor::new(actor, KEY);
    let mut paste = |of: &StoreWriter| {
        let (taken, unknown) = copied(of).taken(&there, &names).expect("encodes");
        editor.paste_from(&here, &taken, Tick(20)).expect("pastes");
        let state = here.project().state();
        let (_, flag) = state.items.last_key_value().expect("the flag");
        (flag.anchor().expect("anchored").clock_ref(), unknown)
    };
    assert_eq!(paste(&from_fast), (ClockRef { key: KEY, run: Some(here_fast.id()) }, vec![]), "the run that agrees");
    let left = ClockRef { key: KEY, run: Some(from_slow.id()) };
    assert_eq!(paste(&from_slow), (left, vec![left]), "told, and not on the clock of the key here");
    assert_eq!(names.resolve(left), None);
}

/// A layout with the reference clock of name `clock`.
fn on_clock(clock: ClockKey) -> LayoutOwned {
    let mut layout = LayoutOwned::new("saved");
    layout.reference = Some(ClockRefOwned {
        key: clock,
        origin: ClockOrigin::Boot,
        label: "device".into(),
        run: None,
    });
    layout
}

/// A layout is used for more than one project. The other one has a recording of the same clock, not the run that the layout
/// was saved with.
#[test]
fn a_saved_layout_knows_its_clock_in_another_project() {
    let root = tempfile::tempdir().expect("scratch");
    let open = |name: &str| Store::open(&root.path().join(name), StoreOptions::deterministic()).expect("a store");
    let (from, here) = (open("from.wwt"), open("here.wwt"));
    let _runs = [
        run(&from, "monday", false, &[clock(KEY, 9)]),
        run(&here, "tuesday", false, &[clock(KEY, 9)]),
    ];
    let mut layout = on_clock(KEY);
    layout.save_clocks(&from.clock_names());
    layout.load_clocks(&here.clock_names());
    let reference = layout.reference.expect("a clock");
    assert_eq!(reference.matches(&clock(KEY, 9)), ClockMatch::Same);
}

/// A recording takes the key that the module's clock of a layout went by.
#[test]
#[ignore = "CORE-235: a layout does not follow the names"]
fn a_layout_in_memory_goes_on_with_its_clock_when_another_takes_the_name() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let module = run(&store, "module", true, &[clock(KEY, 9)]);
    let mut layout = on_clock(store.clock_names().name(module.id(), KEY));
    let _recording = run(&store, "recording", false, &[clock(KEY, 6)]);
    layout.save_clocks(&store.clock_names());
    assert_eq!(layout.reference.expect("a clock").run, Some(module.id()));
}

/// A run is taken again and defines the key otherwise than when a comment named it. The store refuses a comment on the new
/// clock; a layout on it is not saved as one on the other.
#[test]
#[ignore = "CORE-235: a layout is saved where a comment is refused"]
fn a_layout_on_a_clock_that_nothing_is_saved_on_is_not_saved_on_another() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    let mut w = run(&store, "device", false, &[clock(KEY, 9)]);
    let actor = Actor { id: ActorId(7), session: 1 };
    let made = store.call_made_as(actor, |_, id| {
        Ok::<_, std::convert::Infallible>(eventfull_core::CallOwned::PutItem(eventfull_core::UserItemOwned {
            id,
            anchors: vec![eventfull_core::AnchorOwned {
                clock: KEY,
                place: eventfull_core::Place::At(Tick(1)),
                on: eventfull_core::OnOwned::Time,
                run: None,
            }],
            parent: None,
            payload: eventfull_core::TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: Vec::new() },
            based_on: None,
            attachments: Vec::new(),
        }))
    });
    made.expect("a comment");
    w.close(eventfull_store::CloseAs::Closed).expect("closes");
    let mut w = store.reopen(w.id(), RunOptions::deterministic()).expect("taken again");
    w.add_clock(&clock(KEY, 6)).expect("the file does not have the clock");
    let names = store.clock_names();
    let mut layout = on_clock(names.name(w.id(), KEY));
    layout.save_clocks(&names);
    let saved = layout.reference.expect("a clock");
    let said = names.said(ClockRef { key: saved.key, run: saved.run }).map(|(rate, _)| rate);
    assert_ne!(said, Some(clock(KEY, 9).rate()), "the comment's clock, not the layout's");
}
