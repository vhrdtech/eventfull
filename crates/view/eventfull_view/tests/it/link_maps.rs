//! Views linked to a context on another clock through a clock map (API-7).

use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, FloatSecs, MapError, MapSegment, Rate, Ratio64, Tick};
use eventfull_view::{LinkError, OffMap, Selection, ViewContext, ViewState, Window};
use exact_units::Magnitude;

use crate::{close, item, ns, span, view};

/// The other capture's clock: 1 ps ticks.
const PS: ClockKey = ClockKey(2);
/// The context's tick of the other clock's tick 0: the captures start 5 s apart.
const AT: i64 = 5_000_000_000;

fn ps() -> Clock {
    Clock::with_tick_resolution(PS, ClockOrigin::Free, Rate::new(Magnitude::pow10(12)), "other".to_owned()).expect("valid")
}

/// The map from [ps] to [ns]: its tick 0 at [AT], its crystal 0.1 % slow, so a tick spans 1.001 ps; from tick
/// `first` on, to `end` when given.
fn map(first: i64, end: Option<i64>) -> ClockMap {
    let slope = Ratio64::new(1001, 1_000_000).expect("positive");
    let b0 = AT + first * 1001 / 1_000_000;
    let seg = MapSegment::new(Tick(first), end.map(Tick), Tick(b0), slope, 0).expect("not empty");
    ClockMap::new(PS, ClockKey(1), vec![seg]).expect("one segment")
}

