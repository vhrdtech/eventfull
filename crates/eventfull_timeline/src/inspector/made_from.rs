//! The section Made from (TL-344): the chain of producers and tracks a track was made through, what its producer was
//! set to, what that read and what it wrote.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{Align, Rect, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};
use eventfull_view::decode::Decoders;
use eventfull_view::group_digits;
use eventfull_view::inspect::made_from::{
    Amount, BoxKind, Chain, ChainBox, Input, MadeFrom, Maker, SettingRow, Settings, TrackAt, run_short,
};
use eventfull_view::inspect::section::Section;
use eventfull_view::status::{StaleCause, StaleWhy};
use ve_theme::shows_focus;

use super::parts::{self, Cell, Look, Row, RowRole, Table, TableClick};
use super::read::{Reader, Reading};
use super::section::{InspectorAsk, InspectorSection, SectionCx, Stamp};
use crate::cut;
use crate::head::{HeadState, ICON_PX};
use crate::theme::Theme;
use crate::widget::head::shape_icon;

/// A producer's box: its height, its least and most width, in points.
const MAKER_PX: (f32, f32, f32) = (44.0, 130.0, 186.0);
/// A track's box.
const TRACK_PX: (f32, f32, f32) = (58.0, 190.0, 236.0);
/// From one place down a column to the next.
const PLACE_PX: f32 = 76.0;
/// Between two columns, the least and the most.
const GAP_PX: (f32, f32) = (64.0, 96.0);
/// From a box's edges to its texts.
const BOX_PAD_PX: f32 = 11.0;
/// From a track box's top to the rule under its name.
const RULE_PX: f32 = 27.0;
/// A chain's lines.
const LINE_PX: f32 = 1.5;
/// The length of a line's head, and half its width.
const ARROW_PX: (f32, f32) = (9.0, 4.5);
/// The mark at the foot of the box looked at.
const AT_PX: f32 = 2.0;
/// Between a line and the text on it.
const LABEL_GAP_PX: f32 = 3.0;
/// The most sentences under the inputs on what is wrong with them.
const NOTES_MAX: usize = 8;
/// Where nothing is known.
const DASH: &str = "–";

/// The section, and what it has read.
#[derive(Debug, Default)]
pub(super) struct MadeFromSection {
    read: Reader<Stamp, Arc<MadeFrom>>,
    page: Option<Page>,
    /// The chain was scrolled to the track looked at.
    in_sight: bool,
}

/// The tables over what was read.
#[derive(Debug)]
struct Page {
    of: Arc<MadeFrom>,
    settings: Table,
    inputs: Table,
    wrote: Table,
    by: Table,
}

impl InspectorSection for MadeFromSection {
    fn section(&self) -> Section {
        Section::MadeFrom
    }

    fn fact(&self, _cx: &SectionCx<'_>) -> Option<String> {
        self.read.reading().ready().map(|made| made.fact())
    }

    fn is_reading(&self) -> bool {
        self.read.is_reading()
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        let theme = cx.theme;
        let (store, tracks, lane) = (Arc::clone(cx.store), Arc::clone(cx.tracks), cx.lane);
        let read = self.read.get(ui.ctx(), cx.stamp(ui.ctx()), move || {
            let read = || MadeFrom::read(&store, (&tracks, lane), &Decoders::default());
            read().map(Arc::new).map_err(|e| e.to_string())
        });
        parts::heading(ui, theme, "How this track came to be", "");
        let made = match read {
            Reading::Ready(made) => made,
            Reading::Waiting => {
                parts::quiet(ui, theme, "Reading the runs it was made through.");
                return None;
            }
            Reading::Failed(why) => {
                parts::trouble(ui, theme, &format!("The runs could not be read: {why}"));
                return None;
            }
        };
        if self.page.as_ref().is_none_or(|p| !Arc::ptr_eq(&p.of, made)) {
            self.page = Some(Page::new(made));
        }
        let page = self.page.as_mut()?;
        let mut ask = chain_ui(ui, cx, &made.chain, !self.in_sight);
        self.in_sight = true;
        if made.chain.cut {
            parts::say(ui, theme, "The chain goes on: the inspector of a track at its edge shows more.");
        }
        let Page { settings, inputs, wrote, by, .. } = page;
        parts::halves(
            ui,
            |ui| settings_ui(ui, theme, made, settings),
            |ui| {
                ask = ask.or(inputs_ui(ui, theme, &made.inputs, inputs));
                parts::heading(ui, theme, "What it wrote", "");
                wrote.show(ui, theme, "made-from-wrote");
                parts::heading(ui, theme, "Made by", "");
                by.show(ui, theme, "made-from-by");
            },
        );
        parts::quiet(ui, theme, &made.foot());
        ask
    }
}

