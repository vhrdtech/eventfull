//! A page that is one timeline over a sample store: what the pages of clock maps and jumps share.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_core::TrackId;
use eventfull_samples::SampleError;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::signals::SignalLane;
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::inspect::section::Section;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page};

/// What such a page shows, beside its store.
pub(super) struct Shown {
    /// The timeline's title.
    pub title: &'static str,
    /// The words over the timeline.
    pub hint: &'static str,
    /// The view's clock in the ruler's head.
    pub clock_name: &'static str,
    /// The time the window shows first, from the clock's origin.
    pub window: FloatSecs,
    /// The run's length from the clock's origin.
    pub run: Ticks,
}

/// One timeline over a sample store, its window turned with the gallery's orientation.
pub(super) struct SampledPage {
    shown: Shown,
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
    /// The tracks with a button that opens their inspector; the first one's is open from the start.
    inspects: Vec<(&'static str, TrackId)>,
    /// The lanes of signals it registers with its timeline, each by its id.
    signals: Vec<(&'static str, SignalLane)>,
}

impl SampledPage {
    /// The page of `shown` over `sample`.
    pub(super) fn new(sample: Result<SampleStore, SampleError>, shown: Shown) -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), shown.window).ok()?;
            ViewState::new(clock, w).ok()
        });
        Self {
            sample: sample.map_err(|e| e.to_string()),
            timeline: None,
            view,
            layout: LayoutOwned::new(shown.title),
            global: None,
            error: None,
            inspects: Vec::new(),
            signals: Vec::new(),
            shown,
        }
    }

    /// With a button for each track `of` the sample that opens its inspector; the first one's is open from the start.
    pub(super) fn inspecting(mut self, of: impl FnOnce(&SampleStore) -> Vec<(&'static str, TrackId)>) -> Self {
        self.inspects = self.sample.as_ref().map(of).unwrap_or_default();
        self
    }

    /// With the lanes of the tracks `of` the sample hidden.
    pub(super) fn without_tracks(mut self, of: impl FnOnce(&SampleStore) -> Vec<TrackId>) -> Self {
        for track in self.sample.as_ref().map(of).unwrap_or_default() {
            self.layout.lane_mut(track).hidden = true;
        }
        self
    }

    /// With `lanes` of signals beside those the widget makes, each by the id the layout keeps it under.
    pub(super) fn with_signals(mut self, lanes: impl FnOnce() -> Vec<(&'static str, SignalLane)>) -> Self {
        self.signals = lanes();
        self
    }
}

impl Page for SampledPage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        ui.label(RichText::new(self.shown.hint).font(g.theme.ui_font()).color(g.theme.colors.ink2));
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let first = self.timeline.is_none();
        let timeline = self.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view));
        for (id, lane) in self.signals.drain(..) {
            timeline.set_view(id, Some(Box::new(lane)));
        }
        if !self.inspects.is_empty() {
            let mut asked = self.inspects.first().filter(|_| first).map(|(_, t)| *t);
            ui.horizontal(|ui| {
                for (name, track) in &self.inspects {
                    if ui.button(*name).on_hover_text("Opens the inspector of this track").clicked() {
                        asked = Some(*track);
                    }
                }
            });
            if let Some(track) = asked {
                timeline.inspect(LaneTrack::of(track), Section::Type);
            }
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: self.shown.title,
            clock_name: self.shown.clock_name,
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(self.shown.run.0)),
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
