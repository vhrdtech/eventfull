//! The project ends page (TL-311): where the lanes end when the project does, for one run, two runs, an imported file
//! and a run being recorded.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder};
use eventfull_samples::SampleError;
use eventfull_samples::store::{LiveRecording, RECORDING_PERIOD, SampleStore};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Project ends",
        group: "Assembly",
        element: "Project ends",
        order: 976,
        story: Story {
            problem: "A timeline pans on without an end. Past the last recording the lanes look the same as a quiet \
                      moment inside it, so a person scrolls on to look for data that is not there.",
            setup: "A timeline over a small project, seen from a second before it starts to past its end. The switch \
                    picks what it holds: one run, two more runs with a gap between, a sound file imported beside a \
                    recording, or a run being recorded now.",
            try_it: "Go through the four projects, pan past both ends and turn the window. In the last one, press Stop recording: \
                     the live edge becomes a torn one.",
            solution: "The widget takes the span from the first run's start to the last run's end, each run through its \
                       clock's map. The lanes end there in a torn edge, and a stretch no run recorded is marked only \
                       inside it. While a run is written the end is the live edge.",
        },
        make: || Box::new(TapePage::new(Case::OneRun)),
    }
}

/// The seed of the sample stores.
const SEED: u64 = 23;
/// A second in ticks of the reference clock.
const SEC: Ticks = Ticks(1_000_000_000);
/// Where the recordings of the second case start; the store's own run ends at 2 s.
const RECORDED_AT: [Tick; 2] = [Tick(3 * SEC.0), Tick(5 * SEC.0)];
/// Samples each of them holds: 1 s.
const RECORDED_SAMPLES: usize = 10_000;
/// Where the imported file starts, and its samples: 2.5 s, past the end of the store's own run.
const IMPORTED: (Tick, usize) = (Tick(SEC.0), 25_000);
/// Where the run being recorded starts.
const LIVE_AT: Tick = Tick(3 * SEC.0);
/// Most samples a frame adds to it: 1 s, after a stall.
const LIVE_SAMPLES_MAX: i64 = 10_000;

/// What the project holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    OneRun,
    TwoRuns,
    Imported,
    Live,
}

impl Case {
    const ALL: [Self; 4] = [Self::OneRun, Self::TwoRuns, Self::Imported, Self::Live];

    fn label(self) -> &'static str {
        match self {
            Self::OneRun => "One run",
            Self::TwoRuns => "Runs with gaps",
            Self::Imported => "Imported sound",
            Self::Live => "Recording now",
        }
    }

    /// The window shown first: its start from the clock's origin and its length, in seconds.
    fn window(self) -> (f64, f64) {
        match self {
            Self::OneRun => (-1.0, 4.0),
            Self::TwoRuns => (-1.0, 8.0),
            Self::Imported => (-1.0, 5.5),
            Self::Live => (-1.0, 15.0),
        }
    }
}

/// The run being recorded in [Case::Live].
struct Recording {
    run: LiveRecording,
    /// The host clock's tick at its start.
    since: Tick,
    /// The samples pushed.
    samples: i64,
}

struct TapePage {
    case: Case,
    sample: Result<SampleStore, String>,
    recording: Option<Recording>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

/// The store of `case`, before anything is recorded live.
fn store_of(case: Case) -> Result<SampleStore, SampleError> {
    let sample = SampleStore::short(SEED)?;
    match case {
        Case::OneRun | Case::Live => {}
        Case::TwoRuns => {
            for from in RECORDED_AT {
                let mut rec = sample.live_recording("rec", from.0)?;
                rec.push(RECORDED_SAMPLES)?;
                rec.state(from, b"run")?;
                rec.close()?;
            }
        }
        Case::Imported => {
            sample.imported_sound("take.wav", IMPORTED.0, IMPORTED.1)?;
        }
    }
    Ok(sample)
}

impl TapePage {
    fn new(case: Case) -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let (from, len) = case.window();
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(from), FloatSecs::of(len)).ok()?;
            ViewState::new(clock, w).ok()
        });
        Self {
            case,
            sample: store_of(case).map_err(|e| e.to_string()),
            recording: None,
            timeline: None,
            view,
            layout: LayoutOwned::new("project ends"),
            global: None,
            error: None,
        }
    }

    /// The switch between the projects, and Stop recording for the one being recorded.
    fn controls(&mut self, ui: &mut Ui) {
        let mut case = self.case;
        let mut stop = false;
        ui.horizontal(|ui| {
            for c in Case::ALL {
                ui.selectable_value(&mut case, c, c.label());
            }
            if self.case == Case::Live {
                let stopped = self.timeline.is_some() && self.recording.is_none();
                stop = ui
                    .add_enabled(!stopped, egui::Button::new("Stop recording"))
                    .on_disabled_hover_text("Stopped. Pick Recording now again after another project to record anew.")
                    .clicked();
            }
        });
        if case != self.case {
            *self = Self::new(case);
        } else if stop && let Some(r) = self.recording.take() {
            self.error = r.run.close().err().map(|e| e.to_string());
        }
    }

    /// Records up to the host's `now`; answers it on the timeline's clock, none with nothing being recorded.
    fn record(&mut self, now: Tick) -> Result<Option<Tick>, SampleError> {
        let Ok(sample) = &self.sample else { return Ok(None) };
        if self.case == Case::Live && self.timeline.is_none() && self.recording.is_none() {
            let mut run = sample.live_recording("rec", LIVE_AT.0)?;
            run.state(LIVE_AT, b"run")?;
            self.recording = Some(Recording { run, since: now, samples: 0 });
        }
        let Some(r) = &mut self.recording else { return Ok(None) };
        let due = (now.0.saturating_sub(r.since.0) / RECORDING_PERIOD.0 - r.samples).clamp(0, LIVE_SAMPLES_MAX);
        if due > 0 {
            r.run.push(usize::try_from(due).unwrap_or(0))?;
            r.samples += due;
        }
        let edge = Tick(LIVE_AT.0 + r.samples * RECORDING_PERIOD.0);
        r.run.cover_to(edge);
        Ok(Some(edge))
    }
}

impl Page for TapePage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui);
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        let now = match self.record(g.now) {
            Ok(now) => now,
            Err(e) => {
                self.recording = None;
                self.error = Some(e.to_string());
                None
            }
        };
        if now.is_some() {
            ui.ctx().request_repaint();
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        let timeline = self.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view));
        timeline.set_now(now);
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "project ends",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), now.unwrap_or(Tick(2 * SEC.0))),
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