impl Page {
    fn new(made: &Arc<MadeFrom>) -> Self {
        let name = |text: &str| Cell::new(text, Look::Name);
        let words = |text: &str| Cell::new(text, Look::Words);
        let settings = match &made.settings {
            Settings::Read { rows, .. } => rows.as_slice(),
            Settings::None | Settings::Unknown { .. } => &[],
        };
        let setting = |r: &SettingRow| {
            let unit = if r.unit.is_empty() { String::new() } else { format!(" {}", r.unit) };
            Row::plain([name(&r.name), name(&r.value).and(unit, Look::Dim), words(&r.doc)])
        };
        let input = |i: &Input| Row {
            role: if i.from.opens.is_some() {
                RowRole::Pick { picked: false }
            } else {
                RowRole::Plain
            },
            ..Row::plain([name(&i.from.name), name(&run_short(i.from.run)), words(i.part_text())])
        };
        let pair = |what: &str, value: &str| Row::plain([words(what), name(value)]);
        let held = match &made.wrote.amount {
            Some(Amount::Items(_)) => "Items",
            Some(Amount::Samples(_)) => "Samples",
            Some(Amount::Cells { .. }) => "Cells",
            None => "Holds",
        };
        let wrote = vec![
            pair("Run", &run_short(made.wrote.run)),
            pair("Track", &format!("{:016x}", made.wrote.track.0)),
            pair(held, &holds(&made.wrote)),
        ];
        let mut by = vec![
            pair("Producer", &made.maker.name),
            pair("Version", &made.maker.version),
            pair("Commit", made.maker.commit.as_deref().unwrap_or(DASH)),
        ];
        if let Settings::Read { name, wire, .. } = &made.settings {
            let wire = wire.map_or_else(|| DASH.to_owned(), |w| w.to_string());
            by.push(pair("Settings", &format!("{name}, wire {wire}")));
        }
        Self {
            of: Arc::clone(made),
            settings: Table::new(["setting", "", ""], Some(2), settings.iter().map(setting).collect()),
            inputs: Table::new(["track", "of run", "part"], Some(2), made.inputs.iter().map(input).collect()),
            wrote: Table::new(["", ""], Some(1), wrote),
            by: Table::new(["", ""], Some(1), by),
        }
    }
}

/// Draws `chain` from the left to the right, each box a button that opens its track; `show_at` scrolls to the one
/// looked at.
fn chain_ui(ui: &mut Ui, cx: &SectionCx<'_>, chain: &Chain, show_at: bool) -> Option<InspectorAsk> {
    let room = ui.available_width();
    let scroll = ScrollArea::horizontal().id_salt("inspector-chain").auto_shrink([false, true]);
    scroll
        .show(ui, |ui| {
            let (size, boxes) = place(ui, cx.theme, chain, room);
            let (_, all) = ui.allocate_space(size);
            let boxes: Vec<Rect> = boxes.iter().map(|r| r.translate(all.min.to_vec2())).collect();
            lines_ui(ui, cx.theme, chain, &boxes);
            let mut ask = None;
            for (at, (b, r)) in chain.boxes.iter().zip(&boxes).enumerate() {
                match &b.kind {
                    BoxKind::Maker(maker) => maker_ui(ui, cx.theme, (maker, at), *r),
                    BoxKind::Track(track) => {
                        if track_ui(ui, cx, (track, at, at == chain.at), *r) {
                            ask = track.opens.map(|lane| InspectorAsk::Open(lane, Section::MadeFrom));
                        }
                    }
                    BoxKind::Pass => {}
                }
            }
            if let Some(at) = boxes.get(chain.at).filter(|_| show_at) {
                ui.scroll_to_rect(*at, Some(Align::Center));
            }
            ask
        })
        .inner
}

