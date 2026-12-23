//! The layers list of a lane written in pieces (TL-327): a project's runs are one row with a fold, the project opens
//! alone from it, and the list stays inside the window.

use egui::{PointerButton, Rect, vec2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_samples::references::ChunkedLane;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, OPEN_ALONE_LABEL, OpenedProject, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

const WIDE: f32 = 1200.0;
const HIGH: f32 = 420.0;
/// Frames waited for a state before a test fails.
const FRAMES_MAX: usize = 60;
/// The folds' titles, by project file.
const MODEL_FOLD: &str = "40 runs of speech-model";
const PERSON_FOLD: &str = "2 runs of corrections";

struct S {
    lane: ChunkedLane,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    opened: Vec<OpenedProject>,
}

fn harness() -> Harness<'static, S> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(40.0)).expect("window");
    let s = S {
        lane: ChunkedLane::new().expect("sample"),
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("layers"),
        opened: Vec::new(),
    };
    cpu_harness().with_size(vec2(WIDE, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            ui.ctx().set_theme(egui::Theme::Light);
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.lane.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDE, HIGH));
            let frame = Frame {
                title: "layers",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(40_000_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let r = timeline
                .show(ui, rect, &Theme::of(Mode::Light), &mut s.view, &mut s.layout, &frame, None)
                .expect("a frame");
            s.opened.extend(r.opened);
        },
        s,
    )
}

/// Steps until `ready`, then once more, so what it drew stands where it is drawn next.
fn until(h: &mut Harness<'_, S>, what: &str, ready: impl Fn(&mut Harness<'_, S>) -> bool) {
    for _ in 0..FRAMES_MAX {
        h.step();
        if ready(h) {
            h.step();
            return;
        }
    }
    panic!("not reached: {what}");
}

/// The harness with the lane's layers list open.
fn opened() -> Harness<'static, S> {
    let mut h = harness();
    until(&mut h, "the lane read", |h| h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()));
    let s = h.state();
    let timeline = s.timeline.as_ref().expect("a timeline");
    let at = timeline.source_badge(s.lane.words).expect("a badge").0.center();
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(at));
    h.event(press(true));
    h.step();
    h.event(press(false));
    until(&mut h, "the list open", |h| h.query_by_label("Layers of speech.words").is_some());
    h
}

/// How many runs the list shows by name.
fn runs_listed(h: &Harness<'_, S>) -> usize {
    h.query_all_by_label_contains("run ").count()
}

/// 42 layers of two projects are two rows, the one on top first, each with the time its runs cover; no run is listed
/// until its fold opens.
#[test]
fn a_projects_runs_are_one_row() {
    let h = opened();
    assert_eq!(h.query_all_by_label(OPEN_ALONE_LABEL).count(), 2, "a row per project");
    let top = |label: &str| h.get_by_label(label).rect().top();
    assert!(top(PERSON_FOLD) < top(MODEL_FOLD), "the corrections lie on top");
    assert!(h.query_by_label_contains("over 40").is_some(), "the model's runs join into one stretch");
    assert!(h.query_by_label_contains("in 2 stretches").is_some(), "the corrections' two do not");
    assert_eq!(runs_listed(&h), 0, "the folds are closed");
}

/// An opened fold lists every run with its times, and the list stays inside the window.
#[test]
fn an_open_fold_lists_every_run_inside_the_window() {
    let mut h = opened();
    h.get_by_label(MODEL_FOLD).click();
    until(&mut h, "every run listed", |h| runs_listed(h) == 40);
    // the fold opens over a few frames, the list growing with it
    h.run_steps(FRAMES_MAX);
    assert!(h.query_by_label("0:00:39.000 – 0:00:40.000").is_some(), "the topmost run's times");
    let title = h.get_by_label("Layers of speech.words").rect();
    assert!(title.top() >= 0.0 && title.bottom() <= HIGH, "the list's title in the window: {title:?}");
    h.snapshot_options("layers_by_project", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
}

/// Open alone on the row of 40 runs opens their project, once.
#[test]
fn a_projects_row_opens_it_alone() {
    let mut h = opened();
    let model_fold = h.get_by_label(MODEL_FOLD).rect().top();
    let button = h
        .query_all_by_label(OPEN_ALONE_LABEL)
        .filter(|b| b.rect().top() < model_fold)
        .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .expect("the model's button, over its fold");
    button.click();
    until(&mut h, "a project opened", |h| !h.state().opened.is_empty());
    let s = h.state();
    let opened: Vec<_> = s.opened.iter().map(|o| (o.project, o.name.as_str())).collect();
    assert_eq!(opened, [(s.lane.model, "speech-model")]);
}
