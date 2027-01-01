//! A lane's jump buttons and keys (TL-27, TL-297): shown near a lane's ends while the pointer is there, they put the
//! cursor on the track's previous or next item, on every lane kind and clock, and move the view only when it does not
//! show it, the zoom kept; with nowhere to go they show disabled and say why.

use egui::{Pos2, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::widget::JUMP_REACH_PX;
use eventfull_view::edit::KeyChord;
use eventfull_view::{ViewState, Window};

use crate::widget::{State, drag, harness_of, settle, state_of};

/// The state over `sample` with the window `span_s` long from `start_s` on the 1 ns clock.
fn zoomed(sample: SampleStore, start_s: f64, span_s: f64) -> State {
    let mut s = state_of(sample);
    let clock = s.view.clock().clone();
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("window");
    s.view = ViewState::new(clock, window).expect("view");
    s
}

/// The body of `track`'s lane on screen.
pub(crate) fn lane(h: &Harness<'_, State>, track: TrackId) -> Rect {
    h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("lane on screen")
}

/// Steps with the pointer at `at` until the button whose label starts with `what` shows `enabled`; its box.
pub(crate) fn button(h: &mut Harness<'_, State>, at: Pos2, what: &str, enabled: bool) -> Rect {
    h.hover_at(at);
    for _ in 0..100 {
        h.step();
        if let Some(n) = h.query_by_label_contains(what)
            && n.accesskit_node().is_disabled() != enabled
        {
            return n.rect();
        }
    }
    panic!("{what} not {} after 100 frames", if enabled { "enabled" } else { "disabled" });
}

/// Steps with the pointer near `at` until the button whose label starts with `what` shows, then over it until its
/// tooltip says `why`; its box.
pub(crate) fn disabled(h: &mut Harness<'_, State>, at: Pos2, what: &str, why: &str) -> Rect {
    let r = button(h, at, what, false);
    h.hover_at(r.center());
    for _ in 0..100 {
        h.step();
        if h.query_by_label(why).is_some() {
            assert!(h.get_by_label_contains(what).accesskit_node().is_disabled(), "{what} disabled");
            return r;
        }
    }
    let said: Vec<String> = h.query_all_by_label_contains(" the view").filter_map(|n| n.accesskit_node().label()).collect();
    panic!("{what} never said {why:?}: {said:?}");
}

/// The item starts of `track` in the sample's run.
pub(crate) fn starts(s: &SampleStore, track: TrackId) -> Vec<i64> {
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = eventfull_store::JoinedReads::alone(&run, track).expect("event reads");
    reads.own().iter_times(0..reads.end()).map(|t| t.expect("an item reads").start).collect()
}

/// The harness over a sample store, the window `span_s` from `start_s`, tooltips at once.
pub(crate) fn harness(sample: SampleStore, start_s: f64, span_s: f64) -> Harness<'static, State> {
    let mut h = harness_of(zoomed(sample, start_s, span_s));
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    settle(&mut h, 8);
    h
}

/// Points at `at`, waits for the enabled button `what`, presses `key`; the cursor's tick then.
pub(crate) fn press(h: &mut Harness<'_, State>, at: Pos2, what: &str, key: egui::Key) -> i64 {
    button(h, at, what, true);
    h.key_press(key);
    h.step();
    crate::glided(h, |s| &s.view);
    h.state().view.cursor().expect("a jump puts the cursor").0
}

