//! A grid track being written, followed live (CORE-178): its heat-map lane draws each batch the producer seals, without
//! a reopen, the way a recording's lane grows.

use egui::{Rect, vec2};
use egui_kittest::Harness;
use eventfull_samples::status::GrowingGrid;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

const WIDTH: f32 = 720.0;
const HIGH: f32 = 280.0;

struct S {
    grid: GrowingGrid,
    /// The store the timeline shows: the grid's own, or one reading its file as another process would.
    shown: std::sync::Arc<eventfull_store::Store>,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
}

/// A timeline over the grid's 0.4 s.
fn harness(grid: GrowingGrid, apart: bool) -> Harness<'static, S> {
    let shown = if apart {
        let options = eventfull_store::StoreOptions::deterministic();
        std::sync::Arc::new(eventfull_store::Store::open_read(&grid.path(), options, eventfull_store::Follow::OnRefresh).expect("read"))
    } else {
        std::sync::Arc::clone(&grid.store)
    };
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(0.4)).expect("window");
    let s = S {
        grid,
        shown,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("grid"),
    };
    let theme = Theme::of(Mode::Light);
    cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.shown), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
            let frame = Frame {
                title: "grid",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(400_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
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

/// The heat-map lane's columns with a level in any row: how far along it is drawn.
fn drawn(h: &Harness<'_, S>) -> usize {
    let s = h.state();
    let t = s.timeline.as_ref().expect("timeline");
    let Some(Body::Heatmap(l)) = t.body(s.grid.track) else {
        panic!("a heat-map lane")
    };
    (0..l.columns)
        .filter(|c| (0..l.rows).any(|r| l.levels.get(r * l.columns + c).is_some_and(|v| !v.is_nan())))
        .count()
}

/// Each batch sealed draws further along the lane, frame after frame, to the input's end.
#[test]
fn a_growing_grid_draws_each_batch_as_it_is_sealed() {
    grows(false);
}

/// So too in a store reading the writer's file, as another process would.
#[test]
#[ignore = "CORE-132: a store open to read follows no series track of a run being written, a grid's neither"]
fn a_growing_grid_draws_each_batch_in_a_store_reading_its_file() {
    grows(true);
}

/// Grows the grid a batch at a time to its input's end, the timeline over the grid's store or, `apart`, over one
/// reading its file; checks that each batch draws further.
fn grows(apart: bool) {
    let mut h = harness(GrowingGrid::new().expect("sample"), apart);
    settle(&mut h);
    let mut seen = vec![drawn(&h)];
    assert!(seen[0] > 0, "the first batch drawn, apart {apart}");
    loop {
        let more = h.state_mut().grid.grow().expect("a batch");
        if apart {
            h.state().shown.refresh().expect("read on");
        }
        settle(&mut h);
        seen.push(drawn(&h));
        if !more {
            break;
        }
    }
    assert!(seen.len() >= 4, "several batches, apart {apart}: {seen:?}");
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "drawn further at each batch, apart {apart}: {seen:?}");
}
