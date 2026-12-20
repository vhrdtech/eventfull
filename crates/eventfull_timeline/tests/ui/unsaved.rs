//! An unsaved run's lane looks unsaved (CORE-188): a hatched band at its head, a tooltip saying what that means, and
//! Save and Discard on a click; a saved run's lane has none.

use egui::{Rect, vec2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_samples::unsaved::UnsavedSample;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{DISCARD_LABEL, Frame, SAVE_LABEL, Timeline, UNSAVED_TIP, UnsavedChosen};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

const WIDTH: f32 = 900.0;
const HIGH: f32 = 300.0;

struct S {
    sample: UnsavedSample,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    chosen: Vec<UnsavedChosen>,
}

impl S {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("a timeline")
    }
}

/// The sample's two runs in a timeline, in `mode`.
fn harness(mode: Mode) -> Harness<'static, S> {
    let sample = UnsavedSample::new().expect("sample");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(0.4)).expect("window");
    let s = S {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("unsaved"),
        chosen: Vec::new(),
    };
    let theme = Theme::of(mode);
    cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            ui.ctx().set_theme(if mode == Mode::Dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            });
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
            let frame = Frame {
                title: "unsaved",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(400_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let r = timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            s.chosen.extend(r.unsaved);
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

/// The unsaved run's lane has the mark inside its head, flush with its near edge, naming its run; the saved run's
/// lane has none.
#[test]
fn only_the_unsaved_runs_lane_is_marked() {
    let mut h = harness(Mode::Light);
    settle(&mut h);
    let s = h.state();
    let t = s.timeline();
    let (scan, rx) = (LaneTrack::of(s.sample.scan), LaneTrack::of(s.sample.rx));
    let head = t.head_rect(scan).expect("the unsaved run's lane");
    let (mark, run) = t.unsaved_mark(scan).expect("the unsaved run's mark");
    assert_eq!(run, s.sample.unsaved, "the mark names its run");
    assert!(head.contains_rect(mark), "the mark inside its head: {mark:?} in {head:?}");
    assert!((mark.left() - head.left()).abs() < 0.5, "the mark flush with its head's near edge");
    assert!(t.head_rect(rx).is_some(), "the saved run's lane drawn");
    assert!(t.unsaved_mark(rx).is_none(), "the saved run's lane unmarked");
    assert!(h.query_by_label(UNSAVED_TIP).is_some(), "the mark tells assistive tools what it means");
}

/// A click on the mark opens Save and Discard; Save asks the host to save the run and changes nothing in the store.
#[test]
fn save_from_the_mark_asks_the_host() {
    let mut h = harness(Mode::Light);
    settle(&mut h);
    h.get_by_label(UNSAVED_TIP).click();
    h.run_steps(2);
    assert!(h.query_by_label(DISCARD_LABEL).is_some(), "Discard offered");
    h.get_by_label(SAVE_LABEL).click();
    h.run_steps(3);
    let s = h.state();
    let run = s.sample.unsaved;
    assert!(
        matches!(s.chosen.as_slice(), [UnsavedChosen::SaveAsked(r)] if *r == run),
        "save asked of the run: {:?}",
        s.chosen
    );
    assert!(s.sample.store.is_unsaved(run), "the run still unsaved: the host saves it");
    assert!(s.timeline().unsaved_mark(LaneTrack::of(s.sample.scan)).is_some(), "the mark kept");
}

/// Discard from the mark asks the host to discard a closed run and changes nothing in the store.
#[test]
fn discard_from_the_mark_asks_the_host() {
    let mut h = harness(Mode::Light);
    settle(&mut h);
    h.get_by_label(UNSAVED_TIP).click();
    h.run_steps(2);
    h.get_by_label(DISCARD_LABEL).click();
    h.run_steps(3);
    let s = h.state();
    let run = s.sample.unsaved;
    assert!(
        matches!(s.chosen.as_slice(), [UnsavedChosen::DiscardAsked(r)] if *r == run),
        "discard asked of the run: {:?}",
        s.chosen
    );
    assert!(s.sample.store.is_unsaved(run), "the run still unsaved: the host discards it");
    assert!(s.timeline().head_rect(LaneTrack::of(s.sample.scan)).is_some(), "its lane kept");
}

/// The host acts on the choice: saved, the mark goes; discarded, the lane goes.
#[test]
fn the_host_acting_on_the_choice_drops_the_mark_or_the_lane() {
    for save in [true, false] {
        let mut h = harness(Mode::Light);
        settle(&mut h);
        h.get_by_label(UNSAVED_TIP).click();
        h.run_steps(2);
        h.get_by_label(if save { SAVE_LABEL } else { DISCARD_LABEL }).click();
        h.run_steps(3);
        let (store, run) = (std::sync::Arc::clone(&h.state().sample.store), h.state().sample.unsaved);
        if save {
            let attached = store.save_run(run).expect("saved");
            assert!(attached.runs.iter().any(|(r, _)| *r == run), "the unsaved run among those saved");
        } else {
            store.discard_run(run).expect("discarded");
        }
        // a discarded run's lane shrinks out before it is gone
        h.run_steps(3 + crate::widget::lane_frames());
        let s = h.state();
        let scan = LaneTrack::of(s.sample.scan);
        if save {
            assert!(s.timeline().unsaved_mark(scan).is_none(), "the mark gone once saved");
        } else {
            assert!(s.timeline().head_rect(scan).is_none(), "its lane gone once discarded");
        }
    }
}

/// Both lanes' heads in both themes: the unsaved run's with its hatched band, the saved run's without.
#[test]
fn unsaved_mark_looks() {
    const CELL: (u32, u32) = (260, 40);
    let mut board = image::RgbaImage::new(2 * CELL.0, 2 * CELL.1);
    for (column, mode) in (0u32..).zip([Mode::Light, Mode::Dark]) {
        let mut h = harness(mode);
        settle(&mut h);
        let s = h.state();
        let heads = [s.sample.scan, s.sample.rx].map(|t| s.timeline().head_rect(LaneTrack::of(t)));
        let frame = h.render().expect("render");
        for (row, head) in (0u32..).zip(heads) {
            let head = head.expect("its head");
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
            let (x, y, w, tall) = (head.min.x as u32, head.min.y as u32, head.width() as u32, head.height() as u32);
            let cut = image::imageops::crop_imm(&frame, x, y, w.min(CELL.0), tall.min(CELL.1)).to_image();
            image::imageops::replace(&mut board, &cut, i64::from(column * CELL.0), i64::from(row * CELL.1));
        }
    }
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(40);
    egui_kittest::image_snapshot_options(&board, "unsaved_mark", &options);
}
