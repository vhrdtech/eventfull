//! The layers list of a lane written in pieces (TL-327): a project's runs are one row with a fold, not a row each.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_samples::references::ChunkedLane;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Layers by project",
        group: "Assembly",
        element: "Layers list",
        order: 973,
        story: Story {
            problem: "A track written in pieces, one run each, as speech recognition writes its words, repeats its \
                      project's row for every run: the list runs past the window and hides the other project.",
            setup: "40 runs of one project, a second each, and 2 runs of another project over parts of them, all on \
                    one lane.",
            try_it: "Click the badge on the lane's head. Two rows, one per project, each with its state and the time \
                     its runs cover. Open a fold: every run with its times. Open alone opens the project.",
            solution: "LaneSources::groups gathers the layers by the project holding their data. A fold under each row \
                       lists its runs, and the list scrolls inside the window.",
        },
        make: || Box::new(LayersListPage::new()),
    }
}

struct LayersListPage {
    lane: Result<ChunkedLane, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl LayersListPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(40.0)).ok()?;
            ViewState::new(clock, w).ok()
        });
        let lane = ChunkedLane::new().map_err(|e| e.to_string());
        Self {
            lane,
            timeline: None,
            view,
            layout: LayoutOwned::new("layers list"),
            global: None,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        ui.label(
            RichText::new("click the badge on the lane's head: a row per project, its runs in the fold")
                .font(g.theme.ui_font())
                .color(g.theme.colors.ink2),
        );
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
    }
}

impl Page for LayersListPage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.controls(ui, g);
        let (Ok(lane), Some(view)) = (&self.lane, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&lane.store), ui.ctx(), view));
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "layers list",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(40_000_000_000)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        self.error = timeline
            .show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider)
            .err()
            .map(|e| e.to_string());
    }
}
