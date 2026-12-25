//! The clips page (TL-163): a camera's frames and sound level cut into linked clips on a picture and a sound track.
//! The picture track draws each clip's frames, the sound track its waveform; a drag moves both halves, Delete removes
//! both, and Ctrl+Z undoes each step.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Ui, UiBuilder};
use eventfull_core::{Actor, ActorId, AnchorOwned, ClipOwned, ClipSource, OnOwned, Place, TrackId};
use eventfull_sample_decoders::video::SampleVideo;
use eventfull_samples::store::{MEDIA_CLOCK, MEDIA_FRAME, MEDIA_FRAMES, SampleStore};
use eventfull_time::{AxisAnchor, FloatSecs, SampleRate, Tick, TickSpan, Ticks};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::edit::Editor;
use eventfull_view::{LayoutOwned, Orientation, ViewState, Window};
use exact_units::Magnitude;

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Clips",
        group: "Assembly",
        element: "Clips",
        order: 920,
        story: Story {
            problem: "An editor cuts a recording into pieces and keeps the picture and the sound of each piece \
                      together, while every cut stays an edit that can be undone.",
            setup: "A camera's frames and sound level, cut into three linked clips on a picture track and a sound \
                    track. One plays its piece at half speed.",
            try_it: "Drag a clip along: its picture and its sound move together, and a clip never lands over another. \
                     Click one and press Delete to remove both halves, then Ctrl+Z to bring it back. Place adds the next \
                     piece of the camera at the cursor.",
            solution: "A clip is one user item with an anchor on each track it lies on, so a move, a delete and its undo \
                       take both halves in one step. Each half draws its source through the map of its range onto its span.",
        },
        make: || Box::new(ClipsPage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 11;
/// The actor the page edits as.
const PAGE: Actor = Actor { id: ActorId(0xC11F), session: 1 };
/// The window shown first, host seconds.
const WINDOW: (FloatSecs, FloatSecs) = (FloatSecs::of(0.0), FloatSecs::of(0.5));
/// The run's length, host ns.
const RUN: Ticks = Ticks(600_000_000);
/// The clips placed first: where on the edit tracks (host ns), and what of the camera they play (media ns).
const CLIPS: [((i64, i64), (i64, i64)); 3] = [
    ((20_000_000, 120_000_000), (0, 100_000_000)),
    ((140_000_000, 240_000_000), (200_000_000, 300_000_000)),
    ((260_000_000, 460_000_000), (400_000_000, 500_000_000)),
];
/// The length of a clip Place adds, ns of both clocks.
const PLACE: Ticks = Ticks(80_000_000);

struct ClipsPage {
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    global: Option<Orientation>,
    /// Where the next placed clip starts on the camera's media clock.
    next: Tick,
    error: Option<String>,
}

impl ClipsPage {
    fn new() -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW.0, WINDOW.1).ok()?;
            ViewState::new(clock, w).ok()
        });
        Self {
            sample: SampleStore::with_clips(SEED).map_err(|e| e.to_string()),
            timeline: None,
            view,
            layout: LayoutOwned::new("clips"),
            global: None,
            next: Tick(600_000_000),
            error: None,
        }
    }

    /// The timeline over `sample`, the camera's frames handed and the first clips placed.
    fn timeline(sample: &SampleStore, ctx: &egui::Context, view: &ViewState) -> Result<Timeline, String> {
        let mut t = Timeline::new(Arc::clone(&sample.store), ctx, view);
        t.set_editor(Some(Editor::new(PAGE, view.clock().key())));
        let [frames, _] = sample.media.ok_or("no camera")?;
        let clock = eventfull_samples::store::media_clock().map_err(|e| e.to_string())?;
        let rate = SampleRate::new(Magnitude::ratio(25, 1));
        let video = SampleVideo::new(&clock, Tick(0), rate, MEDIA_FRAMES.cast_unsigned(), [320, 180]).ok_or("no video")?;
        t.set_frames(frames, Some(Arc::new(video)));
        for (at, plays) in CLIPS {
            place(&mut t, sample, view, at, plays)?;
        }
        Ok(t)
    }
}

/// Places a linked clip of the camera at `at` on both edit tracks (host ns), playing `plays` (media ns).
fn place(t: &mut Timeline, sample: &SampleStore, view: &ViewState, at: (i64, i64), plays: (i64, i64)) -> Result<(), String> {
    let ([v1, a1], [frames, level]) = (sample.edit.ok_or("no edit tracks")?, sample.media.ok_or("no camera")?);
    let span = TickSpan::new(Tick(at.0), Tick(at.1)).ok_or("an empty clip")?;
    let range = TickSpan::new(Tick(plays.0), Tick(plays.1)).ok_or("an empty range")?;
    let on = |track: TrackId| AnchorOwned {
        clock: view.clock().key(),
        place: Place::Span(span),
        on: OnOwned::Track(track),
        run: None,
    };
    let source = |anchor, track| ClipSource { anchor, track, clock: MEDIA_CLOCK, range, run: None };
    let clip = ClipOwned {
        name: format!("cam {} ms", plays.0 / 1_000_000),
        colour: None,
        sources: vec![source(0, frames), source(1, level)],
        effects: Vec::new(),
    };
    let editor = t.editor_mut().ok_or("no editor")?;
    editor.place_clip(&sample.store, vec![on(v1), on(a1)], clip).map(|_| ()).map_err(|e| e.to_string())
}

impl Page for ClipsPage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        if self.timeline.is_none() {
            match Self::timeline(sample, ui.ctx(), view) {
                Ok(t) => self.timeline = Some(t),
                Err(e) => self.error = Some(e),
            }
        }
        let Some(timeline) = self.timeline.as_mut() else {
            ui.label(RichText::new(self.error.as_deref().unwrap_or("No timeline.")).color(g.theme.colors.error));
            return;
        };
        ui.horizontal(|ui| {
            if ui.button("Place").on_hover_text("The next piece of the camera at the cursor").clicked() {
                let at = view.cursor().map_or(0, |t| t.0);
                let plays = (self.next.0, self.next.0 + PLACE.0);
                match place(timeline, sample, view, (at, at + PLACE.0), plays) {
                    Ok(()) => self.next = Tick((self.next.0 + PLACE.0) % (MEDIA_FRAMES * MEDIA_FRAME.0 - PLACE.0)),
                    Err(e) => self.error = Some(e),
                }
            }
            if let Some(e) = &self.error {
                ui.label(RichText::new(e).color(g.theme.colors.error));
            }
        });
        if g.pictures.is_none() {
            ui.label(RichText::new("Video frames draw with wgpu: run the gallery on eframe's wgpu renderer.").color(g.theme.colors.error));
        }
        let lanes = ui.available_rect_before_wrap();
        let frame = Frame {
            title: "clips",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(lanes));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        if let Err(e) = timeline.show(&mut child, lanes, &g.theme, view, &mut self.layout, &frame, provider) {
            self.error = Some(e.to_string());
        }
    }
}