/// The size of the drawing of `chain`, and where each box stands in it: as wide as its texts, `room` shared by the
/// gaps between the columns.
fn place(ui: &Ui, theme: &Theme, chain: &Chain, room: f32) -> (Vec2, Vec<Rect>) {
    let first = chain.boxes.iter().map(|b| b.column).min().unwrap_or(0);
    let column = |b: &ChainBox| usize::try_from(b.column.saturating_sub(first)).unwrap_or(0);
    let sizes: Vec<Vec2> = chain.boxes.iter().map(|b| size_of(ui, theme, &b.kind)).collect();
    let mut wide = vec![0.0_f32; chain.boxes.iter().map(column).max().map_or(0, |c| c + 1)];
    for (b, size) in chain.boxes.iter().zip(&sizes) {
        if let Some(w) = wide.get_mut(column(b)) {
            *w = w.max(size.x);
        }
    }
    let gaps = wide.len().saturating_sub(1).max(1) as f32;
    let gap = ((room - wide.iter().sum::<f32>()) / gaps).clamp(GAP_PX.0, GAP_PX.1);
    let mut x = 0.0;
    let lefts: Vec<f32> = wide
        .iter()
        .map(|w| {
            let left = x;
            x += w + gap;
            left
        })
        .collect();
    let middle = |b: &ChainBox| TRACK_PX.0 / 2.0 + b.place * PLACE_PX;
    let boxes = chain.boxes.iter().zip(&sizes).map(|(b, size)| {
        let left = lefts.get(column(b)).copied().unwrap_or(0.0);
        Rect::from_min_size(pos2(left, middle(b) - size.y / 2.0), *size)
    });
    let boxes: Vec<Rect> = boxes.collect();
    let low = boxes.iter().map(|r| r.max.y).fold(TRACK_PX.0, f32::max);
    (vec2((x - gap).max(0.0), low + LINE_PX), boxes)
}

/// The size of a box of `kind`.
fn size_of(ui: &Ui, theme: &Theme, kind: &BoxKind) -> Vec2 {
    let wide = |text: &str, font| ui.painter().layout_no_wrap(text.to_owned(), font, theme.colors.ink).size().x;
    let (texts, (tall, least, most)) = match kind {
        BoxKind::Maker(m) => (wide(&m.name, theme.heading_font()).max(wide(&m.version, theme.tick_font())), MAKER_PX),
        BoxKind::Track(t) => {
            let name = ICON_PX + BOX_PAD_PX / 2.0 + wide(&t.name, theme.label_bold_font());
            (name.max(wide(&holds(t), theme.tick_font())), TRACK_PX)
        }
        // a line runs through it
        BoxKind::Pass => return vec2(0.0, 0.0),
    };
    vec2((texts + 2.0 * BOX_PAD_PX).ceil().clamp(least, most), tall)
}

/// What a track's box says it holds.
fn holds(track: &TrackAt) -> String {
    match (&track.lost, &track.amount) {
        (Some(lost), _) => lost.short(),
        (None, Some(amount)) => amount.to_string(),
        (None, None) => DASH.to_owned(),
    }
}

