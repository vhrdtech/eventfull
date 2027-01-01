//! Digital signals as lanes (TL-394): a bank gets lanes by itself, in groups by scope that fold; an app's own lanes take
//! the place of those for the signals they show; the card and the values at the cursor name the state; the jumps go from
//! change to change; a bank still being written goes on.

use egui::{Pos2, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::logic::{self, CYCLE, LONE_X, signal};
use eventfull_samples::store::{DEVICE_CLOCK, SampleStore};
use eventfull_signal_view::{LogicLane, Look, MarkKind, ValueStyle};
use eventfull_time::{FloatSecs, Tick, Ticks};
use eventfull_timeline::signals::{SignalLane, SignalSource};
use eventfull_timeline::widget::Timeline;
use eventfull_view::lanes::Entry;
use eventfull_view::{GroupKeyOwned, Orientation, Viewport};

use crate::widget::{State, harness_of, settle, state_of, until};

/// A harness tall enough for every lane of the design, over `sample`.
fn shown(sample: SampleStore) -> Harness<'static, State> {
    let mut h = harness_of(state_of(sample));
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    settle(&mut h, 8);
    h
}

/// The design's closed run beside the sample's tracks, none of which shows; the bank.
fn design() -> (Harness<'static, State>, TrackId) {
    let sample = SampleStore::new(3).expect("sample store");
    let (_, track) = logic::write(&sample.store).expect("the design's run");
    (without_tracks(sample), track)
}

/// [shown] with the lanes of tracks hidden: the signals have the window.
fn without_tracks(sample: SampleStore) -> Harness<'static, State> {
    let tracks = sample.tracks;
    let mut state = state_of(sample);
    for t in tracks {
        state.layout.lane_mut(t).hidden = true;
    }
    let mut h = harness_of(state);
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    settle(&mut h, 8);
    h
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

fn id(track: TrackId, signal: u32) -> String {
    format!("bank:{:016x}:{signal}", track.0)
}

fn path(segments: &[&str]) -> GroupKeyOwned {
    GroupKeyOwned::Path { segments: segments.iter().map(|s| (*s).to_owned()).collect() }
}

/// The lanes and groups in order: each group by its name with how deep it stands, each signal's lane by its id's end.
fn listed(h: &Harness<'_, State>) -> Vec<String> {
    let entries = timeline(h).lanes().groups.iter().flat_map(|g| &g.entries);
    entries
        .filter_map(|e| match e {
            Entry::Group { label, depth, collapsed, .. } => Some(format!("{depth} {label}{}", if *collapsed { " -" } else { "" })),
            Entry::View { view, .. } => view.rsplit(':').next().map(str::to_owned),
            Entry::Track { .. } => None,
        })
        .collect()
}

/// What the lane `id` drew last.
fn with_lane<R>(h: &mut Harness<'_, State>, id: &str, f: impl FnOnce(&LogicLane) -> R) -> R {
    let t = h.state_mut().timeline.as_mut().expect("shown once");
    f(t.view_mut(id).and_then(|v| v.logic()).expect("a lane of signals"))
}

fn rect(h: &Harness<'_, State>, id: &str) -> Rect {
    timeline(h).view_lane_rect(id).expect("on screen")
}

/// The point on the lane `id` at tick `t`.
fn at(h: &Harness<'_, State>, id: &str, t: i64) -> Pos2 {
    let (r, w) = (rect(h, id), h.state().view.window());
    let share = (t as f64 / 1e9 - w.start().get()) / w.span().get();
    pos2(r.left() + r.width() * share as f32, r.center().y)
}