/// With the pointer over `track`'s lane, `]` goes to each tick of `on`, then `[` to each of `back`. The view shows the
/// cursor each time at the zoom it had, and stays where it was while it already shows the stop.
fn steps(h: &mut Harness<'_, State>, track: TrackId, on: &[i64], back: &[i64]) {
    let body = lane(h, track);
    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    let left = pos2(body.left() + JUMP_REACH_PX / 2.0, body.center().y);
    let jumps = on.iter().map(|t| (t, right, "Next ", "A step on", egui::Key::CloseBracket));
    let jumps = jumps.chain(back.iter().map(|t| (t, left, "Previous ", "A step back", egui::Key::OpenBracket)));
    for (k, (want, at, fine, coarse, key)) in jumps.enumerate() {
        let window = h.state().view.window();
        let shown = window.visible(h.state().view.clock()).expect("ticks");
        h.hover_at(at);
        h.step();
        let what = if h.query_by_label_contains(coarse).is_some() {
            coarse
        } else {
            fine
        };
        assert_eq!(press(h, at, what, key), *want, "jump {k}");
        let now = h.state().view.window();
        assert!((now.span().get() - window.span().get()).abs() < 1e-12, "jump {k}: the zoom kept");
        if shown.start().0 <= *want && *want < shown.end().0 {
            assert_eq!(now, window, "jump {k}: shown already, the view stays");
        }
        let shown = now.visible(h.state().view.clock()).expect("ticks");
        assert!(shown.start().0 <= *want && *want <= shown.end().0, "jump {k}: the view shows it");
    }
}

/// Nanoseconds in a millisecond.
pub(crate) const MS: i64 = 1_000_000;

/// The store of a lane of every kind, and its track `label`'s id.
pub(crate) fn every_kind(label: &str) -> (SampleStore, TrackId) {
    let sample = SampleStore::with_every_kind(17).expect("sample store");
    let [.., mic, mode, steps, level] = sample.more[..] else {
        panic!("the tracks of every kind")
    };
    let id = match label {
        "machine.mode" => mode,
        "job.steps" => steps,
        "tank.level" => level,
        "mic0" => mic,
        _ => panic!("no track {label}"),
    };
    (sample, id)
}

#[test]
fn an_event_lane_jumps_item_by_item_inside_the_window_and_past_it() {
    let sample = SampleStore::new(41).expect("sample store");
    let frames = sample.tracks[0];
    let starts = starts(&sample, frames);
    let first = starts[0];
    // items far enough apart to draw as marks of their own: 3 points of 20 ms over the lane
    let mut h = harness(sample, first as f64 / 1e9 - 0.001, 0.02);
    let px = 0.02e9 / f64::from(lane(&h, frames).width());
    let gap = (3.0 * px).ceil() as i64;
    h.state_mut().view.set_cursor(Some(Tick(first)));
    let mut on = vec![first];
    for _ in 0..6 {
        let from = on.last().expect("a stop") + gap;
        on.push(*starts.iter().find(|t| **t >= from).expect("an item"));
    }
    steps(&mut h, frames, &on[1..], &[]);
}

#[test]
fn a_state_lane_jumps_from_change_to_change() {
    let (sample, mode) = every_kind("machine.mode");
    let mut h = harness(sample, 0.0, 1.0);
    steps(&mut h, mode, &[1100 * MS, 1180 * MS, 1600 * MS], &[1180 * MS, 1100 * MS, 420 * MS, 180 * MS, 0]);
}

#[test]
fn a_span_lane_jumps_to_starts_and_ends() {
    let (sample, spans) = every_kind("job.steps");
    let mut h = harness(sample, 0.0, 1.0);
    let on = [520, 610, 900, 1000, 1050, 1300].map(|t| t * MS);
    let back = [1050, 1000, 900, 610, 520, 400].map(|t| t * MS);
    steps(&mut h, spans, &on, &back);
}

#[test]
fn a_series_lane_jumps_by_round_times_and_gap_edges() {
    let (sample, level) = every_kind("tank.level");
    let mut h = harness(sample, 0.0, 1.0);
    let on = [550, 599, 1200, 1250].map(|t| t * MS);
    let back = [1200, 599, 550, 500].map(|t| t * MS);
    steps(&mut h, level, &on, &back);
}

#[test]
fn a_series_lane_jumps_sample_by_sample_zoomed_in() {
    let (sample, level) = every_kind("tank.level");
    let mut h = harness(sample, 0.0, 0.02);
    steps(&mut h, level, &[11 * MS, 12 * MS, 13 * MS], &[12 * MS, 11 * MS, 10 * MS, 9 * MS]);
}