/// Where the text of a line stands, and the area its tooltip answers in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LabelAt {
    /// At the box it reaches, which no other line does.
    End,
    /// There too, on the side it comes from: the lines on that side are none but it.
    EndSide,
    /// At the box it leaves, which no other line does.
    Start,
}

/// Where line `at` of `lines` has a text of its own, over no other's; None where every place is shared. Each line is the
/// boxes it leaves and reaches, and whether it goes down.
fn label_at(lines: &[(usize, usize, bool)], at: usize) -> Option<LabelAt> {
    let &(from, to, down) = lines.get(at)?;
    let alone = |same: &dyn Fn(&(usize, usize, bool)) -> bool| lines.iter().filter(|l| same(l)).count() == 1;
    if alone(&|l| l.1 == to) {
        Some(LabelAt::End)
    } else if alone(&|l| l.1 == to && l.2 == down) {
        Some(LabelAt::EndSide)
    } else {
        alone(&|l| l.0 == from).then_some(LabelAt::Start)
    }
}

/// What the text on a line says: the part read, or that it changed or may have.
fn label_text(part: &str, stale: Option<StaleWhy>) -> &str {
    match stale {
        None => part,
        Some(StaleWhy::Unknown) => "may have changed",
        Some(_) => "changed since",
    }
}

/// Draws the lines of `chain` between `boxes`: each across, down or up in the gap before the box it reaches, and
/// across to it. One of a changed input takes the stale colour.
fn lines_ui(ui: &mut Ui, theme: &Theme, chain: &Chain, boxes: &[Rect]) {
    let height = |at: usize| boxes.get(at).map_or(0.0, |r| r.center().y);
    let ends: Vec<_> = chain.lines.iter().map(|l| (l.from, l.to, height(l.from) < height(l.to))).collect();
    for (at, line) in chain.lines.iter().enumerate() {
        let (Some(from), Some(to), Some(end)) = (boxes.get(line.from), boxes.get(line.to), chain.boxes.get(line.to)) else {
            continue;
        };
        let ink = if line.stale.is_some() {
            HeadState::Stale.ink(theme)
        } else {
            theme.colors.ink3
        };
        let (a, b) = (from.right_center(), to.left_center());
        let turn = b.x - GAP_PX.0 / 2.0;
        let arrow = !matches!(end.kind, BoxKind::Pass);
        let stop = if arrow { b.x - ARROW_PX.0 } else { b.x };
        let path = vec![a, pos2(turn, a.y), pos2(turn, b.y), pos2(stop, b.y)];
        ui.painter().add(Shape::line(path, Stroke::new(LINE_PX, ink)));
        if arrow {
            let head = vec![b, pos2(stop, b.y - ARROW_PX.1), pos2(stop, b.y + ARROW_PX.1)];
            ui.painter().add(Shape::convex_polygon(head, ink, Stroke::NONE));
        }
        // what a line that leaves a track carries: a producer's to its own track says nothing
        let reads = chain.boxes.get(line.from).is_some_and(|b| matches!(b.kind, BoxKind::Track(_)));
        if !reads {
            continue;
        }
        let Some(place) = label_at(&ends, at) else { continue };
        let part = line.part.as_deref().unwrap_or("all of it");
        let galley = ui.painter().layout_no_wrap(label_text(part, line.stale).to_owned(), theme.tick_font(), ink);
        // beside its stretch, on the side the line does not come from or go to
        let (at_y, under) = match place {
            LabelAt::End | LabelAt::EndSide => (b.y, a.y < b.y),
            LabelAt::Start => (a.y, a.y > b.y),
        };
        let y = if under {
            at_y + LABEL_GAP_PX
        } else {
            at_y - LABEL_GAP_PX - galley.size().y
        };
        let (up, low) = (at_y - PLACE_PX / 4.0, at_y + PLACE_PX / 4.0);
        let (from_x, to_x, up, low) = match place {
            LabelAt::End => (a.x, b.x, up, low),
            LabelAt::EndSide if under => (a.x, b.x, at_y, low),
            LabelAt::EndSide => (a.x, b.x, up, at_y),
            LabelAt::Start => (a.x, turn, up, low),
        };
        let over = Rect::from_min_max(pos2(from_x, up), pos2(to_x, low));
        if galley.size().x <= to_x - from_x {
            let left = f32::midpoint(from_x, to_x) - galley.size().x / 2.0;
            ui.painter().galley(pos2(left, y), galley, ink);
        }
        let full = match line.stale {
            Some(why) => format!("Read: {part}. {}", stale_line("The input", why)),
            None => format!("Read: {part}"),
        };
        ui.interact(over, ui.id().with(("inspector-line", at)), Sense::hover()).on_hover_text(full);
    }
}

