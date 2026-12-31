//! The page of lane filters (TL-387): a lane of every kind behind a filter, one of them still written and judged beside
//! its writing.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_core::TrackId;
use eventfull_filter::{FilterOwned, Judge};
use eventfull_samples::frames::{Frame, FramesInput};
use eventfull_samples::matched::JUDGED;
use eventfull_samples::store::SampleStore;
use eventfull_store::{EventsWriter, StoreWriter};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::Timeline;
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::filter::{FilterState, LaneFilter, MatchCount};
use eventfull_view::packets::LaneLook;
use eventfull_view::{Direction, LayoutOwned, ViewState, Window};
use ww_self::signature::no_resolve;

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Filters on every lane kind",
        group: "Assembly",
        element: "Lane filter",
        order: 962,
        story: Story {
            problem: "A search over a recording finds a few items among many. A list of them loses what happened around \
                      each, and a lane of the matches alone loses the lane. The matches have to stand out in place, \
                      also zoomed out to thousands of items a point, and before the search is done.",
            setup: "A lane of each kind: events (can0), CAN packets (can1, rows with time down), a state, spans, \
                    series, a heat map. A search judged each up to 1.5 s. live frames is still written: a judge reads \
                    its ID field and keeps 0x100 to 0x10f. cam0 and dev0 have no filter.",
            try_it: "Zoom in on a bright group until its match stands alone. Point at a lane and press Alt+] and Alt+[, \
                     or the chevrons with a dot, to go from match to match. Tick Write and the live lane grows with what \
                     is not judged yet; tick Judge and the search follows. Untick Filter to see the lanes as they are.",
            solution: "The search hands each lane a result that never changes: which items, or which stretches of time, \
                       match. The lane is laid out as without it, and each mark asks the result about all of its items: \
                       bright when any matches, a dashed foot when some are not judged, else dimmed.",
        },
        make: || Box::new(FiltersPage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 17;
/// The span shown first.
const SPAN: FloatSecs = FloatSecs::of(2.0);
/// The run a double-click fits.
const RUN: Ticks = Ticks(2_000_000_000);
/// Ticks between two frames of the live lane.
const FRAME_EVERY: i64 = 10_000_000;
/// Frames of the live lane at the start, and those of them judged.
const WRITTEN: i64 = 150;
const WRITTEN_JUDGED: i64 = 100;
/// Most frames of the live lane: ten minutes of them.
const WRITTEN_MAX: i64 = 60_000;
/// The IDs the live lane's filter keeps, both left out.
const IDS: (f64, f64) = (255.0, 272.0);

/// The lane still written, and its judge.
struct Live {
    // dropped before the run it writes to
    events: EventsWriter,
    _run: StoreWriter,
    input: FramesInput,
    written: i64,
    judge: Judge,
}

impl Live {
    fn new(sample: &SampleStore) -> Result<Self, String> {
        let (run, events, input) = eventfull_samples::frames::begin_beside(&sample.store, "live").map_err(|e| e.to_string())?;
        let filter = FilterOwned {
            field: "id.Standard".into(),
            above: Some(IDS.0),
            below: Some(IDS.1),
        };
        let judge = Judge::new(&sample.store, (input.id, input.track), filter, &no_resolve).map_err(|e| e.to_string())?;
        let mut live = Self { events, _run: run, input, written: 0, judge };
        live.write(WRITTEN_JUDGED)?;
        live.judge(sample)?;
        live.write(WRITTEN - WRITTEN_JUDGED)?;
        Ok(live)
    }

    /// Writes `n` frames more, up to [WRITTEN_MAX].
    fn write(&mut self, n: i64) -> Result<(), String> {
        let to = (self.written + n).min(WRITTEN_MAX);
        for k in self.written..to {
            let i = usize::try_from(k).unwrap_or(0) % self.input.frames.len().max(1);
            let Some((start, end, flags, payload)) = self.input.frames.get(i) else {
                break;
            };
            let at = k * FRAME_EVERY;
            let frame: Frame = (at, at + end - start, *flags, payload.clone());
            eventfull_samples::frames::push(&mut self.events, std::slice::from_ref(&frame)).map_err(|e| e.to_string())?;
        }
        self.written = to;
        Ok(())
    }

    /// Judges what was written since; an app does so on a thread of its own.
    fn judge(&mut self, sample: &SampleStore) -> Result<(), String> {
        self.judge.step(&sample.store).map(drop).map_err(|e| e.to_string())
    }

    fn filter(&mut self) -> LaneFilter {
        LaneFilter::of(self.input.id, self.judge.snapshot())
    }
}

struct FiltersPage {
    data: Result<(SampleStore, Vec<(TrackId, LaneFilter)>, Live), String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    is_filtered: bool,
    is_writing: bool,
    is_judging: bool,
    error: Option<String>,
}

/// The store, the filters of its closed lanes, and the lane still written.
fn data() -> Result<(SampleStore, Vec<(TrackId, LaneFilter)>, Live), String> {
    let sample = SampleStore::with_every_kind_and_packets(SEED).map_err(|e| e.to_string())?;
    let found = sample.matched().map_err(|e| e.to_string())?;
    let filters = found.into_iter().map(|(track, m)| (track, LaneFilter::of(sample.run, m))).collect();
    let live = Live::new(&sample)?;
    Ok((sample, filters, live))
}

impl FiltersPage {
    fn new() -> Self {
        let data = data();
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), SPAN).ok()?;
            ViewState::new(clock, w).ok()
        });
        let mut layout = LayoutOwned::new("filters");
        if let Ok((sample, _, live)) = &data {
            layout.lane_mut(live.input.track).pinned = true;
            if let Some(packets) = sample.more.first() {
                layout.lane_mut(*packets).look = LaneLook::Packets;
            }
        }
        Self {
            data,
            timeline: None,
            view,
            layout,
            global: None,
            is_filtered: true,
            is_writing: false,
            is_judging: false,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let hint = format!(
            "each lane judged up to {} s · Alt+] next match · Alt+[ previous match",
            FloatSecs::of(JUDGED.0 as f64 / 1e9).get()
        );
        ui.label(RichText::new(hint).font(g.theme.ui_font()).color(g.theme.colors.ink2));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.is_filtered, "Filter").on_hover_text("Off, every lane is drawn as it is");
            ui.checkbox(&mut self.is_writing, "Write")
                .on_hover_text("Writes a frame to the live lane each frame of the window");
            ui.checkbox(&mut self.is_judging, "Judge").on_hover_text("Judges the live lane's new frames");
            let (Ok((_, _, live)), Some(timeline), Some(view)) = (&self.data, self.timeline.as_mut(), self.view.as_mut()) else {
                return;
            };
            for (dir, name) in [(Direction::Backward, "Previous match"), (Direction::Forward, "Next match")] {
                let why = timeline.find_match(view, live.input.track, dir).err();
                let button = ui.add_enabled(why.is_none(), egui::Button::new(name));
                let button = button.on_hover_text("On the live lane, also when it is out of sight");
                if button.on_disabled_hover_text(why.map(|w| w.to_string()).unwrap_or_default()).clicked() {
                    self.error = timeline.jump_to_match(view, live.input.track, dir).err().map(|e| e.to_string());
                }
            }
            if let Some(state) = timeline.filter_state(live.input.track) {
                ui.label(RichText::new(said(state)).font(g.theme.ui_font()).color(g.theme.colors.ink3));
            }
        });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
    }
}

