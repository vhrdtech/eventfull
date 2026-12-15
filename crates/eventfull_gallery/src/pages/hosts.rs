//! The two hosts page (CORE-28): one job traced on two PCs, each run counting its own clock, drawn on one axis
//! through each clock's map to the reference.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Two hosts' clocks",
        group: "Assembly",
        element: "Clock maps",
        order: 965,
        story: Story {
            problem: "A job runs on two PCs, each tracer counting its own clock: one is off by an offset, the other \
                      drifts. Each run on an axis of its own hides which step waited on which.",
            setup: "A store of CAN frames and a motor's phase on the reference clock, standing for UTC, and two runs \
                    of one job's steps: pc-a's clock offset from the reference, pc-b's 50 ppm slow, each run carrying \
                    its map to the reference.",
            try_it: "Zoom into the gap between pc-a's first step and pc-b's: both lie in the reference's group, each \
                     where its map puts it.",
            solution: "The widget finds each run's route to the view's clock in the store's clock graph and lays its \
                       event lanes out through it, piece by piece of the map; an item in a gap of the map is not drawn.",
        },
        make: || Box::new(HostsPage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 17;
/// The window shown first, its start and span in seconds.
const WINDOW: (FloatSecs, FloatSecs) = (FloatSecs::of(0.0), FloatSecs::of(1.4));

struct HostsPage {
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl HostsPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW.0, WINDOW.1).ok()?;
            ViewState::new(clock, w).ok()
        });
        Self {
            sample: SampleStore::with_hosts(SEED).map_err(|e| e.to_string()),
            timeline: None,
            view,
            layout: LayoutOwned::new("two hosts"),
            global: None,
            error: None,
        }
    }
}

impl Page for HostsPage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        ui.label(
            RichText::new("pc-a and pc-b on their own clocks, each mapped to the reference")
                .font(g.theme.ui_font())
                .color(g.theme.colors.ink2),
        );
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view));
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "two hosts",
            clock_name: "reference · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(1_400_000_000)),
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