/// How the input `name` changed since it was read, as a sentence.
fn stale_line(name: &str, why: StaleWhy) -> String {
    format!("{}.", StaleCause { name: name.to_owned(), why })
}

/// Draws the box of a producer.
fn maker_ui(ui: &mut Ui, theme: &Theme, (maker, at): (&Maker, usize), r: Rect) {
    let c = &theme.colors;
    let line = Stroke::new(theme.sizes.hairline_px, c.ink4);
    ui.painter().rect(r, theme.sizes.corner_px, c.surface, line, StrokeKind::Inside);
    let room = r.width() - 2.0 * BOX_PAD_PX;
    let left = r.min.x + BOX_PAD_PX;
    let (name, _) = cut::fit(ui.painter(), &maker.name, &theme.heading_font(), room);
    let middle = r.center().y;
    ui.painter().text(pos2(left, middle), egui::Align2::LEFT_BOTTOM, name, theme.heading_font(), c.ink);
    let (version, _) = cut::fit(ui.painter(), &maker.version, &theme.tick_font(), room);
    ui.painter()
        .text(pos2(left, middle + LABEL_GAP_PX), egui::Align2::LEFT_TOP, version, theme.tick_font(), c.ink3);
    let response = ui.interact(r, ui.id().with(("inspector-box", at)), Sense::hover());
    let says = format!("{} {} wrote run {}", maker.name, maker.version, run_short(maker.run));
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &says));
    response.on_hover_text(&says);
}

/// Draws the box of a track, marked where it is the one looked at. Whether it was clicked to open.
fn track_ui(ui: &mut Ui, cx: &SectionCx<'_>, (track, at, looked_at): (&TrackAt, usize, bool), r: Rect) -> bool {
    let theme = cx.theme;
    let c = &theme.colors;
    let opens = track.opens.is_some() && !looked_at;
    let sense = if opens { Sense::click() } else { Sense::hover() };
    let response = ui.interact(r, ui.id().with(("inspector-box", at)), sense);
    let kind = if opens { WidgetType::Button } else { WidgetType::Label };
    response.widget_info(|| WidgetInfo::labeled(kind, true, format!("{}: {}", track.name, holds(track))));

    let fill = if opens && response.hovered() { c.raised } else { c.surface };
    let edge = if shows_focus(&response) { c.ink2 } else { c.ink4 };
    let hair = theme.sizes.hairline_px;
    ui.painter().rect(r, theme.sizes.corner_px, fill, Stroke::new(hair, edge), StrokeKind::Inside);
    let rule = r.min.y + RULE_PX;
    ui.painter().hline(r.x_range().shrink(hair), rule, Stroke::new(hair, c.line));
    if looked_at {
        let mark = Rect::from_min_max(
            pos2(r.min.x + theme.sizes.corner_px, r.max.y - AT_PX),
            pos2(r.max.x - theme.sizes.corner_px, r.max.y),
        );
        ui.painter().rect_filled(mark, 0.0, c.accent);
    }

    let mut left = r.min.x + BOX_PAD_PX;
    let row = f32::midpoint(r.min.y, rule);
    if let Some(shape) = track.shape {
        let icon = Rect::from_center_size(pos2(left + ICON_PX / 2.0, row), Vec2::splat(ICON_PX));
        let ink = track.opens.map_or(c.ink3, |lane| (cx.colour_of)(lane));
        shape_icon(shape).paint(ui.painter(), icon, ink);
        left = icon.max.x + BOX_PAD_PX / 2.0;
    }
    let ink = if track.opens.is_some() { c.ink } else { c.ink3 };
    let (name, _) = cut::fit(ui.painter(), &track.name, &theme.label_bold_font(), r.max.x - BOX_PAD_PX - left);
    ui.painter().text(pos2(left, row), egui::Align2::LEFT_CENTER, name, theme.label_bold_font(), ink);
    let ink = if track.lost.is_some() { c.error } else { c.ink3 };
    let holds = holds(track);
    let (text, _) = cut::fit(ui.painter(), &holds, &theme.tick_font(), r.width() - 2.0 * BOX_PAD_PX);
    let under = pos2(r.min.x + BOX_PAD_PX, f32::midpoint(rule, r.max.y));
    ui.painter().text(under, egui::Align2::LEFT_CENTER, text, theme.tick_font(), ink);

    let clicked = response.clicked();
    response.on_hover_text(track_says(track, looked_at));
    clicked
}

