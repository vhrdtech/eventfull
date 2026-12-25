//! A lane head's status light (TL-243): each state its own mark beside the unsaved band, a card naming it, and a
//! derived run being written filling its lane as it computes, the stretch still to compute drawn apart.

use egui::{Pos2, Rect, vec2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::Shows;
use eventfull_samples::status::{COMPUTED_SAMPLES, INPUT_SAMPLES, SAMPLE_PERIOD, Shown, StatusSample};
use eventfull_store::{Aborted, LaneTrack};
use eventfull_time::{AxisAnchor, ClockSpan, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, LaneAction, LaneActionChosen, LaneActions, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::status::{LaneState, StateKind};
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::{cpu_harness, texts_at};

const WIDTH: f32 = 720.0;
const HIGH: f32 = 280.0;
/// What the job of [Shown::Failed] says.
const REASON: &str = "out of memory at 0.3 s";

struct S {
    sample: StatusSample,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    /// A state the host sets on the lane's light before the next frame.
    host: Option<LaneState>,
    /// The host's entry chosen last.
    chosen: Option<LaneActionChosen>,
}

impl S {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("a timeline")
    }

    fn lane(&self) -> LaneTrack {
        LaneTrack::of(self.sample.lane)
    }
}

/// The sample with its lane in state `shown`, in a timeline over its 0.4 s, in `mode`.
fn harness(shown: Shown, mode: Mode) -> Harness<'static, S> {
    let sample = StatusSample::new(shown).expect("sample");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(0.4)).expect("window");
    let host = (shown == Shown::Failed).then(|| LaneState::Failed { reason: REASON.to_owned() });
    let s = S {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("status"),
        host,
        chosen: None,
    };
    let theme = Theme::of(mode);
    cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            eventfull_timeline::theme::install_tooltip_delay(ui.ctx());
            ui.ctx().set_theme(if mode == Mode::Dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            if let Some(state) = s.host.take() {
                timeline.set_lane_status(s.sample.lane, Some(state));
            }
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
            let frame = Frame {
                title: "status",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(400_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let shown = timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            s.chosen = shown.lane_action.or(s.chosen.take());
        },
        s,
    )
}

