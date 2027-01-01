//! Items that came past the reorder window, which the store keeps in a run beside their own (TL-388): every lane kind
//! draws them in their place, and a jump, a click and a small lane reach them under the run and number they have.

use std::sync::Arc;

use egui::{Modifiers, PointerButton, pos2, vec2};
use egui_kittest::Harness;
use eventfull_core::{ItemRef, RunId};
use eventfull_samples::Item;
use eventfull_samples::store::{LiveSample, SampleStore};
use eventfull_store::LaneTrack;
use eventfull_time::{FloatSecs, Tick};
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{LaneSource, SmallLane, Span};
use eventfull_timeline::surface::{Body, Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use eventfull_view::icons::LaneForm;
use eventfull_view::status::{LaneState, StateKind};
use eventfull_view::{Orientation, Window};

use crate::jump::{MS, harness, press};
use crate::selection::{click, lane_rect};
use crate::widget::{State, drag, settle, until};

/// Counts the items the marks of the last body hold, and draws none.
#[derive(Default)]
struct Counted(u64);

impl SurfaceProvider for Counted {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, surface: &Surface<'_>) {
        if let Body::Events(l) = surface.body {
            self.0 = l.marks.iter().take(l.errors_from).map(|m| m.count).sum();
        }
    }
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}

/// When the late item starts, between the first two items.
const LATE: Tick = Tick(MS / 2);

/// The harness over a live run of 150 items 1 ms apart and one that came late, at [LATE], the first `span_s` in view.
fn live(span_s: f64) -> (Harness<'static, State>, LiveSample, ItemRef) {
    let h = harness(SampleStore::new(7).expect("sample store"), 0.0, span_s);
    let mut live = h.state().sample.live("bus.live").expect("live run");
    live.push(150).expect("push");
    live.push_at(LATE).expect("a late item");
    let late = ItemRef {
        run: backfill(h.state(), live.run()),
        track: live.track,
        ordinal: 0,
    };
    (h, live, late)
}

/// The run that holds `run`'s late items.
fn backfill(s: &State, run: RunId) -> RunId {
    s.sample.store.snapshot().expect("a snapshot").runs[&run]
        .backfill
        .as_ref()
        .expect("a backfill run")
        .run
}

/// The starts of the marks of `item`'s lane, when it is an event lane.
fn mark_starts(s: &State, item: ItemRef) -> Vec<Tick> {
    match s.timeline.as_ref().and_then(|t| t.body(item.track)) {
        Some(Body::Events(l)) => l.marks.iter().take(l.errors_from).map(|m| m.start).collect(),
        _ => Vec::new(),
    }
}

/// How many items the marks of `item`'s lane hold.
fn drawn(s: &State, item: ItemRef) -> u64 {
    match s.timeline.as_ref().and_then(|t| t.body(item.track)) {
        Some(Body::Events(l)) => l.marks.iter().take(l.errors_from).map(|m| m.count).sum(),
        _ => 0,
    }
}

/// Clicks the late mark of `item`'s lane, the first 4 ms in view.
fn click_late(h: &mut Harness<'_, State>, item: ItemRef) {
    let r = lane_rect(h, item.track);
    let x = r.left() + r.width() * (LATE.0 as f32 / (4 * MS) as f32);
    click(h, Modifiers::NONE, pos2(x + 1.0, r.center().y));
}

fn selected(s: &State) -> Vec<ItemRef> {
    s.view.selection().items().to_vec()
}

#[test]
fn a_late_mark_is_drawn_in_its_place_and_selected_by_its_own_name() {
    let (mut h, _live, late) = live(0.004);
    until(&mut h, "the late mark", |s| mark_starts(s, late).contains(&LATE));
    let starts = mark_starts(h.state(), late);
    assert_eq!(starts[..3], [Tick(0), LATE, Tick(MS)], "in order of time");
    click_late(&mut h, late);
    assert_eq!(selected(h.state()), [late], "the run and number the store keeps it under");
}

/// The runs' items keep their order and names over the close, so a selection made live stays on the same item.
#[test]
fn a_selected_late_item_stays_selected_once_the_run_closes() {
    let (mut h, live, late) = live(0.004);
    until(&mut h, "the late mark", |s| mark_starts(s, late).contains(&LATE));
    click_late(&mut h, late);
    let before = mark_starts(h.state(), late);
    let run = live.run();
    // closed, a run no put shows has no lane
    h.state().sample.store.put(run, &[late.track], None, eventfull_store::Aborted::Refuse).expect("put");
    live.close().expect("close");
    settle(&mut h, 20);
    assert!(!h.state().sample.store.is_written(run), "the run is closed");
    until(&mut h, "the late mark, closed", |s| mark_starts(s, late).contains(&LATE));
    assert_eq!(mark_starts(h.state(), late), before);
    assert_eq!(selected(h.state()), [late]);
}

#[test]
fn a_late_span_is_drawn_among_the_spans() {
    let mut h = harness(SampleStore::new(7).expect("sample store"), 0.0, 3.0);
    let mut live = h.state().sample.live("video.live").expect("live run");
    live.push_frames(100).expect("push");
    live.push_item(&Item {
        start: LATE,
        end: Tick(3 * MS),
        flags: 0,
        payload: b"late".to_vec(),
    })
    .expect("a late span");
    let late = ItemRef {
        run: backfill(h.state(), live.run()),
        track: live.track,
        ordinal: 0,
    };
    settle(&mut h, 20);
    assert_eq!(drawn(h.state(), late), 101, "every span, zoomed out");
    let near = Window::new(h.state().view.window().anchor(), FloatSecs::of(0.0), FloatSecs::of(0.01)).expect("a window");
    h.state_mut().view.set_window(near).expect("the window");
    until(&mut h, "the late span", |s| mark_starts(s, late).contains(&LATE));
}