/// The full name of `track`, and what a click on it does or why it does nothing.
fn track_says(track: &TrackAt, looked_at: bool) -> String {
    let end = match (&track.lost, track.opens) {
        _ if looked_at => "This track.".to_owned(),
        (Some(lost), Some(_)) => format!("{lost} Click: its inspector, from the run shown now."),
        (Some(lost), None) => lost.to_string(),
        (None, Some(_)) if !track.is_shown => "Click: its inspector, from the run shown now.".to_owned(),
        (None, Some(_)) => "Click: its inspector.".to_owned(),
        (None, None) => "The project shows no such track, so it has no inspector.".to_owned(),
    };
    format!("{} of run {}\n{end}", track.name, run_short(track.run))
}

/// Draws what the producer was set to.
fn settings_ui(ui: &mut Ui, theme: &Theme, made: &MadeFrom, table: &mut Table) {
    parts::heading(ui, theme, &format!("{} was set to", made.maker.name), "");
    match &made.settings {
        Settings::None => parts::say(ui, theme, "Its run saves no settings."),
        Settings::Unknown { name, why, .. } => {
            parts::say(ui, theme, &format!("Its run saves settings of type {name} that do not read: {why}."));
        }
        Settings::Read { rows, .. } if rows.is_empty() => parts::say(ui, theme, "It has nothing to set."),
        Settings::Read { .. } => {
            table.show(ui, theme, "made-from-settings");
        }
    }
}

/// What is wrong with `inputs`, a sentence each, a lost one marked, and how many sentences past [NOTES_MAX] are left
/// out: one for a track read in parts.
fn notes(inputs: &[Input]) -> (Vec<(bool, String)>, usize) {
    let mut said = BTreeSet::new();
    let mut notes = Vec::new();
    for input in inputs {
        let lost = input.from.lost.as_ref().map(|lost| (true, format!("{}: {lost}", input.from.name)));
        let stale = input.stale.map(|why| (false, stale_line(&input.from.name, why)));
        // two tracks may have one name
        let track = (input.from.run, input.from.track);
        notes.extend(lost.or(stale).filter(|n| said.insert((track, n.1.clone()))));
    }
    let left = notes.len().saturating_sub(NOTES_MAX);
    notes.truncate(NOTES_MAX);
    (notes, left)
}

