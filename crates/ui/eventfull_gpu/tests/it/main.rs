//! Headless UI tests of the lane bodies drawn by [GpuLanes] with the timeline's texts over them, driven through
//! egui_kittest on a CPU rasteriser (llvmpipe, else lavapipe: `eventfull_headless::gpu_harness`).
//!
//! The bodies are drawn in a wgpu paint callback, so their shapes are not in the AccessKit tree. What the tests
//! observe: the layouts the view model hands the painters, pixels read back from the rendered frame, and image
//! snapshots. After an intended visual change: `just snapshots` and commit the PNG files under `tests/snapshots/`.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod allocs;
mod beams;
mod colours;
mod dropped;
mod events;
mod filter;
mod holes;
mod hover;
mod live;
mod logic;
mod models;
mod overlay;
mod overview;
mod packets;
mod pictures;
mod rows;
mod series;
mod small;
mod state_gaps;
mod steady;
mod two_timelines;
mod viewer;
mod window;
mod xy_film;
mod zero_line;

use std::cell::{Cell, RefCell};

use egui::{Painter, Rect, Ui};
use egui_kittest::HarnessBuilder;
use egui_wgpu::RenderState;
use eventfull_core::TrackId;
use eventfull_gpu::GpuLanes;
use eventfull_store::LaneTrack;
use eventfull_timeline::cut::Cut;
use eventfull_timeline::surface::{Body, Layer, Surface, SurfaceProvider};

use eventfull_timeline::theme::Theme;
use eventfull_view::Orientation;
use eventfull_view::colour::LaneColour;
use eventfull_view::events::EventLane;
use eventfull_view::series::SeriesLane;

#[global_allocator]
static ALLOCATOR: ve_alloc_count::CountingAlloc = ve_alloc_count::CountingAlloc;