fn zoom(h: &mut Harness<'_, State>, start_s: f64, span_s: f64) {
    let w = h.state().view.window();
    let to = eventfull_view::Window::new(w.anchor(), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    h.state_mut().view.set_window(to).expect("shown");
    settle(h, 8);
}

/// Every signal of the bank has a lane, in the groups of its scopes, in the bank's order.
#[test]
fn a_bank_gets_lanes_by_itself_in_groups_by_scope() {
    let (h, _) = design();
    let expected = [
        "0 flash_read",
        "1 top",
        "0",
        "1",
        "2 core",
        "2",
        "3",
        "4",
        "2 flash",
        "5",
        "6",
        "7",
        "8",
        "9",
        "10",
        "11",
        "12",
    ];
    assert_eq!(listed(&h), expected);
}

/// Over the whole run the clock is one dense band, and the one unknown half cycle of `irq` has its mark.
#[test]
fn a_lone_unknown_level_shows_over_the_whole_run() {
    let (mut h, track) = design();
    let marks = with_lane(&mut h, &id(track, signal::IRQ), |l| {
        let unknown = l.marks().iter().filter(|m| m.kind == MarkKind::Unknown);
        unknown.map(|m| (m.along0, m.along1)).collect::<Vec<_>>()
    });
    let width = f64::from(rect(&h, &id(track, signal::IRQ)).width());
    let [(from, to)] = marks[..] else { panic!("one mark: {marks:?}") };
    let x = LONE_X as f64 / 2e9 * width;
    assert!(from <= x + 1.0 && x <= to && to - from >= 1.0, "{from} to {to}, the level at {x}");
    let pieces = with_lane(&mut h, &id(track, signal::CLK), |l| l.pieces().len());
    assert!(pieces <= 8, "{pieces} pieces for 4000 edges");
}

/// A folded scope takes its lanes away and says in its row where something changes and is unknown; a click on the row
/// opens it.
#[test]
fn a_scope_folds_into_a_strip_and_a_click_opens_it() {
    let (mut h, track) = design();
    h.state_mut().layout.set_collapsed(&path(&["flash_read", "top"]), true);
    settle(&mut h, 60);
    assert_eq!(listed(&h), ["0 flash_read", "1 top -"]);
    assert!(timeline(&h).view_lane_rect(&id(track, signal::CLK)).is_none());
    let row = h.get_by_label("Open group top").rect();
    h.hover_at(row.center());
    until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::thing_popup).is_some());
    h.step();
    assert!(h.query_by_label_contains("13 lanes").is_some());
    h.drag_at(row.center());
    h.step();
    h.drop_at(row.center());
    settle(&mut h, 60);
    assert!(listed(&h).len() > 2, "open again: {:?}", listed(&h));
}

/// The lanes an app registers show the signals it picked in its order, several in one lane; the bank's own lanes leave
/// those out.
#[test]
fn an_apps_lanes_take_the_place_of_the_banks() {
    let (mut h, track) = design();
    let of = |s| SignalSource::bank(track, s);
    let lane = SignalLane::new("Serial")
        .with("miso", of(signal::MISO), ValueStyle::default())
        .with("sck", of(signal::SCK), ValueStyle::default())
        .in_scope(["Flash pins"]);
    let t = h.state_mut().timeline.as_mut().expect("shown once");
    t.set_view("app.serial", Some(Box::new(lane)));
    settle(&mut h, 8);
    let all = listed(&h);
    assert!(!all.contains(&signal::MISO.to_string()) && !all.contains(&signal::SCK.to_string()), "{all:?}");
    assert!(all.contains(&"0 Flash pins".to_owned()) && all.contains(&"app.serial".to_owned()), "{all:?}");
    let rows = with_lane(&mut h, "app.serial", |l| l.rows().len());
    assert_eq!(rows, 2);
    // folded, the app's group has a strip too
    h.state_mut().layout.set_collapsed(&path(&["Flash pins"]), true);
    settle(&mut h, 60);
    assert!(h.query_by_label("Open group Flash pins").is_some());
}

/// The cursor's value stands beside it in every lane: a level's letter, a bus in hex, a state by its name.
#[test]
fn the_lanes_name_the_state_at_the_cursor() {
    let (mut h, track) = design();
    // cycle 12 of the first word: read
    let t = Tick((20 + 12) * CYCLE + CYCLE / 4);
    h.state_mut().view.set_cursor(Some(t));
    settle(&mut h, 8);
    for (signal, value) in [
        (signal::CLK, "1"),
        (signal::STATE, "READ"),
        (signal::ADDR, "1000"),
        (signal::DATA, "ZZ"),
        (signal::MISO, "X"),
        (signal::SPARE, "U"),
    ] {
        assert_eq!(with_lane(&mut h, &id(track, signal), |l| l.at_cursor(0).to_owned()), value, "signal {signal}");
    }
}

