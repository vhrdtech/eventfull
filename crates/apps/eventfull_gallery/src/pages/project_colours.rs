//! Project colours (TRK-22): a host that colours its projects gets a band of that colour at each of their lanes'
//! heads and inside the lane's source badge; a lane kept for no coloured project draws as today.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_samples::references::AttachedPair;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Project colours",
        group: "Assembly",
        element: "Project colours",
        order: 972,
        story: Story {
            problem: "Several projects' lanes side by side, as Scopewright's comparisons show them, leave it to the \
                      name alone to say which project a lane belongs to: easy to lose track of at a glance.",
            setup: "Two attached passes of the same CAN frames kept apart, each its own lane. The host picks a \
                    colour for each pass from its own palette.",
            try_it: "Each lane's head carries a band in its project's colour, flush with its left edge, and the \
                     same colour marks its source badge. Rest on a band: its project's name.",
            solution: "Timeline::set_project_colours takes the host's colour per ProjectId; a lane kept apart for \
                       that project (LaneTrack::project) draws the band at paint time from [eventfull_timeline::widget::sources]. \
                       The colour is always the host's; eventfull picks none of its own.",
        },
        make: || Box::new(ProjectColoursPage::new()),
    }
}

struct ProjectColoursPage {
    pair: Result<AttachedPair, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl ProjectColoursPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(0.4)).ok()?;
            ViewState::new(clock, w).ok()
        });
        let pair = AttachedPair::new().map_err(|e| e.to_string());
        let mut layout = LayoutOwned::new("project colours");
        if let Ok(p) = &pair {
            layout.set_apart(p.a, true);
            layout.set_apart(p.b, true);
        }
        Self { pair, timeline: None, view, layout, global: None, error: None }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        ui.label(
            RichText::new("each pass's lane carries its own colour at its head and in its badge · rest on a band: its name")
                .font(g.theme.ui_font())
                .color(g.theme.colors.ink2),
        );
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
    }
}

impl Page for ProjectColoursPage {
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
        let (Ok(pair), Some(view)) = (&self.pair, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| {
            let mut t = Timeline::new(Arc::clone(&pair.store), ui.ctx(), view);
            let (a, b) = (pair.a, pair.b);
            let (ca, cb) = (g.theme.colors.hue(0), g.theme.colors.hue(1));
            t.set_project_colours(Some(Box::new(move |id| {
                if id == a {
                    Some(ca)
                } else if id == b {
                    Some(cb)
                } else {
                    None
                }
            })));
            t
        });
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "project colours",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(400_000_000)),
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
