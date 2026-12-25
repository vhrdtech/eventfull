//! The shape selection pages (TL-207): a rectangle over two lanes, a lasso and a free stroke, each drawn over the CAN
//! run's lanes and selecting the items whose marks it covers.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::shape::{Band, SelectTool, Shape, ShapeKind, ShapePath};
use eventfull_view::{LayoutOwned, Orientation, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

const PROBLEM: &str = "A burst of CRC errors lines up with a run of long frames on the next lane, and only those items matter. A \
                       time range takes every item of every lane in it; picking items one by one misses some and takes long.";
const SOLUTION: &str = "Every tool draws one model: a shape in time along and lane fractions across, or values on a series \
                        lane. The widget selects the items whose marks the outline covers and keeps the range for hosts \
                        that know no shapes. A comment on the selection keeps the outline, shown when its thread opens.";
const TRY_IT: &str = "Pick a tool on the readout bar's strip or with Alt+1 to Alt+4, then drag over the lanes. Right-click the \
                      selection for its menu: comment, play, zoom, copy its times, clear. Escape, a click on an empty \
                      place or the chip's cross clears it.";

inventory::submit! {
    PageEntry {
        name: "A rectangle over two lanes",
        group: "Assembly",
        element: "Shape selection",
        order: 968,
        story: Story {
            problem: PROBLEM,
            setup: "The CAN run's errors, frames and motor phase, a rectangle drawn from the errors lane's lower half \
                    into the frames lane's upper part: the items under it selected on both.",
            try_it: TRY_IT,
            solution: SOLUTION,
        },
        make: || Box::new(ShapesPage::new(SelectTool::Rect)),
    }
}

inventory::submit! {
    PageEntry {
        name: "A lasso",
        group: "Assembly",
        element: "Shape selection",
        order: 969,
        story: Story {
            problem: PROBLEM,
            setup: "The CAN run's lanes, a lasso drawn round frames on the frames lane and on into the motor phase: \
                    the frames inside it selected, its part on the phase kept as a range of values.",
            try_it: TRY_IT,
            solution: SOLUTION,
        },
        make: || Box::new(ShapesPage::new(SelectTool::Lasso)),
    }
}

inventory::submit! {
    PageEntry {
        name: "A free stroke",
        group: "Assembly",
        element: "Shape selection",
        order: 970,
        story: Story {
            problem: PROBLEM,
            setup: "The CAN run's lanes, a free stroke zigzagging over the errors and the frames: the items it crosses \
                    selected.",
            try_it: TRY_IT,
            solution: SOLUTION,
        },
        make: || Box::new(ShapesPage::new(SelectTool::Stroke)),
    }
}

/// The seed of the sample store.
const SEED: u64 = 23;
/// The run, ns.
const RUN: Ticks = Ticks(2_000_000_000);
/// The points across each lane in the plane the page's shapes are drawn in: lanes take their part by fractions.
const LANE: f64 = 100.0;

/// The shape `tool` draws over `errors`, `frames` and `phase`, stacked in that order.
fn drawn(tool: SelectTool, [frames, errors, phase]: [TrackId; 3]) -> Option<Shape> {
    let kind = tool.kind()?;
    let ms = |m: i64| Tick(m * 1_000_000);
    let lanes = [errors, frames, phase];
    let bands = lanes
        .iter()
        .zip(0_u32..)
        .map(|(&track, k)| Band { track, across: (f64::from(k) * LANE, f64::from(k + 1) * LANE) });
    let points: &[(i64, f64)] = match kind {
        ShapeKind::Rect => &[(560, 45.0), (940, 175.0)],
        ShapeKind::Lasso => &[
            (1080, 120.0),
            (1300, 108.0),
            (1480, 150.0),
            (1420, 245.0),
            (1200, 270.0),
            (1100, 210.0),
        ],
        ShapeKind::Stroke => &[(180, 30.0), (250, 160.0), (320, 40.0), (390, 170.0), (460, 50.0), (530, 180.0)],
    };
    let (first, rest) = points.split_first()?;
    let mut path = ShapePath::new(kind, ms(first.0), first.1);
    for &(t, across) in rest {
        path.to(ms(t), across);
    }
    path.shape(bands)
}

struct ShapesPage {
    tool: SelectTool,
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// Whether the page's shape went to the widget.
    drawn: bool,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<Orientation>,
    error: Option<String>,
}

impl ShapesPage {
    fn new(tool: SelectTool) -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).ok()?;
            ViewState::new(clock, w).ok()
        });
        Self {
            tool,
            sample: SampleStore::new(SEED).map_err(|e| e.to_string()),
            timeline: None,
            view,
            layout: LayoutOwned::new("shapes"),
            drawn: false,
            global: None,
            error: None,
        }
    }
}

impl Page for ShapesPage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref()) && self.view.as_ref().is_some_and(|v| v.selection().shape().is_some())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        let hint = "Alt+1 to Alt+4: the tool · drag over the lanes: draw · right-click the selection: its menu · Escape: clear";
        ui.label(RichText::new(hint).font(g.theme.ui_font()).color(g.theme.colors.ink2));
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| {
            let mut t = Timeline::new(Arc::clone(&sample.store), ui.ctx(), view);
            t.set_select_tool(self.tool);
            t
        });
        if !self.drawn && timeline.settled() {
            if let Some(shape) = drawn(self.tool, sample.tracks) {
                timeline.select_shape(shape);
            }
            self.drawn = true;
            ui.ctx().request_repaint();
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "shapes",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        if let Err(e) = timeline.show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider) {
            self.error = Some(e.to_string());
        }
    }
}