#[test]
fn a_jump_stops_at_a_late_item() {
    let (mut h, _live, late) = live(0.004);
    until(&mut h, "the late mark", |s| mark_starts(s, late).contains(&LATE));
    h.state_mut().view.set_cursor(Some(Tick(0)));
    let r = lane_rect(&h, late.track);
    let right = pos2(r.right() - eventfull_timeline::widget::JUMP_REACH_PX / 2.0, r.center().y);
    assert_eq!(press(&mut h, right, "Next ", egui::Key::CloseBracket), LATE.0);
    let left = pos2(r.left() + eventfull_timeline::widget::JUMP_REACH_PX / 2.0, r.center().y);
    h.state_mut().view.set_cursor(Some(Tick(MS)));
    assert_eq!(press(&mut h, left, "Previous ", egui::Key::OpenBracket), LATE.0);
}

#[test]
fn a_late_item_has_its_icon() {
    let (mut h, _live, late) = live(0.004);
    h.state_mut().layout.lane_mut(late.track).form = LaneForm::Icons;
    until(&mut h, "an icon at the late item", |s| {
        let body = s.timeline.as_ref().and_then(|t| t.body(late.track));
        matches!(body, Some(Body::Icons(l)) if l.icons.iter().any(|i| i.tick == LATE))
    });
}

/// With time down a late packet has its row between the two it falls between, and a click selects it by its own name.
#[test]
fn a_late_packet_has_its_row() {
    let mut h = harness(SampleStore::new(7).expect("sample store"), 0.0, 0.004);
    h.state_mut().layout.arrangement.orientation = Orientation::Vertical;
    h.step();
    let decoders = Arc::new(eventfull_sample_decoders::decoders());
    h.state_mut().timeline.as_mut().expect("a timeline").set_decoders(decoders);
    let mut live = h.state().sample.live_packets("can.live").expect("live run");
    let frame = eventfull_datagen::can::packets(7)
        .first()
        .map(|f| eventfull_samples::can::item(f).payload)
        .expect("a frame");
    let at = |t: i64| Item {
        start: Tick(t),
        end: Tick(t + MS / 8),
        flags: 0,
        payload: frame.clone(),
    };
    for k in 0..150 {
        live.push_item(&at(k * MS)).expect("push");
    }
    live.push_item(&at(LATE.0)).expect("a late packet");
    let late = ItemRef {
        run: backfill(h.state(), live.run()),
        track: live.track,
        ordinal: 0,
    };
    let row = |s: &State| match s.timeline.as_ref()?.body(late.track)? {
        Body::Packets(l) => l.rows.iter().find(|r| r.shown && r.ordinal == 1).map(|r| r.line),
        _ => None,
    };
    // the second in time, below the first and above the third
    until(&mut h, "the late packet's row", |s| row(s).is_some());
    let line = row(h.state()).expect("a row");
    let rect = lane_rect(&h, late.track);
    drag(&mut h, pos2(rect.center().x, rect.min.y + line as f32), egui::Vec2::ZERO, PointerButton::Primary);
    let t = h.state().timeline.as_ref().expect("a timeline");
    assert_eq!(t.selected(), Some((LaneTrack::of(late.track), late)));
}

#[test]
fn a_small_lane_draws_a_late_item() {
    let sample = SampleStore::new(7).expect("sample store");
    let mut live = sample.live("bus.live").expect("live run");
    live.push(150).expect("push");
    live.push_at(LATE).expect("a late item");
    let source = LaneSource { track: live.track.into(), field: None };
    let mut reader = LaneReader::new(Arc::clone(&sample.store), eventfull_samples::ns_clock().expect("a clock"));
    let mut h = Harness::builder().with_size(vec2(420.0, 80.0)).build_ui_state(
        move |ui, seen: &mut Counted| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            reader.follow(ui.ctx(), Tick(200 * MS));
            let lane = SmallLane::new(&source, "Bus").size(vec2(400.0, 60.0));
            let lane = lane.span(Span::Between(Tick(0), Tick(200 * MS)));
            lane.show(ui, &mut reader, seen, &Theme::for_egui(egui::Theme::Light));
        },
        Counted::default(),
    );
    for _ in 0..100 {
        h.step();
        if h.state().0 == 151 {
            return;
        }
    }
    panic!("{} items drawn of 151", h.state().0);
}

/// A store without room to sort late items in: the lane draws the run's own items, and its light says how many it leaves
/// out and what shows them.
#[test]
fn a_lane_says_which_late_items_it_leaves_out() {
    let mut h = harness(SampleStore::without_late_room(7).expect("sample store"), 0.0, 0.2);
    let mut live = h.state().sample.live("bus.live").expect("live run");
    live.push(150).expect("push");
    live.push_at(LATE).expect("a late item");
    let late = ItemRef {
        run: backfill(h.state(), live.run()),
        track: live.track,
        ordinal: 0,
    };
    settle(&mut h, 20);
    assert_eq!(drawn(h.state(), late), 150, "the run's own");
    let t = h.state().timeline.as_ref().expect("a timeline");
    let (_, status) = t.lane_light(late.track).expect("the lane's light");
    assert_eq!(status.top().map(LaneState::kind), Some(StateKind::LateLeft), "before that it is live");
    assert!(
        status.tip().contains("no room to sort 1 late item here; a straightened copy of the run shows it"),
        "{}",
        status.tip()
    );
}