fn settle(h: &mut Harness<'_, S>) {
    for _ in 0..12 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// The lane's light: where it is and the kind of the state it draws.
fn light(h: &Harness<'_, S>) -> (Rect, StateKind) {
    let s = h.state();
    let (rect, status) = s.timeline().lane_light(s.lane()).expect("the lane's light");
    (rect, status.top().expect("a state").kind())
}

/// The states the lane's light stands for, a line each.
fn tip(h: &Harness<'_, S>) -> String {
    let s = h.state();
    s.timeline().lane_light(s.lane()).expect("the lane's light").1.tip()
}

/// Rests the pointer at `at` past the timeline's tooltip delay.
fn hover(h: &mut Harness<'_, S>, at: Pos2) {
    h.hover_at(at);
    // the harness' frames are 1/60 s
    h.run_steps(35);
}

/// The share of the pixels of `r` drawn as the lane is at 0.35 s, in the stretch still to compute: sampled on a line
/// a quarter down `r`, clear of the stretch's word.
fn drawn_share(h: &mut Harness<'_, S>, r: Rect) -> f64 {
    let img = h.render().expect("render");
    let ppp = h.ctx.pixels_per_point();
    let lane = h.state().timeline().lane_rect(h.state().lane()).expect("the lane");
    let y = ((r.top() + r.height() / 4.0) * ppp) as u32;
    let pending = img.get_pixel(((lane.left() + lane.width() * 0.875) * ppp) as u32, y).0;
    let (x0, x1) = ((r.left() * ppp) as u32, ((r.right() * ppp) as u32).min(img.width()));
    let hits = (x0..x1).filter(|&x| img.get_pixel(x, y).0 == pending).count();
    hits as f64 / f64::from(x1.saturating_sub(x0)).max(1.0)
}

/// Each state has its own mark, beside the unsaved band where there is one, its card saying what it is and why.
#[test]
fn each_state_has_its_light_and_its_snapshot() {
    let cases = [
        (Shown::Live, StateKind::Live, "live: being recorded".to_owned(), ["Live", "Being recorded."]),
        (Shown::Computing, StateKind::Computing, "computing: 24 %".to_owned(), ["Computing", "24 %"]),
        (
            Shown::Stale,
            StateKind::Stale,
            "stale: rx.level was replaced in part since it was computed".to_owned(),
            ["Stale", "rx.level was replaced in part since it was computed"],
        ),
        (
            Shown::Unsaved,
            StateKind::Unsaved,
            "unsaved: kept in RAM, lost on close".to_owned(),
            ["Unsaved", "Kept in RAM, lost on close."],
        ),
        (Shown::Failed, StateKind::Failed, format!("failed: {REASON}"), ["Failed", REASON]),
    ];
    let mut failed = Vec::new();
    for (shown, kind, line, card) in cases {
        let mut h = harness(shown, Mode::Light);
        settle(&mut h);
        let (rect, drawn) = light(&h);
        assert_eq!(drawn, kind, "{shown:?}");
        let s = h.state();
        let head = s.timeline().head_rect(s.lane()).expect("the lane's head");
        assert!(head.contains_rect(rect), "{shown:?}: the light inside its head: {rect:?} in {head:?}");
        if let Some((band, _)) = s.timeline().unsaved_mark(s.lane()) {
            assert!(rect.left() >= band.right(), "{shown:?}: the light beside the unsaved band: {rect:?} {band:?}");
        }
        assert_eq!(tip(&h), line, "{shown:?}: its states in words");
        assert!(h.query_by_label(&line).is_some(), "{shown:?}: named for assistive tools");
        let input = LaneTrack::of(s.sample.input);
        assert!(s.timeline().lane_light(input).is_none(), "{shown:?}: a closed recording has no light");
        hover(&mut h, rect.center());
        let popup = h.state().timeline().thing_popup().expect("the light's card");
        let said = texts_at(&h, popup);
        assert!(card.iter().all(|c| said.iter().any(|t| t == c)), "{shown:?}: {card:?} on its card: {said:?}");
        h.event(egui::Event::PointerGone);
        // past the time a card waits for the pointer to come back
        h.run_steps(12);
        assert_eq!(h.state().timeline().thing_popup(), None, "{shown:?}: gone with the pointer");
        let name = format!("status_{}", kind.word());
        if let Err(e) = h.try_snapshot_options(&name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60)) {
            failed.push(e.to_string());
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A derived run being written fills its lane up to its edge, followed live; the rest is drawn apart, and the light
/// says how far it has come. Writing on moves both.
#[test]
fn a_run_being_computed_fills_its_lane_as_it_goes() {
    let mut h = harness(Shown::Computing, Mode::Light);
    settle(&mut h);
    let lane = h.state().timeline().lane_rect(h.state().lane()).expect("the lane");
    let along = |n: usize| lane.width() * (n as f32 * SAMPLE_PERIOD.0 as f32) / 400_000_000.0;
    let reach = |h: &Harness<'_, S>| {
        let s = h.state();
        let Some(Body::Series(l)) = s.timeline().body(s.sample.lane) else {
            panic!("a series lane")
        };
        l.columns
            .iter()
            .map(|c| c.along)
            .chain(l.points.iter().map(|p| p.along))
            .reduce(f64::max)
            .expect("drawn") as f32
    };
    let first = along(COMPUTED_SAMPLES);
    assert!((reach(&h) - first).abs() < 2.0, "drawn up to the edge: {} against {first}", reach(&h));
    let (done, rest) = (lane.with_max_x(lane.left() + first - 2.0), lane.with_min_x(lane.left() + first + 2.0));
    assert!(drawn_share(&mut h, done) < 0.05, "nothing over the part computed");
    assert!(drawn_share(&mut h, rest) > 0.9, "the stretch still to compute drawn apart");
    let progress = |h: &Harness<'_, S>| {
        let s = h.state();
        let status = s.timeline().lane_light(s.lane()).expect("light").1;
        status.top().and_then(LaneState::progress).expect("the store says how far").percent()
    };
    assert_eq!(progress(&h), 24, "a quarter of the input's ticks, less its last sample's");

    let half = INPUT_SAMPLES / 2;
    let writing = h.state_mut().sample.writing.as_mut().expect("being written");
    writing.push(half - COMPUTED_SAMPLES).expect("push");
    writing.cover_to(Tick(i64::try_from(half - 1).expect("few") * SAMPLE_PERIOD.0));
    settle(&mut h);
    assert_eq!(progress(&h), 49, "the light follows the edge");
    assert_eq!(tip(&h), "computing: 49 %");
    let second = along(half);
    assert!((reach(&h) - second).abs() < 2.0, "drawn up to the new edge: {} against {second}", reach(&h));
    let now_done = lane.with_min_x(lane.left() + first + 2.0).with_max_x(lane.left() + second - 2.0);
    assert!(drawn_share(&mut h, now_done) < 0.05, "the stretch gives way to what was computed");
}

/// A lane computed and current has no light, as a closed recording has none (TL-312).
#[test]
fn a_lane_computed_and_current_has_no_light() {
    let mut h = harness(Shown::Done, Mode::Light);
    settle(&mut h);
    let s = h.state();
    assert!(s.timeline().lane_light(s.lane()).is_none());
    h.snapshot_options("status_done", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// Shows the run being written over the ticks `from..to` alone, its earlier puts taken back.
fn show_over(s: &S, (from, to): (i64, i64)) {
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    let span = TickSpan::new(Tick(from), Tick(to)).expect("a span");
    let (store, lane) = (&s.sample.store, s.sample.lane);
    for layer in store.stack(lane) {
        let Shows::Put(put) = layer.by else { continue };
        store.withdraw(put, &[lane]).expect("withdrawn");
    }
    store.put(s.sample.run, &[lane], Some(ClockSpan { clock, span }), Aborted::Refuse).expect("put");
}

/// A track whose put ends has stopped, though its run is written on: no light. An open put lights it again (TL-370).
#[test]
fn a_track_that_stopped_before_its_run_is_not_live() {
    let mut h = harness(Shown::Live, Mode::Light);
    for _ in 0..2 {
        show_over(h.state(), (0, i64::MAX));
        settle(&mut h);
        assert_eq!(light(&h).1, StateKind::Live, "an open put takes what comes");
        show_over(h.state(), (0, 200_000_000));
        settle(&mut h);
        let s = h.state();
        assert!(s.sample.writing.is_some(), "the run is written on");
        assert!(s.timeline().lane_light(s.lane()).is_none(), "the track stopped");
    }
}

/// A computed run's put may be of a span alone: it still computes (TL-370).
#[test]
fn a_run_computed_over_a_span_still_says_computing() {
    let mut h = harness(Shown::Computing, Mode::Light);
    show_over(h.state(), (0, 200_000_000));
    settle(&mut h);
    assert_eq!(light(&h).1, StateKind::Computing);
}

/// A recording whose device is away waits: its light, the head's word and the info window say so, over an open run and
/// over one that ended, until the host takes it back.
#[test]
fn a_recording_that_waits_for_its_device_says_so() {
    for (shown, before) in [(Shown::Live, Some(StateKind::Live)), (Shown::Done, None)] {
        let mut h = harness(shown, Mode::Light);
        let lane = h.state().sample.lane;
        let wait = LaneState::Waiting { device: "mic0".to_owned(), since: "14:03:12".to_owned() };
        let timeline = |h: &mut Harness<'static, S>, state| {
            h.state_mut().timeline.as_mut().expect("timeline").set_lane_status(lane, state);
            settle(h);
        };
        settle(&mut h);
        timeline(&mut h, Some(wait));
        assert_eq!(light(&h).1, StateKind::Waiting, "{shown:?}");
        assert_eq!(tip(&h).lines().next(), Some("waiting: for mic0 since 14:03:12"), "{shown:?}");
        let rect = light(&h).0;
        hover(&mut h, rect.center());
        let popup = h.state().timeline().thing_popup().expect("the light's card");
        let said = texts_at(&h, popup);
        assert!(["Waiting", "for mic0 since 14:03:12"].iter().all(|c| said.iter().any(|t| t == c)), "{said:?}");
        h.event(egui::Event::PointerGone);
        h.run_steps(12);
        if shown == Shown::Live {
            h.snapshot_options("status_waiting", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
        }

        h.state_mut().timeline.as_mut().expect("timeline").toggle_info(lane);
        for _ in 0..200 {
            if h.state().timeline().overview(lane).is_some() {
                break;
            }
            std::thread::yield_now();
            h.step();
        }
        h.step();
        h.get_by_label("waiting");
        timeline(&mut h, None);
        assert_eq!(
            h.state().timeline().lane_light(lane).and_then(|(_, s)| Some(s.top()?.kind())),
            before,
            "{shown:?}: back"
        );
        assert!(h.query_by_label("waiting").is_none(), "{shown:?}");
    }
}

/// A host's failure replaces the store's done, and clearing it gives the store's state back: no light.
#[test]
fn a_hosts_state_comes_and_goes() {
    let mut h = harness(Shown::Failed, Mode::Light);
    settle(&mut h);
    assert_eq!(light(&h).1, StateKind::Failed);
    let lane = h.state().sample.lane;
    h.state_mut().timeline.as_mut().expect("timeline").set_lane_status(lane, None);
    h.run_steps(2);
    let s = h.state();
    assert!(s.timeline().lane_light(s.lane()).is_none(), "the store's state again");
}

/// TL-338: a stale lane's card says what a click on its light does where the host offers it, and the click computes the
/// lane again; a lane that is not stale offers nothing there.
#[test]
fn a_click_on_a_stale_lanes_light_computes_it_again() {
    const LABEL: &str = "Compute again";
    const WHY: &str = "It is being computed.";
    let offer = |off: Option<&str>| {
        let entry = LaneAction {
            id: "again".to_owned(),
            label: LABEL.to_owned(),
            off: off.map(str::to_owned),
            recompute: true,
            ..LaneAction::default()
        };
        let other = LaneAction {
            id: "other".to_owned(),
            label: "Other".to_owned(),
            ..LaneAction::default()
        };
        let actions: LaneActions = Box::new(move |_| vec![other.clone(), entry.clone()]);
        actions
    };
    // the card over the light, and what a click there chose
    let clicked = |shown, off| {
        let mut h = harness(shown, Mode::Light);
        settle(&mut h);
        h.state_mut().timeline.as_mut().expect("shown").set_lane_actions(Some(offer(off)));
        let at = light(&h).0.center();
        hover(&mut h, at);
        let popup = h.state().timeline().thing_popup().expect("the light's card");
        let said = texts_at(&h, popup);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
        }
        let s = h.state();
        (said, s.chosen.clone().map(|c| (c.track == s.lane(), c.id)))
    };
    let says = |said: &[String], text: &str| said.iter().any(|t| t == text);

    let (said, chosen) = clicked(Shown::Stale, None);
    assert!(says(&said, LABEL) && !says(&said, "Other"), "only what computes it again: {said:?}");
    assert_eq!(chosen, Some((true, "again".to_owned())));

    let (said, chosen) = clicked(Shown::Stale, Some(WHY));
    assert!(says(&said, WHY) && !says(&said, LABEL), "why it cannot: {said:?}");
    assert_eq!(chosen, None, "off: does nothing");

    let (said, chosen) = clicked(Shown::Unsaved, None);
    assert!(!says(&said, LABEL), "nothing changed: nothing to compute again: {said:?}");
    assert_eq!(chosen, None);
}