/// The card names the settled level under the pointer, since when, and the signal's other name.
#[test]
fn the_card_names_the_state() {
    let (mut h, track) = design();
    zoom(&mut h, 0.030, 0.005);
    let lane = id(track, signal::CLK);
    let p = at(&h, &lane, 32 * CYCLE + CYCLE / 4);
    h.hover_at(p);
    until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    h.step();
    assert!(h.query_by_label_contains("flash_read.top.clk").is_some());
    assert!(h.query_by_label_contains("also clk_i").is_some());
    assert!(h.query_by_label_contains("since").is_some());
}

/// `]` and `[` go from change to change of the lane under the pointer.
#[test]
fn the_jumps_go_from_change_to_change() {
    let (mut h, track) = design();
    zoom(&mut h, 0.0, 0.2);
    h.state_mut().view.set_cursor(Some(Tick(30 * CYCLE)));
    settle(&mut h, 8);
    let r = rect(&h, &id(track, signal::STATE));
    h.hover_at(pos2(r.right() - 8.0, r.center().y));
    h.step();
    h.step();
    assert!(h.query_by_label_contains("Next change on state").is_some());
    for (key, cycle) in [
        (egui::Key::CloseBracket, 60),
        (egui::Key::CloseBracket, 64),
        (egui::Key::OpenBracket, 60),
    ] {
        h.key_press(key);
        h.step();
        crate::glided(&mut h, |s| &s.view);
        assert_eq!(h.state().view.cursor(), Some(Tick(cycle * CYCLE)), "{key:?}");
    }
}

/// A bank still being written draws up to where it is told, and on as it goes on.
#[test]
fn a_bank_still_written_goes_on() {
    let sample = SampleStore::new(3).expect("sample store");
    let mut live = logic::begin(&sample.store).expect("the design runs");
    live.go_on(500).expect("written");
    let track = live.track;
    let mut h = without_tracks(sample);
    let end = |h: &mut Harness<'_, State>| {
        let lane = id(track, signal::RST_N);
        let width = f64::from(rect(h, &lane).width());
        let along = with_lane(h, &lane, |l| {
            l.pieces().iter().filter(|p| p.look == Look::High).map(|p| p.along1).fold(0.0, f64::max)
        });
        along / width * 2.0
    };
    let to = end(&mut h);
    assert!((to - 0.5).abs() < 0.01, "drawn to {to} s of 0.5 s");
    live.go_on(300).expect("written");
    settle(&mut h, 8);
    let to = end(&mut h);
    assert!((to - 0.8).abs() < 0.01, "drawn to {to} s of 0.8 s");
    live.seal().expect("sealed");
    live.go_on(200).expect("written");
    settle(&mut h, 8);
    live.close().expect("closed");
    settle(&mut h, 8);
    let to = end(&mut h);
    assert!((to - 1.0).abs() < 0.01, "drawn to {to} s of 1 s");
}

/// A bank on a clock without a map to the view's stands in a group of that clock, its time from its own start.
#[test]
fn a_bank_on_a_clock_of_its_own_has_its_own_group() {
    let sample = SampleStore::new(3).expect("sample store");
    let clock = eventfull_samples::clock(DEVICE_CLOCK, exact_units::Magnitude::pow10(9), "dev0").expect("a clock");
    let mut live = logic::begin_on(&sample.store, &clock, "other clock").expect("the design runs");
    live.go_on(1_000).expect("written");
    let track = live.track;
    let mut h = without_tracks(sample);
    let groups = &timeline(&h).lanes().groups;
    assert!(groups.iter().any(|g| !g.main && g.clock == DEVICE_CLOCK && !g.entries.is_empty()), "{groups:?}");
    let lane = id(track, signal::RST_N);
    let width = f64::from(rect(&h, &lane).width());
    let rise = with_lane(&mut h, &lane, |l| l.pieces().iter().find(|p| p.look == Look::High).map(|p| p.along0));
    let rise = rise.expect("the reset ends") / width * 2.0;
    assert!((rise - 0.020).abs() < 0.003, "the reset ends at {rise} s of its own clock");
}

