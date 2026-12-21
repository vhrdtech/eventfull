//! The jumps page (TL-297): a lane of every kind over one store, for the steps along a lane from item to item.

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
        name: "Jumps on every lane kind",
        group: "Assembly",
        element: "Jumps",
        order: 963,
        story: Story {
            problem: "A person walks a track item by item: each frame, each change of a state, where a span begins and \
                      ends, where a sound comes back after a gap. Lanes of different kinds, and lanes counting another \
                      clock, have to step alike.",
            setup: "One lane of each kind: events (can0), a state (machine.mode), spans (job.steps, one within another), \
                    series (motor.phase, and tank.level with a gap from 0.6 s to 1.2 s), a heat map (mic0's \
                    spectrogram), a camera's frames and sound on a clock mapped to this one (cam0), and dev0 on a clock \
                    of its own.",
            try_it: "Point at a lane and press ] and [, or the chevrons near its ends: the cursor goes to the next and \
                     the previous item. Click somewhere first to start from there. Zoom in on motor.phase until its \
                     samples show as dots, and step again.",
            solution: "A step counts from the cursor, or from the view's middle while the cursor is out of view, and the \
                       view moves only when the item lies outside it. Events and states stop at each start, spans at \
                       starts and ends, series and heat maps at each sample or column once they are 6 points apart, at \
                       round times on a sample before that, and always at the edges of a gap.",
        },
        make: || Box::new(JumpsPage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 17;
/// The window shown first, its start and span in seconds.
const WINDOW: (FloatSecs, FloatSecs) = (FloatSecs::of(0.0), FloatSecs::of(1.0));

struct JumpsPage {
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl JumpsPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW.0, WINDOW.1).ok()?;
            ViewState::new(clock, w).ok()
        });
        Self {
            sample: SampleStore::with_every_kind(SEED).map_err(|e| e.to_string()),
            timeline: None,
            view,
            layout: LayoutOwned::new("jumps"),
            global: None,
            error: None,
        }
    }
}

impl Page for JumpsPage {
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
            RichText::new("point at a lane: ] steps to its next item, [ to the previous one")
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
            title: "every lane kind",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(2_000_000_000)),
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