/// "live lane: 21 matches in 100 of 150 judged, 2 not read".
fn said(state: &FilterState) -> String {
    match state {
        FilterState::Shown(MatchCount::Items { tally, shown, is_final, .. }) => format!(
            "live lane: {} matches in {} of {shown} judged, {} not read{}",
            tally.matches,
            tally.judged,
            tally.unread,
            if *is_final { ", final" } else { "" }
        ),
        FilterState::Shown(count) => format!("live lane: {} matches", count.matches()),
        FilterState::Refused(why) => why.to_string(),
    }
}

impl Page for FiltersPage {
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
        let (Ok((sample, filters, live)), Some(view)) = (&mut self.data, self.view.as_mut()) else {
            let why = self.data.as_ref().err().map_or("", String::as_str);
            ui.label(format!("No sample store. {why}"));
            return;
        };
        if self.is_writing {
            self.error = live.write(1).err();
            // spirit-level: allow(egui-repaint-every-frame) the live lane is written every frame while Write is on
            ui.ctx().request_repaint();
        }
        if self.is_judging {
            self.error = self.error.take().or(live.judge(sample).err());
        }
        let timeline = self.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view));
        let live_filter = live.filter();
        for (track, filter) in filters.iter().map(|(t, f)| (*t, f)).chain([(live.input.track, &live_filter)]) {
            timeline.set_filter(track, self.is_filtered.then(|| filter.clone()));
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = eventfull_timeline::widget::Frame {
            title: "lane filters",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        let shown = timeline.show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider);
        if let Err(e) = shown {
            self.error = Some(e.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_page_has_its_data() {
        assert_eq!(super::data().err(), None);
    }
}
