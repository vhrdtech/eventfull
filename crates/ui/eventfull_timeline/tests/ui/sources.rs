//! A lane head's source badge and its layers opener (TL-204), over the sample project with references: an own rerun
//! hiding a referenced layer, a missing project's layer, a project's layer put over a span.

use egui::{PointerButton, Rect, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::{ProjectId, RunId, TrackId};
use eventfull_samples::references::Referenced;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{
    BADGE_LABEL, Frame, OPEN_ALONE_LABEL, OpenedProject, PEEK_EXTRA_LABEL, PEEK_INSTEAD_LABEL, PEEK_TOP_LABEL, Timeline,
};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::sources::{NameHook, RunNameHook};
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

/// The window's widths: the widest lane heads, and the narrowest.
const WIDE: f32 = 1200.0;
const NARROW: f32 = 560.0;
const HIGH: f32 = 420.0;

struct S {
    sample: SampleStore,
    projects: Referenced,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    opened: Vec<OpenedProject>,
}

impl S {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("a timeline")
    }
}

/// The host's names: the bench and the first rig; the lost project keeps its recorded file's.
fn names(p: Referenced) -> NameHook {
    let roles: [(ProjectId, &str); 2] = [(p.bench, "bench"), (p.rig, "rig-a")];
    Box::new(move |id| roles.iter().find(|(r, _)| *r == id).map(|(_, n)| (*n).to_owned()))
}