#[test]
fn a_heat_map_lane_jumps_column_by_column() {
    let (sample, mic) = every_kind("mic0");
    let run = sample.store.read_run(sample.run).expect("the run reads");
    let index = run.chain_of(mic).grid_index(mic).expect("an index");
    let columns: Vec<i64> = index.items().map_while(|i| index.tick_of(i)).take_while(|t| *t < 100 * MS).collect();
    let mut h = harness(sample, 0.0, 0.02);
    let k = columns.partition_point(|t| *t <= 10 * MS);
    steps(&mut h, mic, &columns[k..k + 5], &[columns[k + 3], columns[k + 2], columns[k + 1]]);
}

/// The camera's frames count a clock mapped to the view's: a jump goes where the map puts each frame.
#[test]
fn a_lane_on_a_mapped_clock_jumps_where_the_map_puts_its_items() {
    let sample = SampleStore::with_media_clock(17).expect("sample store");
    let [frames, level] = sample.media.expect("media tracks");
    // frames of 40 ms, 0.1 % longer on the host's clock, from 250 ms on
    let frame = |k: i64| 250 * MS + k * 40_040_000;
    let mut h = harness(sample, 0.0, 1.0);
    steps(&mut h, frames, &[frame(7), frame(8), frame(9)], &[frame(8), frame(7), frame(6)]);
    h.state_mut().view.set_cursor(Some(Tick(0)));
    let first = lane(&h, level);
    let right = pos2(first.right() - JUMP_REACH_PX / 2.0, first.center().y);
    assert_eq!(press(&mut h, right, "A step on", egui::Key::CloseBracket), 250 * MS, "the sound's first sample");
}

/// `dev0` counts a clock without a map: its group shows the same seconds from its own start, items 10 ms apart.
#[test]
fn a_lane_on_a_clock_of_its_own_jumps_item_by_item() {
    let sample = SampleStore::with_device_clock(17).expect("sample store");
    let dev = sample.device.expect("device track");
    let mut h = harness(sample, 0.0, 1.0);
    steps(&mut h, dev, &[510 * MS, 520 * MS, 530 * MS], &[520 * MS, 510 * MS, 500 * MS]);
}

#[test]
fn the_buttons_jump_and_say_why_they_cannot() {
    let sample = SampleStore::new(41).expect("sample store");
    let frames = sample.tracks[0];
    let starts = starts(&sample, frames);
    let mut h = harness(sample, -0.01, 0.01);
    let body = lane(&h, frames);
    assert!(h.query_by_label_contains("Next start or end").is_none(), "no button while the pointer is away");

    let left = pos2(body.left() + JUMP_REACH_PX / 2.0, body.center().y);
    let why = "No start or end before the middle of the view on this track";
    let prev = disabled(&mut h, left, "Previous start or end", why);
    drag(&mut h, prev.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
    assert_eq!(h.state().view.cursor(), None, "a click on a disabled button does not put the cursor");

    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    let next = button(&mut h, right, "Next start or end", true);
    drag(&mut h, next.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.cursor(), Some(Tick(starts[0])), "on the first item");
    disabled(&mut h, left, "Previous start or end", "No start or end before the cursor on this track");
}

#[test]
fn a_jump_key_the_host_rebinds_jumps_and_its_old_key_does_not() {
    let sample = SampleStore::new(41).expect("sample store");
    let frames = sample.tracks[0];
    let first = starts(&sample, frames)[0];
    let mut h = harness(sample, -0.01, 0.01);
    let mut map = eventfull_view::InputMap::default();
    map.keys
        .bind("lanes.jump_after", vec![KeyChord::parse("Period").expect("a chord")])
        .expect("a free chord");
    eventfull_timeline::input::set_input_map(&h.ctx, map);
    settle(&mut h, 8);
    let body = lane(&h, frames);
    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    assert_eq!(
        eventfull_timeline::input::key_label(&h.ctx, "lanes.jump_after").as_deref(),
        Some("."),
        "the jump button's tooltip names the new key"
    );
    button(&mut h, right, "Next start or end", true);
    h.key_press(egui::Key::CloseBracket);
    h.step();
    assert_eq!(h.state().view.cursor(), None, "] is no jump key any more");
    assert_eq!(press(&mut h, right, "Next start or end", egui::Key::Period), first);
}
