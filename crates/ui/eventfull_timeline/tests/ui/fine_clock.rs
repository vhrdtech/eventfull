//! A lane whose run ticks finer than the view's clock (TL-396): three items inside one tick of the view are three stops,
//! a click near one snaps to it, and a selection between two has their exact length.

use egui::{Key, Modifiers, PointerButton, Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::hosts::write_edges;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, ExactTicks, FloatSecs, Moment, MomentDef, Tick, Ticks};
use eventfull_timeline::widget::JUMP_REACH_PX;
use eventfull_timeline::window::bar::BarParts;
use eventfull_view::jump::STOP_GAP_PX;
use eventfull_view::ruler::THIN_SPACE;
use eventfull_view::shape::SelectTool;
use eventfull_view::snap::CursorSnap;
use eventfull_view::{MomentSpan, Selection, ViewState, Window};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrap};

use crate::hover::at_along;
use crate::jump::{button, lane};
use crate::widget::{State, harness_of, settle, state_of, until};

/// The items' places inside one tick of the view's clock, in thousandths of it.
const INSIDE: [i64; 3] = [200, 500, 800];
/// The window's length, and how much of it lies before the tick with the items.
const SPAN: FloatSecs = FloatSecs::of(3e-9);
const BEFORE: FloatSecs = FloatSecs::of(-1e-9);

/// A lane of three edges on a clock of `parts` ticks a nanosecond, inside the tick `at` of the view's.
struct Edges {
    parts: u32,
    at: i64,
}

/// A clock of 1 ps a few microseconds in, and one of 1 fs at 2 h 30 min, near the end of what it counts.
const BOTH: [Edges; 2] = [Edges { parts: 1_000, at: 4_321 }, Edges { parts: 1_000_000, at: 9_000_000_000_000 }];

impl Edges {
    /// Where edge `k` is on the view's clock.
    fn place(&self, k: usize) -> Moment {
        Moment::new(Tick(self.at), u128::try_from(INSIDE[k]).expect("positive"), 1_000).expect("a fraction")
    }

    /// The timeline over the edges, the window over the tick that holds them, and their track.
    fn shown(&self) -> (Harness<'static, State>, TrackId) {
        let sample = SampleStore::new(9).expect("sample store");
        let parts = i64::from(self.parts);
        let ticks = INSIDE.map(|k| self.at * parts + k * parts / 1_000);
        let (_, track) = write_edges(&sample.store, self.parts, &ticks).expect("the edges");
        let mut s = state_of(sample);
        s.view = self.view(&s.view);
        let mut h = harness_of(s);
        settle(&mut h, 8);
        (h, track)
    }

    /// A view on the clock of `like`, the window over the tick that holds the edges.
    fn view(&self, like: &ViewState) -> ViewState {
        let clock = like.clock().clone();
        let window = Window::new(AxisAnchor::new(clock.key(), Tick(self.at)), BEFORE, SPAN).expect("window");
        ViewState::new(clock, window).expect("view")
    }

    /// Where on screen `thousandths` of the tick that holds the edges is, in the middle of the lane of `track`.
    fn on_screen(h: &Harness<'_, State>, track: TrackId, thousandths: i64) -> Pos2 {
        let along = (1.0 + thousandths as f64 / 1_000.0) * 1e-9 / SPAN.get() * f64::from(lane(h, track).width());
        at_along(h, track, along)
    }
}

fn click(h: &mut Harness<'_, State>, at: Pos2, modifiers: Modifiers) {
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers });
        h.step();
    }
}

/// `m` as it comes back from its saved form.
fn saved(m: Moment) -> Moment {
    let mut bytes = [0; 64];
    let bytes = MomentDef::from(m).to_ww_bytes(&mut bytes).expect("fits");
    MomentDef::from_ww_bytes_owned(bytes).expect("reads").into()
}

#[test]
fn each_edge_inside_a_tick_is_a_stop() {
    for e in BOTH {
        let (mut h, track) = e.shown();
        h.state_mut().view.set_cursor(Some(Tick(e.at)));
        let body = lane(&h, track);
        let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
        let left = pos2(body.left() + JUMP_REACH_PX / 2.0, body.center().y);
        let window = h.state().view.window();
        let on = [0, 1, 2].map(|k| (k, right, "Next ", Key::CloseBracket));
        let back = [1, 0].map(|k| (k, left, "Previous ", Key::OpenBracket));
        for (k, at, what, key) in on.into_iter().chain(back) {
            button(&mut h, at, what, true);
            h.key_press(key);
            h.step();
            let view = &h.state().view;
            assert_eq!(view.cursor_moment(), Some(e.place(k)), "edge {k} of {} parts", e.parts);
            assert_eq!(view.cursor(), Some(Tick(e.at)), "the tick below it");
            assert_eq!(view.window(), window, "shown already, the view stays");
        }
    }
    const { assert!(STOP_GAP_PX < 100.0, "the edges lie further apart on screen than jumps step over") };
}

