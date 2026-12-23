//! The Contents section: what the whole track holds, along time and by value (TL-348).
//!
//! The track is counted while a section that shows its values is open, off the UI's thread, and what is
//! counted so far is drawn: [`Tally`] is that count, which the Type section shares. Names, texts and units come from
//! the file, so a new type of items needs no code here.

mod count;
pub(super) mod draw;
mod events;
mod grid;
mod series;
mod tally;
#[cfg(test)]
mod tests;

use std::time::Duration;

use egui::{Align, Layout, Sense, Ui, WidgetInfo, WidgetType, vec2};
use eventfull_view::inspect::contents::{Figure, ProgressShown, Step};
use eventfull_view::inspect::section::Section;
use ve_theme::segments::{Segment, Segments};

pub(super) use self::count::Count;
pub(super) use self::draw::Ink;
pub(super) use self::events::values_ui;
use self::grid::Pictures;
pub(super) use self::tally::{Missing, Tally};
use super::parts;
use super::section::{InspectorAsk, InspectorSection, SectionCx};
use crate::head::HeadState;
use crate::theme::Theme;

/// The bar of the count's progress.
const PROGRESS_WIDTH_PX: f32 = 240.0;
const PROGRESS_PX: f32 = 6.0;
/// The row it stands in, and the room between its parts.
const PROGRESS_ROW_PX: f32 = 26.0;
const PROGRESS_GAP_PX: f32 = 12.0;

/// The Contents section of one window.
#[derive(Debug, Default)]
pub(super) struct ContentsSection {
    view: PageView,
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
pub(super) enum CountAsk {
    /// To stop.
    Cancel,
    /// To begin again.
    Again,
}

impl InspectorSection for ContentsSection {
    fn section(&self) -> Section {
        Section::Contents
    }

    fn fact(&self, cx: &SectionCx<'_>) -> Option<String> {
        cx.tally.borrow().fact(cx.run)
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        let mut tally = cx.tally.borrow_mut();
        let ink = Ink { theme: cx.theme, colour: cx.colour };
        let asked = match tally.count(ui.ctx(), cx) {
            Ok(count) => page(ui, ink, count, &mut self.view),
            Err(missing) => {
                missing.show(ui, cx.theme);
                None
            }
        };
        if asked == Some(CountAsk::Again) {
            tally.again(ui.ctx());
        }
        None
    }
}

/// Draws what `count` has by now, and answers what was clicked. A Cancel is done.
fn page(ui: &mut Ui, ink: Ink<'_>, count: &mut Count, view: &mut PageView) -> Option<CountAsk> {
    take(ui, ink.theme, count);
    let asked = progress(ui, ink.theme, count);
    let figures = count.figures();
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
    asked
}

/// Lays out what `count` counted since the last frame: a page draws from it after.
pub(super) fn take(ui: &Ui, theme: &Theme, count: &mut Count) {
    let now = ui.input(|i| i.time);
    if let Some(left) = count.look(now, theme.motion.card_update) {
        ui.ctx().request_repaint_after(left.max(Duration::from_millis(1)));
    }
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

/// How far the count is, where it did not reach the end: a blue bar with Cancel, or why it stopped. Answers
/// what was clicked; a Cancel is done.
pub(super) fn progress(ui: &mut Ui, theme: &Theme, count: &Count) -> Option<CountAsk> {
    let shown = &count.figures().progress;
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
    if row.inner == Some(CountAsk::Cancel) {
        count.cancel();
    }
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