thread_local! {
    // The lanes of the harness whose frame runs on this thread: lent by [with_lanes] for the frame, so the boards'
    // painters reach them without each passing them down.
    static LANES: RefCell<Option<GpuLanes>> = const { RefCell::new(None) };
    // What the lanes' own calls cost on this thread: the bodies drawn and their allocations ([allocs]).
    static DRAWN: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// Bodies drawn and allocations of the lanes' calls on this thread since the last call.
pub fn drawn() -> (u64, u64) {
    DRAWN.with(|d| d.replace((0, 0)))
}

/// A harness builder on a CPU rasteriser and the render state the lanes draw through.
pub fn gpu_harness<State>() -> (HarnessBuilder<State>, RenderState) {
    eventfull_headless::gpu_harness()
}

/// `ui` run with lanes of its own lent to [paint_events] and [paint_series] for each frame.
pub fn with_lanes(render_state: RenderState, mut ui: impl FnMut(&mut Ui) + 'static) -> impl FnMut(&mut Ui) + 'static {
    let mut own = None;
    move |u: &mut Ui| lend(&mut own, &render_state, u, &mut ui)
}

/// [with_lanes] for a harness with state.
pub fn with_lanes_state<S>(
    render_state: RenderState,
    mut ui: impl FnMut(&mut Ui, &mut S) + 'static,
) -> impl FnMut(&mut Ui, &mut S) + 'static {
    let mut own = None;
    move |u: &mut Ui, s: &mut S| lend(&mut own, &render_state, u, &mut |u: &mut Ui| ui(u, s))
}

fn lend(own: &mut Option<GpuLanes>, render_state: &RenderState, u: &mut Ui, ui: &mut dyn FnMut(&mut Ui)) {
    let lanes = own
        .take()
        .unwrap_or_else(|| GpuLanes::new(u.ctx(), Some(render_state)).expect("a wgpu render state"));
    LANES.with(|l| *l.borrow_mut() = Some(lanes));
    ui(u);
    *own = LANES.with(|l| l.borrow_mut().take());
}

fn allocations() -> u64 {
    ve_alloc_count::totals().map_or(0, |(n, _)| n)
}

/// Paints `lane` over `body`: its body through the lent lanes, counted, then its texts with `p`.
fn paint(p: &Painter, theme: &Theme, (body, o): (Rect, Orientation), lane: Body<'_>) -> Vec<Cut> {
    paint_coloured(p, theme, (body, o), (lane, None))
}

/// [paint] for a lane in `colour` (TL-161).
pub(crate) fn paint_coloured(
    p: &Painter,
    theme: &Theme,
    (body, o): (Rect, Orientation),
    (lane, colour): (Body<'_>, Option<LaneColour>),
) -> Vec<Cut> {
    let shape = body_shape(p, theme, (body, o), (lane, colour));
    if let Some(shape) = shape {
        p.add(shape);
    }
    match lane {
        Body::Events(lane) => eventfull_timeline::events::paint_texts(p, (body, o), theme, lane, None),
        Body::Series(lane) => {
            eventfull_timeline::series::paint_over(p, body, o, theme, lane);
            Vec::new()
        }
        Body::Logic(lane) => {
            eventfull_timeline::logic::paint_texts(p, (body, o), theme, lane);
            Vec::new()
        }
        Body::Packets(lane) => {
            eventfull_timeline::packets::paint_texts(p, (body, o), theme, (lane, colour, None));
            Vec::new()
        }
        Body::Icons(lane) => {
            let colour = colour.map(|c| eventfull_view::colour::LaneHue { colour: c, axes: true });
            eventfull_timeline::icons::paint(p, (body, o), theme, lane, Layer { colour, ..Layer::default() });
            Vec::new()
        }
        Body::Pictures(lane) => {
            eventfull_timeline::pictures::paint_marks(p, (body, o), theme, lane);
            Vec::new()
        }
        Body::Heatmap(lane) => {
            eventfull_timeline::heatmap::paint(
                p,
                (body, o),
                (theme, theme.colors.heat_map),
                lane,
                (&eventfull_timeline::kept::Kept::default(), LaneTrack::of(eventfull_core::TrackId(0))),
            );
            Vec::new()
        }
    }
}

/// The shape of `lane`'s body over `body` through the lent lanes, counted: none of its texts.
pub(crate) fn body_shape(
    p: &Painter,
    theme: &Theme,
    (body, o): (Rect, Orientation),
    (lane, colour): (Body<'_>, Option<LaneColour>),
) -> Option<egui::Shape> {
    LANES.with(|l| {
        let mut l = l.borrow_mut();
        let lanes = l.as_mut().expect("painted inside with_lanes");
        let surface = Surface {
            track: LaneTrack::of(TrackId(0)),
            rect: body,
            clip: body.intersect(p.clip_rect()),
            orientation: o,
            body: lane,
            layer: Layer {
                colour: colour.map(|c| eventfull_view::colour::LaneHue { colour: c, axes: true }),
                ..Layer::default()
            },
            focus: None,
            highlight: None,
            filter: None,
            kept: &eventfull_timeline::kept::Kept::default(),
        };
        let before = allocations();
        lanes.begin();
        lanes.surface(theme, &surface);
        let shape = lanes.finish();
        let spent = allocations() - before;
        DRAWN.with(|d| d.set((d.get().0 + u64::from(shape.is_some()), d.get().1 + spent)));
        shape
    })
}

/// Paints an event lane over `body`: its glyphs on the GPU, its texts with `p`.
pub fn paint_events(p: &Painter, body: Rect, o: Orientation, theme: &Theme, lane: &EventLane) -> Vec<Cut> {
    paint(p, theme, (body, o), Body::Events(lane))
}

/// Paints a series lane over `body`: its envelopes and traces on the GPU, its texts with `p`.
pub fn paint_series(p: &Painter, body: Rect, o: Orientation, theme: &Theme, lane: &SeriesLane) {
    paint(p, theme, (body, o), Body::Series(lane));
}
