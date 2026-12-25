//! Paths too long for one frame (TL-374): a path is drawn stroke by stroke over several frames, by light or as a line on
//! the GPU, and the view says how far it is, or that a line is thinned where there is no GPU.

use std::ops::Range;
use std::time::Duration;

use egui::{Align2, Color32, Painter, Rect, Sense, Shape, Stroke, Ui, vec2};
use eventfull_time::Tick;
use eventfull_view::xy::{Beam, BeamInput, Decay, TRACE_STEP_MIN_PX, Trace, TraceView, XyPath};

use super::{LEGEND_LIFT_PX, PAD_PX, POINTS_MAX, STEP_PX, Traced, XyCost, XyFrame, polylines};
use crate::phosphor::{BeamFrame, BeamKept, BeamProvider};
use crate::theme::Theme;

/// The most samples and the fewest that the light of a frame looks at, every path together.
pub const LIT_SAMPLES_MAX: usize = 1 << 18;
pub(super) const LIT_SAMPLES_MIN: usize = 1 << 15;
/// Frames longer than this halve the samples lit in the next, frames shorter than that double them.
const FRAME_LONG: Duration = Duration::from_millis(25);
const FRAME_SHORT: Duration = Duration::from_millis(20);
/// The frames a light takes before the view says how far it is: a shorter one would only flicker.
const FRAMES_UNSAID: u32 = 3;

/// What the view says about its path while it does not show all of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum XyNote {
    /// The host still reads the path: this part of it is there, 0 to 1.
    Reading(f32),
    /// The path is drawn over several frames: this part of it is done, 0 to 1.
    Drawing(f32),
    /// A path has more points than are drawn without a GPU: details smaller than this many points are left out.
    Thinned(f64),
}

impl core::fmt::Display for XyNote {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // 100 % only once it is whole, when nothing is said any more
        let percent = |done: f32| (done * 100.0).floor().clamp(0.0, 99.0);
        match *self {
            Self::Reading(done) => write!(f, "Reading the path: {} %", percent(done)),
            Self::Drawing(done) => write!(f, "Drawing the path: {} %", percent(done)),
            Self::Thinned(step_px) => write!(f, "Path thinned: details under {} points are missing", step_px.ceil()),
        }
    }
}

impl XyNote {
    /// What it means, for its tooltip.
    fn about(self) -> String {
        match self {
            Self::Reading(_) => "The view shows what is read so far and goes on by itself".to_owned(),
            Self::Drawing(_) => "Every stroke of the path is drawn, the newest first, over several frames".to_owned(),
            Self::Thinned(_) => format!(
                "Without a GPU a path draws at most {POINTS_MAX} points. Zoom in, or run the app on eframe's wgpu renderer, \
                 which draws every stroke"
            ),
        }
    }
}

/// The time a frame's paths may take on the UI thread, a third of a frame at 60 a second; past it a frame lights less.
const TOOK_LONG: Duration = Duration::from_micros(5500);
/// Below it a frame lights more.
const TOOK_SHORT: Duration = Duration::from_millis(2);

/// How many samples a frame lights, by how long the frames and their paths take while a path is unfinished.
#[derive(Debug)]
pub(super) struct Pace {
    samples: usize,
    /// The beams unfinished after the last frame.
    unfinished: usize,
    /// The frames in a row that left some unfinished.
    frames: u32,
}

impl Default for Pace {
    fn default() -> Self {
        Self { samples: LIT_SAMPLES_MAX / 4, unfinished: 0, frames: 0 }
    }
}

impl Pace {
    /// The samples each beam may light in a frame that comes `after` the last, whose paths `took` that long.
    pub(super) fn share(&mut self, after: Duration, took: Duration) -> usize {
        // the first frame of a path may come after any rest
        if self.frames > 0 {
            if took > TOOK_LONG || (self.frames > 1 && after > FRAME_LONG) {
                self.samples /= 2;
            } else if took < TOOK_SHORT && after < FRAME_SHORT {
                self.samples *= 2;
            }
            self.samples = self.samples.clamp(LIT_SAMPLES_MIN, LIT_SAMPLES_MAX);
        }
        self.samples / self.unfinished.max(1)
    }

    /// Takes how many beams the frame left `unfinished`.
    pub(super) fn end(&mut self, unfinished: usize) {
        self.unfinished = unfinished;
        self.frames = if unfinished > 0 { self.frames.saturating_add(1) } else { 0 };
    }

    /// Whether a path has been unfinished long enough to say so.
    pub(super) fn is_slow(&self) -> bool {
        self.frames > FRAMES_UNSAID
    }
}

/// What a beam shows of a path.
#[derive(Clone, Copy)]
pub(super) struct Lit<'a> {
    pub(super) path: &'a XyPath,
    pub(super) decay: Decay,
    pub(super) now: Option<Tick>,
}