/// Draws what the producer read, a row per track; a click on one opens it.
fn inputs_ui(ui: &mut Ui, theme: &Theme, inputs: &[Input], table: &mut Table) -> Option<InspectorAsk> {
    parts::heading(ui, theme, "What it read", "");
    if inputs.is_empty() {
        parts::say(ui, theme, "The record of its run names no track.");
        return None;
    }
    let click = table.show(ui, theme, "made-from-inputs");
    let (notes, left) = notes(inputs);
    for (is_lost, text) in &notes {
        if *is_lost {
            parts::trouble(ui, theme, text);
        } else {
            let line = egui::RichText::new(text).font(theme.ui_font());
            ui.label(line.color(HeadState::Stale.ink(theme)));
        }
    }
    if left > 0 {
        let more = if left == 1 { "input is" } else { "inputs are" };
        parts::say(ui, theme, &format!("{} more {more} lost or changed.", group_digits(left as u64)));
    }
    let Some(TableClick::Row(at)) = click else { return None };
    Some(InspectorAsk::Open(inputs.get(at)?.from.opens?, Section::MadeFrom))
}

#[cfg(test)]
mod tests {
    use eventfull_core::{RunId, TrackId};
    use eventfull_store::{LaneTrack, Missing};
    use eventfull_view::inspect::made_from::Lost;

    use super::*;

    fn input(track: u64, lost: Option<Lost>, stale: Option<StaleWhy>) -> Input {
        let from = TrackAt {
            run: RunId { record: [1; 16], nonce: 1 },
            track: TrackId(track),
            name: format!("in.{track}"),
            shape: None,
            amount: None,
            opens: Some(LaneTrack::of(TrackId(track))),
            is_shown: false,
            lost,
        };
        Input { from, part: None, stale }
    }

    #[test]
    fn each_text_on_a_line_has_a_place_of_its_own() {
        // four inputs of box 9, one straight across: two from above or level, two from below
        let four = [(0, 9, true), (1, 9, true), (2, 9, false), (3, 9, false)];
        let places: Vec<_> = (0..4).map(|at| label_at(&four, at)).collect();
        assert_eq!(places, [Some(LabelAt::Start); 4], "not one over the other at the box they reach");
        let two = [(0, 9, true), (1, 9, false)];
        assert_eq!([label_at(&two, 0), label_at(&two, 1)], [Some(LabelAt::EndSide); 2], "one on each side");
        let readers = [(0, 7, true), (0, 8, false)];
        assert_eq!([label_at(&readers, 0), label_at(&readers, 1)], [Some(LabelAt::End); 2]);
        let shared = [(0, 8, true), (1, 8, true), (0, 9, true)];
        assert_eq!(label_at(&shared, 0), None, "both its ends are shared");
    }

    #[test]
    fn a_change_not_known_is_not_said_as_one() {
        assert_eq!(label_text("all of it", Some(StaleWhy::Unknown)), "may have changed");
        assert_eq!(label_text("all of it", Some(StaleWhy::Grew)), "changed since");
        assert_eq!(label_text("all of it", None), "all of it");
    }

    #[test]
    fn many_lost_inputs_are_counted_and_parts_said_once() {
        let gone = Some(Lost::Run(Missing::Gone));
        let many: Vec<Input> = (0..1_100).map(|k| input(k, gone, None)).collect();
        let (said, left) = notes(&many);
        assert_eq!((said.len(), left), (NOTES_MAX, 1_100 - NOTES_MAX));
        let parts = [
            input(1, None, Some(StaleWhy::Grew)),
            input(1, None, Some(StaleWhy::Grew)),
            input(2, None, None),
        ];
        let (said, left) = notes(&parts);
        assert_eq!((said.len(), left), (1, 0), "a track read in two parts: {said:?}");
    }

    #[test]
    fn a_click_says_which_run_it_shows() {
        let mut track = input(1, None, None).from;
        assert!(track_says(&track, false).ends_with("Click: its inspector, from the run shown now."));
        track.is_shown = true;
        assert!(track_says(&track, false).ends_with("Click: its inspector."));
    }
}
