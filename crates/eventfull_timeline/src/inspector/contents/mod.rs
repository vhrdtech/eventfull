//! The Contents section: what the whole track holds, along time and by value (TL-348).
//!
//! The track is counted while the section is open, off the UI's thread, and what is counted so far is drawn. Names,
//! texts and units come from the file, so a new type of items needs no code here.

mod count;
mod draw;
mod events;
mod grid;
mod series;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use egui::{Align, Context, Layout, Sense, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_core::{RunId, TrackId};
use eventfull_spread::Wake;
use eventfull_store::Described;
use eventfull_view::inspect::contents::{Figure, Figures, ProgressShown, Step, Subject};
use eventfull_view::inspect::section::Section;
use eventfull_view::inspect::type_tree::no_resolve;
use ve_theme::segments::{Segment, Segments};

use self::count::Count;
use self::draw::Ink;
use self::grid::Pictures;
use super::parts;
use super::read::{Reader, Reading};
use super::section::{InspectorAsk, InspectorSection, SectionCx};
use crate::head::HeadState;
use crate::theme::Theme;

/// The bar of the count's progress.
const PROGRESS_WIDTH_PX: f32 = 240.0;
const PROGRESS_PX: f32 = 6.0;
/// The row it stands in, and the room between its parts.
const PROGRESS_ROW_PX: f32 = 26.0;
const PROGRESS_GAP_PX: f32 = 12.0;

/// What of a track is counted, or a sentence why nothing is.
type Counted = Result<Subject, String>;

/// The Contents section of one window.
#[derive(Debug, Default)]
pub(super) struct ContentsSection {
    /// Read again when the run comes to hold more definitions.
    subject: Reader<(RunId, [usize; 3]), Counted>,
    count: Option<Count>,
    view: PageView,
    /// The rail's fact and the run it is of, kept when the section closes.
    fact: Option<(RunId, String)>,
}

/// What a page keeps between frames beside the count.
#[derive(Debug, Default)]
struct PageView {
    /// The value of a series' samples shown.
    lane: usize,
    pictures: Pictures,
}

/// What a click on the count's progress asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CountAsk {
    Cancel,
    Again,
}

impl InspectorSection for ContentsSection {
    fn section(&self) -> Section {
        Section::Contents
    }

    fn fact(&self, cx: &SectionCx<'_>) -> Option<String> {
        self.fact.as_ref().filter(|(run, _)| *run == cx.run).map(|(_, text)| text.clone())
    }

    fn is_reading(&self) -> bool {
        self.subject.is_reading() || self.count.as_ref().is_some_and(Count::is_counting)
    }

    fn rest(&mut self) {
        // dropped, its thread stops; figures of a whole count stay
        self.count.take_if(|c| c.is_running());
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        let theme = cx.theme;
        let described = match cx.described {
            Reading::Waiting => {
                parts::quiet(ui, theme, "Reading the definitions of the run.");
                return None;
            }
            // the window's head says why
            Reading::Failed(_) => {
                parts::quiet(ui, theme, "Without the definitions of the run its values are not known.");
                return None;
            }
            Reading::Ready(d) => d,
        };
        let (track, of) = (cx.lane.track, Arc::clone(described));
        self.subject.get(ui.ctx(), (cx.run, defined(described)), move || Ok(subject_of(&of, track)));
        let of_this_run = self.count.as_ref().is_some_and(|c| c.run() == cx.run);
        let subject = match self.subject.reading() {
            Reading::Failed(why) => {
                parts::trouble(ui, theme, &format!("The definition of the track could not be read: {why}"));
                return None;
            }
            // the one held may be of the run shown before
            Reading::Ready(Ok(subject)) if of_this_run || !self.subject.is_reading() => subject,
            Reading::Ready(Err(why)) if !self.subject.is_reading() => {
                parts::quiet(ui, theme, why);
                return None;
            }
            Reading::Waiting | Reading::Ready(_) => {
                parts::quiet(ui, theme, "Reading the definition of the track.");
                return None;
            }
        };
        if !of_this_run || self.count.as_ref().is_some_and(|c| c.subject() != subject) {
            self.count = Some(Count::start(cx.store, (cx.run, track), subject.clone(), wake(ui.ctx())));
        }
        let count = self.count.as_mut()?;
        let asked = page(ui, Ink { theme, colour: cx.colour }, count, &mut self.view);
        if let Some(fact) = count.fact() {
            self.fact = Some((cx.run, fact));
        }
        if asked == Some(CountAsk::Again) {
            // the next frame starts it
            self.count = None;
            ui.ctx().request_repaint();
        }
        None
    }
}

/// How much `described` defines of what [subject_of] reads: a run being written defines a track after its other ones.
fn defined(described: &Described) -> [usize; 3] {
    [described.tracks.len(), described.clocks.len(), described.bundles.len()]
}