/// Of a bank with more signals than rows may be open, the scopes that fit are open; a click on another opens it in place
/// of them.
#[test]
fn a_large_bank_opens_as_many_scopes_as_fit() {
    let sample = SampleStore::new(3).expect("sample store");
    logic::write_blocks(&sample.store, "large", (40, 50)).expect("written");
    let mut h = without_tracks(sample);
    let open = |h: &Harness<'_, State>| listed(h).iter().filter(|l| l.starts_with("1 ") && !l.ends_with('-')).count();
    let lanes = |h: &Harness<'_, State>| listed(h).iter().filter(|l| !l.contains(' ')).count();
    assert_eq!(listed(&h).iter().filter(|l| l.starts_with("1 ")).count(), 40, "a head for each scope");
    let before = open(&h);
    assert!(lanes(&h) <= 1024 && before >= 15, "{} lanes in {before} scopes", lanes(&h));
    assert!(listed(&h).contains(&"1 block_39 -".to_owned()));
    // the last scope comes into view and opens
    let t = h.state_mut().timeline.as_mut().expect("shown once");
    t.set_lane_scroll(1e9);
    settle(&mut h, 60);
    let row = h.get_by_label("Open group block_39").rect();
    h.drag_at(row.center());
    h.step();
    h.drop_at(row.center());
    settle(&mut h, 60);
    assert!(listed(&h).contains(&"1 block_39".to_owned()), "{:?}", listed(&h));
    assert!(lanes(&h) <= 1024);
    assert!(h.state().layout.collapsed.is_empty(), "the layout says nothing of it");
}

/// Time running down, the lanes are columns with the same levels.
#[test]
fn signals_draw_with_time_running_down() {
    let sample = SampleStore::new(3).expect("sample store");
    let (_, track) = logic::write(&sample.store).expect("the design's run");
    let mut h = shown(sample);
    h.state_mut().layout.arrangement.orientation = Orientation::Vertical;
    settle(&mut h, 60);
    let drawn = (0..13).filter(|s| timeline(&h).view_lane_rect(&id(track, *s)).is_some()).count();
    assert!(drawn > 0, "no column of a signal on screen");
}

/// The channels of a series of bits as signals: two wires as a bus.
#[test]
fn channels_of_a_series_of_bits_are_a_bus() {
    let sample = SampleStore::new(3).expect("sample store");
    let bits: Vec<bool> = (0..200).flat_map(|i| [i >= 100, i >= 50, false]).collect();
    let track = sample.bits_recording("pins", (Tick(0), Ticks(10_000_000)), 3, &bits).expect("recorded");
    let mut h = shown(sample);
    let lane = SignalLane::new("pair").with("pair[1:0]", SignalSource::series(track, [1, 0]), ValueStyle::default());
    h.state_mut().timeline.as_mut().expect("shown once").set_view("app.pair", Some(Box::new(lane)));
    h.state_mut().view.set_cursor(Some(Tick(700_000_000)));
    settle(&mut h, 8);
    // wire 0 is channel 1, high from 0.5 s; wire 1 channel 0, high from 1 s
    assert_eq!(with_lane(&mut h, "app.pair", |l| l.at_cursor(0).to_owned()), "1");
}

/// Time where only a bank has data is not folded, and Fit all fits the bank too; what lies before it folds.
#[test]
fn a_banks_data_is_never_folded_away() {
    let sample = SampleStore::new(3).expect("sample store");
    // the sample's tracks end at 175 s, the design runs from 300 s on
    const FROM: i64 = 300_000;
    let mut live = logic::begin(&sample.store).expect("the design runs");
    live.skip_to(FROM).expect("skipped");
    live.go_on(1_000).expect("written");
    live.close().expect("closed");
    let mut h = without_tracks(sample);
    zoom(&mut h, 170.0, 140.0);
    let axis = h.state().view.axis(Viewport::new(1_000.0).expect("a length")).expect("an axis");
    let folds = axis.folds();
    let inside = |t: i64| folds.iter().any(|f| f.span.start().0 <= t && t < f.span.end().0);
    assert!(inside(200 * 1_000 * CYCLE), "nothing has data there: {folds:?}");
    assert!(!inside((FROM + 500) * CYCLE), "the design has data there: {folds:?}");
    h.key_press(egui::Key::Home);
    h.step();
    crate::glided(&mut h, |s| &s.view);
    let end = h.state().view.window().end().get();
    assert!(end >= 300.99, "fitted to {end} s");
}
