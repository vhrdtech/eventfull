//! The store page (TL-92): the timeline widget over a store of sample runs, lanes from its track catalogue, laid out
//! on the widget's worker. A switch starts a run being written that grows every frame. Lane bodies are drawn by a
//! surface provider the gallery does not install yet, so lanes show their texts over their backgrounds.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui};
use eventfull_samples::store::{LiveSample, SampleStore};
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Timeline over a store",
        group: "Assembly",
        element: "Store",
        order: 700,
        story: Story {
            problem: "An app opens a project file holding several runs, each with dozens of tracks, and one run is still \
                      being recorded. Laying out every lane on the UI thread would stall the window whenever a track \
                      grows.",
            setup: "The timeline widget over a store of sample runs: lanes come from the store's track catalogue and are \
                    laid out on the widget's worker thread. Lane bodies are not drawn here yet, so lanes show their \
                    texts over their backgrounds.",
            try_it: "Tick a run being written grows: a new run starts and grows every frame, and the catalogue version \
                     and track count update. Pan and zoom while it grows.",
            solution: "The widget subscribes to the store's changes, and its worker lays out lanes from the store's reads \
                       off the UI thread. A frame only paints the last finished layout.",
        },
        make: || Box::new(StorePage::new(false)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Lane sizes per orientation",
        group: "Assembly",
        element: "Store",
        order: 701,
        story: Story {
            problem: "A lane 48 points high suits time running across, but as a column with time running down it is too \
                      narrow to read; a column wide enough for packets is a lane far too tall when the window turns. \
                      One size for both makes a person resize every lane at each turn.",
            setup: "The timeline over the sample store, time down. The first track keeps a row height and a column \
                    width of its own; the other lanes are at their defaults, grown to fill the window across.",
            try_it: "Drag a column's right edge, then turn the window with the switch on the overview's row: the row \
                     keeps its own height. Drag a row's lower edge and turn back: the column kept its width. A \
                     double-click on an edge gives that way back its default.",
            solution: "A lane's layout keeps a size for each way time runs (LaneDef across_px and down_px, wire w1.4), \
                       and the widget reports which one a drag set. Lanes of default size share the room the window \
                       leaves across, up to four times their size (TL-147); a sized lane counts at its default size \
                       there, so its size moves no other lane.",
        },
        make: || Box::new(StorePage::new(true)),
    }
}

/// The row height and column width the Lane sizes page gives its first track.
const SIZES_PX: (u16, u16) = (80, 260);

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
    /// The page shows lane sizes per orientation: it starts with time down and its first track's sizes set.
    sizes: bool,
    error: Option<String>,
}

impl StorePage {
    fn new(sizes: bool) -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, 2.0).ok()?;
            ViewState::new(clock, w).ok()
        });
        let sample = SampleStore::new(SEED).map_err(|e| e.to_string());
        let mut layout = LayoutOwned::new("store");
        if let (true, Ok(s)) = (sizes, &sample) {
            let first = layout.lane_mut(s.tracks[0]);
            first.across_px = Some(SIZES_PX.0);
            first.down_px = Some(SIZES_PX.1);
        }
        Self {
            sample,
            timeline: None,
            view,
            layout,
            live: None,
            grow: false,
            global: None,
            sizes,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.label(
            RichText::new("wheel: time · drag: select · Shift: extend · Ctrl+drag: scrub · middle-drag: pan · right-drag: zoom · double-click: fit · hover a mark: its items")
                .font(theme.ui_font())
                .color(theme.colors.ink2),
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.grow, "a run being written grows");
            if let Some(Ok(t)) = &self.timeline {
                ui.label(format!("catalogue version {}, {} tracks", t.tracks().version(), t.tracks().facts().len()));
            }
        });
        if let (true, Ok(s)) = (self.sizes, &self.sample) {
            let def = self.layout.lane(s.tracks[0]);
            let px = |v: Option<u16>| v.map_or_else(|| "default".to_owned(), |v| format!("{v} pt"));
            ui.label(
                RichText::new(format!(
                    "first track: row {} with time across, column {} with time down",
                    px(def.and_then(|d| d.across_px)),
                    px(def.and_then(|d| d.down_px))
                ))
                .font(theme.ui_font())
                .color(theme.colors.ink2),
            );
        }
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

/// Whether a page's widget draws its newest layout, after waiting up to `timeout` for the worker; true without one.
pub(super) fn settled(timeline: Option<&Result<Timeline, String>>, timeout: Duration) -> bool {
    match timeline {
        Some(Ok(t)) => t.settled() || (t.wait(timeout) && t.settled()),
        _ => true,
    }
}

impl Page for StorePage {
    fn settle(&self, timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref(), timeout)
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            // the sizes page starts with time down, then follows the gallery's switch
            self.layout.arrangement.orientation = if self.sizes && self.global.is_none() {
                eventfull_view::Orientation::Vertical
            } else {
                global
            };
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