/// How a beam's light is shown.
#[derive(Clone, Copy)]
pub(super) struct Shown {
    /// The colours of its glow and its core.
    pub(super) light: [Color32; 2],
    pub(super) exposure: f32,
    pub(super) spread: f32,
    /// Its width as a line; none for light.
    pub(super) line_px: Option<f32>,
}

/// One frame's paths being drawn.
pub(super) struct Drawing<'a, 'b> {
    pub(super) painter: &'a Painter,
    pub(super) frame: &'a XyFrame,
    /// How lines are traced.
    pub(super) view: TraceView,
    /// What draws beams; none without a GPU.
    pub(super) beams: Option<&'a mut (dyn BeamProvider + 'b)>,
    /// The samples each beam may light.
    pub(super) samples_max: usize,
    pub(super) cost: XyCost,
}

impl Drawing<'_, '_> {
    /// Draws samples `range` of `path` as a line: as egui's while its points stay within [POINTS_MAX], a longer one stroke
    /// by stroke on the GPU, or thinned without one.
    pub(super) fn line(&mut self, t: &mut Traced, path: &XyPath, range: Range<usize>, stroke: Stroke) {
        if let Some((step, made)) = t.trace(path, &self.view, range.clone(), self.beams.is_none()) {
            t.long = None;
            self.cost.made(made);
            self.cost.points += t.trace.len();
            self.cost.step_px = self.cost.step_px.max(step);
            polylines(self.painter, self.frame.rect.center(), &t.trace, stroke);
            return;
        }
        let shown = Shown {
            light: [stroke.color; 2],
            exposure: 1.0,
            spread: 0.0,
            line_px: Some(stroke.width),
        };
        let lit = Lit { path, decay: Decay::NEVER, now: None };
        self.beam(&mut t.long, (lit, range), shown);
    }

    /// Brings `beam` up to samples `range` of what it shows, as far as the frame allows, and draws it.
    pub(super) fn beam(&mut self, beam: &mut Option<Beam>, (lit, range): (Lit<'_>, Range<usize>), shown: Shown) {
        let Some(beams) = self.beams.as_deref_mut() else { return };
        let rect = self.frame.rect;
        let beam = beam.get_or_insert_default();
        let kept = beams.kept(beam, rect);
        if kept != BeamKept::Behind {
            beam.update(&BeamInput {
                path: lit.path,
                from: range.start,
                to: range.end,
                view: &TraceView { step_px: TRACE_STEP_MIN_PX, ..self.view },
                decay: lit.decay,
                now: lit.now,
                kept: kept == BeamKept::Whole,
                samples_max: self.samples_max,
            });
            self.cost.lit += beam.segments().len();
        }
        if beam.todo() > 0 {
            self.cost.unfinished += 1;
            self.cost.done = self.cost.done.min(beam.done());
        }
        let Shown { light: [colour, hot], exposure, spread, line_px } = shown;
        let shape = beams.beam(&BeamFrame { beam, rect, colour, hot, exposure, spread, line_px });
        self.painter.extend(shape.into_iter().collect::<Vec<Shape>>());
    }
}

/// Writes `notes` at the lower right of `rect`, clear of labels along its edge with `is_labelled`; each says more when
/// hovered.
pub(super) fn say(ui: &Ui, painter: &Painter, theme: &Theme, (rect, is_labelled): (Rect, bool), notes: &[XyNote]) {
    let c = &theme.colors;
    let lift = if is_labelled { LEGEND_LIFT_PX } else { 0.0 };
    let mut at = rect.right_bottom() - vec2(PAD_PX, PAD_PX + lift);
    for (i, note) in notes.iter().enumerate() {
        let galley = painter.layout_no_wrap(note.to_string(), theme.caption_font(), c.ink);
        let place = Align2::RIGHT_BOTTOM.anchor_size(at, galley.size());
        painter.rect_filled(place.expand(2.0), 2.0, c.bg);
        painter.galley(place.min, galley, c.ink);
        let r = ui.interact(place, ui.id().with(("eventfull-xy-note", i)), Sense::hover());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, note.to_string()));
        ve_theme::Tip::new("Long path").text(note.about()).show(r);
        at.y = place.top() - PAD_PX;
    }
}

/// The notes of a frame that `cost` this and is `reading` the path.
pub(super) fn notes(cost: &XyCost, reading: Option<f32>, pace: &Pace) -> Vec<XyNote> {
    let thinned = (cost.step_px > STEP_PX).then_some(XyNote::Thinned(cost.step_px));
    let drawing = pace.is_slow().then_some(XyNote::Drawing(cost.done));
    reading.map(XyNote::Reading).into_iter().chain(drawing).chain(thinned).collect()
}

/// Forgets what `t` was drawn for: its path was replaced.
pub(super) fn forget(t: &mut Traced) {
    (t.drawn, t.long) = (None, None);
    t.trace = Trace::default();
}