fn harness(width: f32, mode: Mode) -> Harness<'static, S> {
    let (sample, projects) = SampleStore::with_references(3).expect("sample");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("window");
    let s = S {
        sample,
        projects,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("sources"),
        opened: Vec::new(),
    };
    let theme = Theme::of(mode);
    cpu_harness().with_size(vec2(width, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            ui.ctx().set_theme(if mode == Mode::Dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
            let timeline = s.timeline.get_or_insert_with(|| {
                let mut t = Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view);
                t.set_project_names(Some(names(s.projects)));
                t
            });
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(width, HIGH));
            let frame = Frame {
                title: "sources",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(2_000_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let r = timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            s.opened.extend(r.opened);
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

/// Each lane's badge lies in its head, covers neither its gear nor its i button, and reads one of its forms or its
/// icon alone: at the widest heads and at the narrowest.
#[test]
fn every_lane_shows_its_sources_in_its_head() {
    for (width, wide) in [(WIDE, true), (NARROW, false)] {
        let mut h = harness(width, Mode::Light);
        settle(&mut h);
        let s = h.state();
        let t = s.timeline();
        for track in s.sample.tracks {
            let at = format!("{width} {track:?}");
            let (badge, text) = t.source_badge(track).expect("a badge on every lane of the sample");
            let head = t.head_rect(track).expect("its head");
            assert!(head.contains_rect(badge), "{at}: the badge {badge:?} inside the head {head:?}");
            for button in t.gear(track).into_iter().chain(t.info_button(track)) {
                assert!(!badge.intersects(button), "{at}: the badge {badge:?} over a button {button:?}");
            }
            let forms = &t.lane_sources(track).and_then(|l| l.badge.as_ref()).expect("its badge").forms;
            assert!(text.is_empty() || forms.iter().any(|f| f == text), "{at}: {text:?} not among {forms:?}");
            if wide {
                assert!(!text.is_empty(), "{at}: the wide head names its sources");
            }
        }
    }
}

/// The wide head of the frames lane names the bench and its hidden layer in full; its tooltip and its name for
/// assistive tools give the full text.
#[test]
fn the_wide_head_names_the_project_and_the_hidden_layer() {
    let mut h = harness(WIDE, Mode::Light);
    settle(&mut h);
    let frames = h.state().sample.tracks[0];
    assert_eq!(h.state().timeline().source_badge(frames).map(|(_, t)| t), Some("bench · 1 hidden"));
    assert!(h.query_by_label(&format!("{BADGE_LABEL}: bench · 1 hidden")).is_some());
}

/// A click on the errors lane's badge lists its layers top first: the missing project's, its button disabled with
/// where it was looked for beside it, then the bench's, which opens alone, read only.
#[test]
fn the_opener_lists_layers_and_opens_a_project_alone() {
    let mut h = harness(WIDE, Mode::Light);
    settle(&mut h);
    let errors = h.state().sample.tracks[1];
    let bench = h.state().projects.bench;
    open_badge(&mut h, errors);
    assert!(h.query_by_label("Layers of can0.errors").is_some(), "the opener is open");
    let buttons: Vec<bool> = h.query_all_by_label(OPEN_ALONE_LABEL).map(|n| n.accesskit_node().is_disabled()).collect();
    assert_eq!(buttons, [true, false], "the missing project's off, the bench's on");
    assert!(h.query_by_label_contains("not found; looked at").is_some(), "the reason beside the disabled button");
    let open = h
        .query_all_by_label(OPEN_ALONE_LABEL)
        .find(|n| !n.accesskit_node().is_disabled())
        .expect("an enabled button");
    open.click();
    h.run_steps(2);
    let opened = h.state().opened.first().expect("a project opened");
    assert_eq!((opened.project, opened.name.as_str()), (bench, "bench"));
    assert_eq!(opened.store.project().id(), bench, "the bench itself");
    assert!(opened.store.is_read_only(), "read only");
}

/// Every project referenced is listed folded under the layers, the missing one among them.
#[test]
fn the_opener_folds_every_project_referenced() {
    let mut h = harness(WIDE, Mode::Light);
    settle(&mut h);
    let phase = h.state().sample.tracks[2];
    open_badge(&mut h, phase);
    let fold = h.get_by_label("Every project referenced (3)");
    fold.click();
    h.run_steps(3);
    assert!(h.query_by_label("rig-b").is_some(), "the lost project listed by its recorded file");
}

/// The badge of `track` clicked.
fn open_badge(h: &mut Harness<'_, S>, track: TrackId) {
    let (badge, _) = h.state().timeline().source_badge(track).expect("a badge");
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(badge.center()));
    h.event(press(badge.center(), true));
    h.step();
    h.event(press(badge.center(), false));
    h.run_steps(3);
}

/// The lanes' heads at the widest and the narrowest head, in both themes; the opener of the errors lane.
#[test]
fn lane_badges_look() {
    const CELL: (u32, u32) = (240, 200);
    let mut board = image::RgbaImage::new(2 * CELL.0, 2 * CELL.1);
    for (row, mode) in (0u32..).zip([Mode::Light, Mode::Dark]) {
        for (column, width) in (0u32..).zip([WIDE, NARROW]) {
            let mut h = harness(width, mode);
            settle(&mut h);
            let tracks = h.state().sample.tracks;
            let t = h.state().timeline();
            let r = tracks.iter().filter_map(|k| t.head_rect(*k)).reduce(|a, b| a.union(b)).expect("heads on screen");
            let frame = h.render().expect("render");
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
            let (x, y, w, tall) = (r.min.x as u32, r.min.y as u32, r.width() as u32, r.height() as u32);
            let cut = image::imageops::crop_imm(&frame, x, y, w.min(CELL.0), tall.min(CELL.1)).to_image();
            image::imageops::replace(&mut board, &cut, i64::from(column * CELL.0), i64::from(row * CELL.1));
        }
    }
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(40);
    egui_kittest::image_snapshot_options(&board, "layer_badges", &options);
    let mut h = harness(WIDE, Mode::Light);
    settle(&mut h);
    let errors = h.state().sample.tracks[1];
    open_badge(&mut h, errors);
    h.snapshot_options("layer_opener", &options);
}

/// A lane kept over the sample project's own rerun of `can0.frames` (TRK-23): no referenced project involved.
struct Rerun {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
}

impl Rerun {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("a timeline")
    }
}

/// A frames lane with its first run's layer hidden by a rerun of the same project (TRK-23); the frames track and
/// the hidden run's id.
fn rerun_harness() -> (Harness<'static, Rerun>, TrackId, RunId) {
    let sample = SampleStore::new(9).expect("sample");
    let frames = sample.tracks[0];
    let starts = eventfull_datagen::bursty(eventfull_samples::store::FRAMES, 9).starts;
    // the first burst alone, well inside the 2 s view window: an unranged put hides the first run entirely (TRK-23)
    sample.rerun_frames(&starts[..20], None).expect("a rerun");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("window");
    let r = Rerun {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("peek"),
    };
    let mut h = cpu_harness().with_size(vec2(WIDE, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut Rerun| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            ui.ctx().set_theme(egui::Theme::Light);
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDE, HIGH));
            let frame = Frame {
                title: "peek",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(2_000_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let _ = timeline
                .show(ui, rect, &Theme::of(Mode::Light), &mut s.view, &mut s.layout, &frame, None)
                .expect("a frame");
        },
        r,
    );
    settle_rerun(&mut h);
    let run = h
        .state()
        .timeline()
        .lane_sources(frames)
        .and_then(|l| l.rows.iter().find(|r| r.hidden_by.is_some()))
        .expect("the first run hidden by the rerun")
        .run;
    (h, frames, run)
}

fn settle_rerun(h: &mut Harness<'_, Rerun>) {
    for _ in 0..12 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// The badge of `track` clicked, over the [Rerun] harness.
fn open_badge_of(h: &mut Harness<'_, Rerun>, track: TrackId) {
    let (badge, _) = h.state().timeline().source_badge(track).expect("a badge");
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(badge.center()));
    h.event(press(badge.center(), true));
    h.step();
    h.event(press(badge.center(), false));
    h.run_steps(3);
}

/// The badge of `track` clicked and the fold of its project's two runs opened (TL-327).
fn open_runs_of(h: &mut Harness<'_, Rerun>, track: TrackId) {
    open_badge_of(h, track);
    h.get_by_label("2 runs of this project").click();
    for _ in 0..60 {
        h.step();
        // the fold's rows are placed once it is open whole
        if h.query_by_label(PEEK_INSTEAD_LABEL).is_some() {
            h.run_steps(20);
            return;
        }
    }
    panic!("the fold did not open");
}

/// A hidden layer of an own rerun, shown instead of the lane's top layer from the opener, then dropped back to it
/// (TRK-23). The popup stays open across the clicks, so its buttons are read live each time.
#[test]
fn a_hidden_layer_shows_instead_of_the_top_one() {
    let (mut h, frames, _run) = rerun_harness();
    let top_marks = {
        let Some(Body::Events(top)) = h.state().timeline().body(frames) else {
            panic!("the top layer laid out");
        };
        top.marks.len()
    };
    assert!(top_marks > 0, "the merged layer draws its items");
    open_runs_of(&mut h, frames);
    assert!(h.query_by_label(PEEK_TOP_LABEL).is_none(), "no layer peeked yet");
    h.get_by_label(PEEK_INSTEAD_LABEL).click();
    h.run_steps(3);
    let t = h.state().timeline();
    assert!(t.lane_error(frames).is_none(), "the hidden run read in place");
    let Some(Body::Events(lane)) = t.body(frames) else {
        panic!("the lane laid out with the hidden run instead");
    };
    assert!(!lane.marks.is_empty(), "the hidden run's own items draw");
    assert!(h.query_by_label(PEEK_TOP_LABEL).is_some(), "back to top offered while a layer is peeked");
    assert!(h.get_by_label(PEEK_INSTEAD_LABEL).accesskit_node().is_disabled(), "already shown this way");
    assert!(!h.get_by_label(PEEK_EXTRA_LABEL).accesskit_node().is_disabled(), "the other mode still free");
    h.get_by_label(PEEK_TOP_LABEL).click();
    h.run_steps(3);
    let t = h.state().timeline();
    assert!(t.lane_error(frames).is_none());
    let Some(Body::Events(back)) = t.body(frames) else {
        panic!("the lane laid out again");
    };
    assert_eq!(back.marks.len(), top_marks, "the lane is back to its merged top layer");
    assert!(h.query_by_label(PEEK_TOP_LABEL).is_none(), "nothing peeked any more");
}

/// A hidden layer of an own rerun, shown as a lane of its own under its track, beside its top layer, from the
/// opener (TRK-23).
#[test]
fn a_hidden_layer_shows_as_a_lane_of_its_own() {
    let (mut h, frames, run) = rerun_harness();
    let pinned = LaneTrack::of(frames).pinned(run);
    assert!(h.state().timeline().body(pinned).is_none(), "no extra lane yet");
    open_runs_of(&mut h, frames);
    h.get_by_label(PEEK_EXTRA_LABEL).click();
    h.run_steps(5);
    let t = h.state().timeline();
    let Some(Body::Events(top)) = t.body(frames) else {
        panic!("the host's lane still laid out: {:?}", t.lane_error(frames));
    };
    assert!(!top.marks.is_empty(), "the host's own lane keeps drawing its merged top layer");
    let Some(Body::Events(peeked)) = t.body(pinned) else {
        panic!("the hidden run laid out as a lane of its own: {:?}", t.lane_error(pinned))
    };
    assert!(!peeked.marks.is_empty(), "the extra lane draws the hidden run's own items");
    assert!(h.get_by_label(PEEK_EXTRA_LABEL).accesskit_node().is_disabled(), "already shown this way");
    h.get_by_label(PEEK_TOP_LABEL).click();
    h.run_steps(5);
    let t = h.state().timeline();
    assert!(t.body(pinned).is_none(), "the extra lane is gone once dropped");
}

/// Runs the host names (TL-241): the rerun's lane names both runs in its badge, and its opener names each row by its
/// run, the hidden one by the run that hides it.
#[test]
fn a_lane_of_runs_the_host_names_names_them() {
    let (mut h, frames, under) = rerun_harness();
    let top = h.state().timeline().lane_sources(frames).and_then(|l| l.rows.first()).expect("the rerun's row").run;
    let named: [(RunId, &str); 2] = [(top, "take-2.wav"), (under, "take-1.wav")];
    let hook: RunNameHook = Box::new(move |run| named.iter().find(|(r, _)| *r == run).map(|(_, n)| (*n).to_owned()));
    h.state_mut().timeline.as_mut().expect("a timeline").set_run_names(Some(hook));
    settle_rerun(&mut h);
    let badge = h.state().timeline().lane_sources(frames).and_then(|l| l.badge.clone()).expect("a badge");
    assert_eq!(badge.forms.first().map(String::as_str), Some("take-2.wav, take-1.wav · 1 hidden"));
    open_runs_of(&mut h, frames);
    assert!(h.query_by_label("take-1.wav").is_some(), "the hidden run's row named by its run");
    assert!(h.query_by_label("hidden by take-2.wav").is_some(), "hidden by the run that hides it");
}

/// A right click opens the lane's menu everywhere on its head (TL-245), the source badge included: the badge is an
/// interactive widget of its own over the head's, which otherwise swallowed the head's hover with it (TL-241).
#[test]
fn a_right_click_opens_the_menu_over_the_badge_the_name_and_an_empty_spot() {
    let mut h = harness(WIDE, Mode::Light);
    settle(&mut h);
    let frames = h.state().sample.tracks[0];
    let t = h.state().timeline();
    let (badge, _) = t.source_badge(frames).expect("a badge");
    let name = t.name_rect(frames).expect("its name");
    let head = t.head_rect(frames).expect("its head");
    let empty = egui::pos2(head.left() + 4.0, head.bottom() - 4.0);
    for (at, what) in [(badge.center(), "the badge"), (name.center(), "the name"), (empty, "an empty spot")] {
        right_click(&mut h, at);
        assert!(h.query_by_label("Placed at").is_some(), "the menu opens at {what}");
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
    }
}

/// A right click (the secondary button) at `at`, pressed and released.
fn right_click(h: &mut Harness<'_, S>, at: egui::Pos2) {
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    h.event(press(at, false));
    h.run_steps(3);
}