/// A view on [ps] showing `start_s` for `span_s` seconds after its tick 0.
fn other(start_s: f64, span_s: f64) -> ViewState {
    let w = Window::new(AxisAnchor::new(PS, Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("valid window");
    ViewState::new(ps(), w).expect("same clock")
}

/// A view on the context's clock and one on [ps] linked through [map], the first one's state shared.
fn linked(m: ClockMap) -> (ViewContext, ViewState, ViewState) {
    let ctx = ViewContext::new(ns().key());
    let mut a = view(5.0, 1.0);
    let mut b = other(0.0, 1.0);
    a.link(&ctx).expect("same clock");
    b.link_through(&ctx, &ns(), m).expect("the map runs from b's clock to the context's");
    (ctx, a, b)
}

#[test]
fn a_cursor_lands_at_the_mapped_tick_both_ways() {
    let (_ctx, mut a, mut b) = linked(map(0, None));
    a.set_cursor(Some(Tick(AT + 1_001_000)));
    assert!(b.sync(), "b hears");
    assert_eq!(b.cursor(), Some(Tick(1_000_000_000)), "1.001 ms of the context is 1 ms of b's clock");

    b.set_cursor(Some(Tick(2_000_000_000)));
    assert!(a.sync(), "and back");
    assert_eq!(a.cursor(), Some(Tick(AT + 2_002_000)));
    assert_eq!(b.off_map(), OffMap::default(), "everything on the map");
}

#[test]
fn a_view_keeps_its_own_tick_through_a_round_trip() {
    let (_ctx, mut a, mut b) = linked(map(0, None));
    // 1234 ps is 1.235 ns: the context holds 1 ns, which maps back to 999 ps
    b.set_cursor(Some(Tick(1234)));
    assert!(a.sync());
    assert_eq!(a.cursor(), Some(Tick(AT + 1)));
    a.zoom(2.0).expect("zooms");
    assert!(b.sync(), "b takes the window");
    assert_eq!(b.cursor(), Some(Tick(1234)), "the shared cursor is still b's own, kept exact");

    a.set_cursor(Some(Tick(AT + 1)));
    assert!(!b.sync(), "the same cursor again changes nothing");
    a.set_cursor(Some(Tick(AT + 2)));
    assert!(b.sync());
    assert_eq!(b.cursor(), Some(Tick(1998)), "a new one crosses");
}

#[test]
fn windows_cross_at_the_maps_rate() {
    let (_ctx, _a, b) = linked(map(0, None));
    assert!(close(b.window().span().get(), 1.0 / 1.001), "b takes a's second at its own rate: {:?}", b.window());
    let visible = b.visible().expect("visible");
    assert!(visible.start().0.abs() <= 1, "from b's tick 0: {visible:?}");

    let (_ctx, mut a, mut b) = linked(map(0, None));
    let w = Window::new(AxisAnchor::new(PS, Tick(0)), FloatSecs::of(1.0), FloatSecs::of(2.0)).expect("valid window");
    b.set_window(w).expect("b's own window");
    assert!(a.sync());
    let v = a.visible().expect("visible");
    assert!((v.start().0 - (AT + 1_001_000_000)).abs() <= 1, "1 s of b is 1.001 s here: {v:?}");
    assert!((v.end().0 - (AT + 3_003_000_000)).abs() <= 1, "{v:?}");
    assert!(!b.sync(), "b's window stays its own");
    assert!(close(b.window().start().get(), 1.0) && close(b.window().span().get(), 2.0));
}

#[test]
fn a_range_crosses_rounded_outward_and_items_as_they_are() {
    let (_ctx, mut a, mut b) = linked(map(0, None));
    a.select(Selection::new([item(3, 1)], Some(span(AT + 1001, AT + 2002))));
    assert!(b.sync());
    assert_eq!(b.selection().range(), Some(span(1_000_000, 2_000_000)));
    assert_eq!(b.selection().items(), &[item(3, 1)], "items cross as they are");

    b.select(Selection::range_on(span(1500, 2500), [eventfull_core::TrackId(4)]));
    assert!(a.sync());
    assert_eq!(a.selection().range(), Some(span(AT + 1, AT + 3)), "1.5015 to 2.5025 ns, rounded outward");
    assert_eq!(a.selection().tracks(), Some(&[eventfull_core::TrackId(4)][..]), "tracks too");
}

#[test]
fn the_skim_crosses_and_stays_the_pointers_own() {
    let (_ctx, mut a, mut b) = linked(map(0, None));
    b.set_skim(Some(Tick(3_000_000)));
    assert_eq!(b.skim(), Some(Tick(3_000_000)));
    assert_eq!(b.skim_elsewhere(), None, "b's own pointer");
    assert!(a.sync());
    assert_eq!(a.skim_elsewhere(), Some(Tick(AT + 3003)));

    a.set_skim(Some(Tick(AT + 1001)));
    assert!(b.sync());
    assert_eq!(b.skim_elsewhere(), Some(Tick(1_000_000)));
}

#[test]
fn a_time_off_the_map_shows_as_off_the_view_never_at_its_edge() {
    // b's clock maps for its first second only: context ticks AT to AT + 1.001 s
    let (_ctx, mut a, mut b) = linked(map(0, Some(1_000_000_000_000)));
    a.set_cursor(Some(Tick(AT - 1)));
    assert!(b.sync());
    assert_eq!(b.cursor(), None, "before the map: no cursor");
    assert!(b.off_map().cursor, "but one off the view");

    a.set_window(Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(9.0), FloatSecs::of(1.0)).expect("valid"))
        .expect("a's window");
    let before = b.window();
    assert!(b.sync());
    assert_eq!(b.window(), before, "a window past the map leaves b's");
    assert!(b.off_map().window);

    a.set_cursor(Some(Tick(AT + 1001)));
    assert!(b.sync());
    assert_eq!(b.cursor(), Some(Tick(1_000_000)), "back on the map");
    assert!(!b.off_map().cursor);

    b.set_cursor(Some(Tick(-5)));
    assert!(a.sync());
    assert_eq!(a.cursor(), None, "no tick of the context is there");
    a.zoom(2.0).expect("zooms");
    assert!(b.sync());
    assert_eq!(b.cursor(), Some(Tick(-5)), "b keeps its own");

    b.unlink();
    assert_eq!(b.off_map(), OffMap::default(), "nothing is off without a link");
}

#[test]
fn a_map_between_other_clocks_or_one_way_is_refused() {
    let ctx = ViewContext::new(ns().key());
    let mut b = other(0.0, 1.0);
    assert_eq!(
        b.link_through(&ctx, &ps(), map(0, None)),
        Err(LinkError::ContextClock { given: PS, context: ClockKey(1) })
    );
    let back = map(0, None).inverse().expect("two-way");
    assert_eq!(b.link_through(&ctx, &ns(), back), Err(LinkError::MapClocks { from: ClockKey(1), to: PS }));
    assert_eq!(b.link_through(&ctx, &ns(), map(0, None).into_one_way()), Err(LinkError::Map(MapError::OneWay)));
    assert!(b.context().is_none(), "no link made");
}
