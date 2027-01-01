//! Items in a lane group on a clock of its own (TL-392): a 1 MHz device clock without a map to the view's. The cards state
//! their time on that clock; a pin's line, Go to and an edit find them where they are drawn on the view's.

use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::{Actor, ActorId, Place, TrackId};
use eventfull_samples::store::{DEVICE_CLOCK, DEVICE_FIRST_TICK, DEVICE_STEP_TICKS, SampleStore};
use eventfull_time::{Clock, FloatSecs, Tick};
use eventfull_timeline::widget::{GO_TO_LABEL, Timeline};
use eventfull_view::edit::Editor;
use eventfull_view::time_text::clock_time;

use crate::hover::{at_along, marks};
use crate::pinned::pinned;
use crate::widget::{State, card_up, harness_of, over_seconds, settle, state_of, until};

/// The item hovered, and the nanosecond of the view's clock it is drawn at: 8 steps of 10 ms.
const ITEM: u64 = 8;
const FLAG_NS: i64 = 80_000_000;

const WIDGET: Actor = Actor { id: ActorId(7), session: 1 };

fn device() -> Clock {
    eventfull_samples::clock(DEVICE_CLOCK, exact_units::Magnitude::pow10(6), "dev0").expect("a clock")
}

/// When item `ordinal` is on the device's clock, to its last digit.
fn exact(ordinal: u64) -> String {
    let tick = DEVICE_FIRST_TICK + i64::try_from(ordinal).expect("a tick") * DEVICE_STEP_TICKS;
    clock_time(&device(), Tick(tick), None).to_string()
}

/// The first `seconds` of the run, and the device's track.
fn over(seconds: f64) -> (Harness<'static, State>, TrackId) {
    let sample = SampleStore::with_device_clock(6).expect("sample store");
    let mut h = harness_of(over_seconds(state_of(sample), seconds));
    settle(&mut h, 8);
    let dev = h.state().sample.device.expect("device track");
    (h, dev)
}

/// Rests the pointer on [ITEM], drawn alone.
fn on_item(h: &mut Harness<'_, State>, dev: TrackId) -> egui::Pos2 {
    let ((a, b), _) = marks(h, dev).into_iter().find(|(_, o)| *o == (ITEM..ITEM + 1)).expect("the item alone");
    let at = at_along(h, dev, f64::midpoint(a, b));
    h.hover_at(at);
    card_up(h);
    at
}

fn said(h: &Harness<'_, State>, text: &str) -> usize {
    h.query_all_by_label_contains(text).count()
}

#[test]
fn a_card_states_an_item_s_time_on_the_group_s_clock() {
    let (mut h, dev) = over(0.2);
    on_item(&mut h, dev);
    let at = exact(ITEM);
    assert!(said(&h, &at) > 0, "{at}");

    let (mut h, dev) = over(40.0);
    let ((a, b), all) = marks(&h, dev).into_iter().max_by_key(|(_, o)| o.end - o.start).expect("a mark");
    assert!(all.end - all.start > 1, "a group");
    let at = at_along(&h, dev, f64::midpoint(a, b));
    h.hover_at(at);
    card_up(&mut h);
    // as finely as a point of the screen covers
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(dev)).expect("on screen");
    let point = FloatSecs::of(40.0 / f64::from(lane.width()));
    let items = h.state().timeline.as_ref().and_then(Timeline::hovered).expect("hovered").2;
    let times: Vec<String> = items.iter().map(|i| clock_time(&device(), Tick(i.start), Some(point)).to_string()).collect();
    assert!(times.iter().any(|t| said(&h, t) > 0), "{times:?}");
}

#[test]
fn a_pinned_card_finds_its_item_in_the_group() {
    let (mut h, dev) = over(0.2);
    let at = on_item(&mut h, dev);
    h.key_press(Key::P);
    until(&mut h, "the card pinned", |s| pinned(s).first().is_some_and(|p| p.rect.is_some()));
    let line = |s: &State| pinned(s).first().and_then(|p| p.line);
    let drawn = line(h.state()).expect("a line");
    assert!(drawn.past.is_none() && (drawn.to.x - at.x).abs() < 1.0, "{drawn:?} on the item at {at:?}");
    let time = exact(ITEM);
    h.event(egui::Event::PointerGone);
    until(&mut h, "the hover card down", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_none());
    assert!(said(&h, &time) > 0, "{time}");

    h.state_mut().view.pan(FloatSecs::of(0.5)).expect("pans");
    until(&mut h, "the item out of view", |s| line(s).is_some_and(|l| l.past.is_some()));
    h.get_by_label(GO_TO_LABEL).click();
    until(&mut h, "the item back in view", |s| line(s).is_some_and(|l| l.past.is_none()));
}

#[test]
fn a_pinned_group_lists_its_items() {
    let (mut h, dev) = over(40.0);
    let ((a, b), all) = marks(&h, dev).into_iter().max_by_key(|(_, o)| o.end - o.start).expect("a mark");
    let at = at_along(&h, dev, f64::midpoint(a, b));
    h.hover_at(at);
    card_up(&mut h);
    h.key_press(Key::P);
    until(&mut h, "the card pinned", |s| pinned(s).first().is_some_and(|p| p.rect.is_some()));
    h.event(egui::Event::PointerGone);
    until(&mut h, "the hover card down", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_none());
    let times = (all.start..all.end).map(exact);
    let listed = times.filter(|t| said(&h, t) > 0).count();
    assert!(listed > 1, "{listed} of {all:?} at their times");
}

#[test]
fn a_flag_on_an_item_lands_where_it_is_drawn() {
    let (mut h, dev) = over(0.2);
    let editor = Editor::new(WIDGET, h.state().view.clock().key());
    h.state_mut().timeline.as_mut().expect("timeline").set_editor(Some(editor));
    on_item(&mut h, dev);
    h.key_press_modifiers(Modifiers::NONE, Key::F);
    settle(&mut h, 4);
    let editor = h.state().timeline.as_ref().and_then(Timeline::editor).expect("an editor");
    let made = editor.items().last().expect("a flag").item.anchor().expect("anchored");
    assert_eq!(made.on.item().map(|i| i.ordinal), Some(ITEM));
    assert_eq!(made.clock, eventfull_samples::HOST);
    let Place::At(t) = made.place else { panic!("{:?}", made.place) };
    assert!(t.0.abs_diff(FLAG_NS) <= 1000, "{t:?}");
}
