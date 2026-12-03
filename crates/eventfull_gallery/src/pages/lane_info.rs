//! The lane info page (TL-143): the i button on a lane's name opens a window with its track's full definition, the
//! host's note and what wrote the run; the tooltip on the name stays a compact summary.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_samples::store::SampleStore;
use eventfull_store::TrackFacts;
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, LaneNote, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Lane info",
        group: "Assembly",
        element: "Lane info",
        order: 960,
        story: Story {
            problem: "A lane's name says little: which type its items are, which clock they count, how many there are, \
                      how much they take on disk and which pass wrote them all live in the track's definition and its \
                      runs, out of sight.",
            setup: "A store of CAN frames, a motor's phase and a video stream's packets and keys. The host notes what \
                    each track carries and which pass wrote it. The video's info window is open.",
            try_it: "Rest the pointer on a lane's name: a compact summary. Click the i at the end of a name: its info \
                     window. Click it again, or the window's cross, to close it.",
            solution: "The widget's worker writes a sheet for each open window from the track's definition, its clock, \
                       its runs' reads and their chunk directory, reading nothing a lane does not. The host's note adds \
                       what it knows: the track's meaning, the pass and its settings.",
        },
        make: || Box::new(LaneInfoPage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 13;
/// The window shown first, its start and span in seconds.
const WINDOW_S: (f64, f64) = (0.0, 2.0);
/// The run a double-click fits, ns: the video's ten seconds.
const RUN_NS: i64 = 10_000_000_000;

struct LaneInfoPage {
    sample: Result<SampleStore, String>,
    timeline: Option<Result<Timeline, String>>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

/// What the gallery, as a host, says of each sample track: what it carries, and the pass that wrote it.
fn note(f: &TrackFacts) -> Option<LaneNote> {
    let (text, pass) = match f.label.as_str() {
        "src.video" => (
            "The camera's H.264 packets in decode order, B-frames reordered.\nEach packet names its frame's presentation tick and the IDR picture its group starts at.",
            "capture",
        ),
        "src.video.keys" => ("A key at each IDR picture's presentation tick: where a decode may start.", "capture"),
        "can0.frames" => ("Frames on the first CAN bus, bursty.", "bus tap"),
        "can0.errors" => ("Error frames on the first CAN bus.", "bus tap"),
        "motor.phase" => ("The motor's phase current, sampled at 10 kHz.", "adc"),
        _ => return None,
    };
    Some(LaneNote {
        text: text.to_owned(),
        written_by: vec![("pass".to_owned(), pass.to_owned()), ("settings".to_owned(), "defaults".to_owned())],
    })
}

impl LaneInfoPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW_S.0, WINDOW_S.1).ok()?;
            ViewState::new(clock, w).ok()
        });
        let sample = SampleStore::with_video(SEED).map_err(|e| e.to_string());
        Self {
            sample,
            timeline: None,
            view,
            layout: LayoutOwned::new("lane info"),
            global: None,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        ui.label(
            RichText::new("rest on a lane's name: its summary · click its i: its info window")
                .font(g.theme.ui_font())
                .color(g.theme.colors.ink2),
        );
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
    }
}

impl Page for LaneInfoPage {
    fn settle(&self, timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref(), timeout)
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.controls(ui, g);
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| {
            let mut t = Timeline::new(Arc::clone(&sample.store), ui.ctx(), view).map_err(|e| e.to_string())?;
            t.set_lane_notes(Some(Box::new(note)));
            // the video's window open from the start
            if let Some(video) = sample.more.first() {
                t.toggle_info(*video);
            }
            Ok(t)
        });
        let Ok(timeline) = timeline else { return };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "lane info",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN_NS)),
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
