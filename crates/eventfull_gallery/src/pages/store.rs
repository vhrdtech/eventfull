//! The store page (TL-92): the timeline widget over a store of sample runs, lanes from its track catalogue, laid out
//! on the widget's worker. A switch starts a run being written that grows every frame. Lane bodies are drawn by a
//! surface provider the gallery does not install yet, so lanes show their texts over their backgrounds.

use std::sync::Arc;

use egui::{RichText, Sense, Ui};
use eventfull_samples::store::{LiveSample, SampleStore};
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry};

inventory::submit! { PageEntry { name: "Store", group: "Assembly", make: || Box::new(StorePage::new()) } }

/// The seed of the sample store.
const SEED: u64 = 7;
/// The closed run's length, the window shown first and the run a double-click fits.
const RUN_NS: i64 = 2_000_000_000;
/// Items the live run gains per frame while it grows.
const LIVE_PER_FRAME: usize = 20;

struct StorePage {
    sample: Result<SampleStore, String>,
    timeline: Option<Result<Timeline, String>>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    live: Option<LiveSample>,
    grow: bool,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl StorePage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, 2.0).ok()?;
            ViewState::new(clock, w).ok()
        });
        Self {
            sample: SampleStore::new(SEED).map_err(|e| e.to_string()),
            timeline: None,
            view,
            layout: LayoutOwned::new("store"),
            live: None,
            grow: false,
            global: None,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.label(
            RichText::new("wheel: time · drag: pan · right-drag: zoom · double-click: fit · hover a mark: its items")
                .font(theme.ui_font())
                .color(theme.colors.ink2),
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.grow, "a run being written grows");
            if let Some(Ok(t)) = &self.timeline {
                ui.label(format!("catalogue version {}, {} tracks", t.tracks().version(), t.tracks().facts().len()));
            }
        });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(theme.colors.error));
        }
    }

    /// Pushes the live run's items for this frame, starting it on first use.
    fn grow(&mut self) -> Result<(), String> {
        let Ok(sample) = &self.sample else { return Ok(()) };
        if !self.grow {
            return Ok(());
        }
        let live = match &mut self.live {
            Some(l) => l,
            None => self.live.insert(sample.live("bus.live").map_err(|e| e.to_string())?),
        };
        live.push(LIVE_PER_FRAME).map_err(|e| e.to_string())
    }
}

impl Page for StorePage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.controls(ui, &g.theme);
        if let Err(e) = self.grow() {
            self.error = Some(e);
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self
            .timeline
            .get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view).map_err(|e| e.to_string()));
        let Ok(timeline) = timeline else { return };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "sample store",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN_NS)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        self.error = timeline
            .show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, None)
            .err()
            .map(|e| e.to_string());
        if self.grow {
            ui.ctx().request_repaint();
        }
    }
}