/// What to count of `track`; decodes the bundle of its type, so it runs off the UI's thread.
fn subject_of(described: &Described, track: TrackId) -> Counted {
    let def = described.track_by_id(track).ok_or("The run shown does not define this track.")?;
    let clock = described.clocks.get(&def.clock.0.0).ok_or("The run does not define the clock of this track.")?;
    Subject::of(def, clock, &described.bundles, &no_resolve)
}

/// Draws the window of `ctx` again.
fn wake(ctx: &Context) -> Wake {
    let (ctx, window) = (ctx.clone(), ctx.viewport_id());
    Arc::new(move || ctx.request_repaint_of(window))
}

/// Draws what `count` has by now, and answers what was clicked. A Cancel is done.
fn page(ui: &mut Ui, ink: Ink<'_>, count: &mut Count, view: &mut PageView) -> Option<CountAsk> {
    let now = ui.input(|i| i.time);
    if let Some(left) = count.look(now, ink.theme.motion.card_update) {
        ui.ctx().request_repaint_after(left.max(Duration::from_millis(1)));
    }
    let figures = count.figures();
    let asked = progress(ui, ink.theme, figures);
    match &figures.figure {
        Some(Figure::Events(f)) => events::page(ui, ink, f),
        Some(Figure::Series(f)) => series::page(ui, ink, f, &mut view.lane),
        Some(Figure::Grid(f)) => {
            if let Some(report) = count.report() {
                grid::page(ui, ink, (f, report), &mut view.pictures);
            }
        }
        None => {
            if let Some(text) = nothing(&figures.progress) {
                draw::caption(ui, ink.theme, text.to_owned());
            }
        }
    }
    let mut foot = figures.quiet.clone();
    if figures.progress.step == Step::Following && figures.figure.is_some() {
        foot.push("The track is still being written: the figures take in what comes.".to_owned());
    }
    if !foot.is_empty() {
        parts::quiet(ui, ink.theme, &foot.join(" "));
    }
    if asked == Some(CountAsk::Cancel) {
        count.cancel();
    }
    asked
}

/// What stands in place of the figures of a count that found nothing to draw.
fn nothing(progress: &ProgressShown) -> Option<&'static str> {
    // what is held without a number: the foot of the page says what became of it
    let is_empty = progress.text.is_empty();
    match progress.step {
        Step::Done if !is_empty => Some("The track holds no number to draw."),
        Step::Following if !is_empty => Some("Nothing written so far holds a number to draw."),
        Step::Done => Some("The track is empty: there is nothing to draw."),
        Step::Following => Some("Nothing is written yet; the figures come with the first data."),
        // the progress above says it
        Step::Counting | Step::Cancelled | Step::Failed(_) => None,
    }
}

/// How far the count is, where it did not reach the end: a blue bar with Cancel, or why it stopped.
fn progress(ui: &mut Ui, theme: &Theme, figures: &Figures) -> Option<CountAsk> {
    let shown = &figures.progress;
    let again = || (CountAsk::Again, Segment::text("Count again", "Counts the whole track from its start"));
    let (says, action) = match &shown.step {
        Step::Done | Step::Following => return None,
        Step::Counting => {
            let says = if shown.text.is_empty() {
                "Counting the track".to_owned()
            } else {
                format!("Counted {}", shown.text)
            };
            let tip = "Stops the count; what is counted so far stays";
            (says, (CountAsk::Cancel, Segment::text("Cancel", tip)))
        }
        Step::Cancelled if shown.text.is_empty() => ("Cancelled before anything was counted".to_owned(), again()),
        Step::Cancelled => (format!("Cancelled: the figures hold {}", shown.text), again()),
        Step::Failed(why) => {
            parts::trouble(ui, theme, &format!("The count broke off: {why}"));
            (shown.text.clone(), again())
        }
    };
    let row = vec2(ui.available_width(), PROGRESS_ROW_PX);
    let row = ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = PROGRESS_GAP_PX;
        if shown.step == Step::Counting {
            bar(ui, theme, shown.share as f32);
        }
        // before the words, whose width changes with each report: the button stays under the pointer
        let look = theme.segment_look();
        let picked = Segments::new("inspector-contents-count").actions([action]).look(look).show(ui).picked;
        if !says.is_empty() {
            draw::caption(ui, theme, says);
        }
        picked
    });
    row.inner
}

/// A bar filled up to `share` in the blue of computing.
fn bar(ui: &mut Ui, theme: &Theme, share: f32) {
    let (r, response) = ui.allocate_exact_size(vec2(PROGRESS_WIDTH_PX, PROGRESS_PX), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, true, "Counting"));
    let corner = theme.sizes.corner_small_px;
    ui.painter().rect_filled(r, corner, theme.colors.line);
    let filled = r.with_max_x(r.min.x + r.width() * share.clamp(0.0, 1.0));
    ui.painter().rect_filled(filled, corner, HeadState::Computing(Some(share)).ink(theme));
}