#[test]
fn a_click_near_an_edge_snaps_to_it() {
    for e in BOTH {
        let (mut h, track) = e.shown();
        h.state_mut().layout.cursor_snap = CursorSnap::Samples { track };
        for (k, near) in [(1, 560), (0, 150), (2, 700), (1, 400)] {
            let at = Edges::on_screen(&h, track, near);
            click(&mut h, at, Modifiers::NONE);
            until(&mut h, "the snapped cursor", |s| s.view.cursor_moment() == Some(e.place(k)));
            let moved = h.state().moves.last().copied().expect("the cursor moved");
            assert_eq!((moved.to, moved.moment), (Some(Tick(e.at)), Some(e.place(k))), "the host hears both");
        }
    }
}

/// The zoom tells picoseconds apart: a free click lands on the nearest one, and with the lane's clock a thousand times
/// finer still on the nanosecond, as no femtosecond shows.
#[test]
fn a_free_click_lands_on_a_tick_the_zoom_tells_apart() {
    for (e, fine) in BOTH.into_iter().zip([true, false]) {
        let (mut h, track) = e.shown();
        let clock = h.state().view.clock().clone();
        let close = Window::new(AxisAnchor::new(clock.key(), Tick(e.at)), FloatSecs::of(0.1e-9), FloatSecs::of(0.2e-9));
        h.state_mut().view = ViewState::new(clock, close.expect("window")).expect("view");
        settle(&mut h, 8);
        let at = lane(&h, track).center();
        click(&mut h, at, Modifiers::NONE);
        let m = h.state().view.cursor_moment().expect("a cursor");
        if fine {
            let (num, den) = m.fraction();
            assert_eq!(1_000 % den, 0, "on a picosecond: {num}/{den}");
            let off = m.lossy_since(Moment::new(Tick(e.at), 1, 5).expect("a fifth"));
            assert!(off.abs() < 0.002, "under the pointer: {off} ns off");
        } else {
            assert_eq!(m, Moment::at(Tick(e.at)), "the nearest nanosecond");
        }
    }
}

#[test]
fn a_selection_between_two_edges_is_exact() {
    for e in BOTH {
        let (mut h, track) = e.shown();
        let first = Edges::on_screen(&h, track, INSIDE[0]);
        click(&mut h, first, Modifiers::NONE);
        let second = Edges::on_screen(&h, track, INSIDE[1]);
        h.event(egui::Event::ModifiersChanged(Modifiers::SHIFT));
        click(&mut h, second, Modifiers::SHIFT);
        h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
        assert_eq!(h.state().view.selection().items().len(), 2, "the two edges");
        let s = h.state_mut();
        s.timeline.as_mut().expect("timeline").selection_to_range(&s.view);
        until(&mut h, "the range", |s| !s.converted.is_empty());
        let range = h.state().view.selection().range_moments().expect("a range");
        assert_eq!(range, MomentSpan::between(e.place(0), e.place(1)));
        assert_eq!(range.length().ok(), ExactTicks::new(Ticks(0), 3, 10).ok(), "300 ps to the last digit");
        let whole = h.state().view.selection().range().expect("a range");
        assert_eq!((whole.start(), whole.end()), (Tick(e.at), Tick(e.at + 1)), "in whole ticks, what holds it");

        // kept by a host and given to a new view
        let cursor = e.place(2);
        h.state_mut().view.set_cursor_moment(Some(cursor));
        let mut again = e.view(&h.state().view);
        again.set_cursor_moment(Some(saved(cursor)));
        let kept = MomentSpan::new(saved(range.start()), saved(range.end())).expect("in order");
        again.select(Selection::range_on_moments(kept, [track]));
        assert_eq!(again.cursor_moment(), Some(cursor));
        assert_eq!(again.selection(), h.state().view.selection());

        // the same items, out of the range again
        let s = h.state_mut();
        s.timeline.as_mut().expect("timeline").selection_to_items(&s.view);
        until(&mut h, "the items", |s| s.converted.len() == 2);
        let items: Vec<u64> = h.state().view.selection().items().iter().map(|i| i.ordinal).collect();
        assert_eq!(items, [0, 1], "the third edge lies outside");
    }
}

/// The readout bar and a jump's tip say the exact place, between two ticks of the view's clock.
#[test]
fn the_bar_and_a_jump_s_tip_say_exact_places() {
    let e = &BOTH[0];
    let (mut h, track) = e.shown();
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    let s = h.state_mut();
    s.view.set_cursor_moment(Some(e.place(0)));
    s.view.select(Selection::range_only_moments(MomentSpan::between(e.place(0), e.place(1))));
    let bar = BarParts::of(&h.state().view, &[], SelectTool::default());
    let said: Vec<String> = bar
        .fields()
        .map(|f| format!("{} {}", f.label, f.value.replace([THIN_SPACE, '\u{2007}'], "")))
        .collect();
    assert_eq!(
        said,
        [
            "cursor 00:00:00.000004321200",
            "selection 00:00:00.000004321200 → 00:00:00.000004321500",
            "Δ 300 ps · 3.33 GHz",
        ]
    );
    let body = lane(&h, track);
    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    let r = button(&mut h, right, "Next ", true);
    h.hover_at(r.center());
    let tip = (0..100)
        .find_map(|_| {
            h.step();
            let all = h.query_all(By::new().predicate(|_| true));
            let texts = all.filter_map(|n| n.accesskit_node().label().or(n.accesskit_node().value()));
            texts.map(|t| t.replace(THIN_SPACE, "")).find(|t| t.contains(" at 0"))
        })
        .expect("a tip");
    assert_eq!(tip, "Next start or end at 0:00:00.000004321500 (])");
}
