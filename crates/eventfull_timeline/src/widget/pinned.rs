//! Pinned cards (TL-352): a card of the items under the pointer, or of the selected item, kept open with every field.
//!
//! A pinned card stays where it is in the window while the lanes scroll and zoom. A thin dashed line leads from it to its
//! item. While the item is out of view the line ends at that edge of the lane with an arrow that names it. The card's
//! values are those of its item when it was pinned; only the distance from the cursor goes on.
//!
//! Its title row moves it, copies its text, brings its item into view and closes it; Esc closes the card pinned last.
//! The commands `card.pin`, `card.close` and `card.go_to` do the same through [ViewState::take_card_acts].

use core::time::Duration;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Align2, CursorIcon, Id, LayerId, Order, Pos2, Rect, Response, ScrollArea, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo,
    WidgetType, pos2, vec2,
};
use eventfull_core::RunId;
use eventfull_store::{ItemTimes, LaneTrack};
use eventfull_time::{Clock, ClockKey, FloatSecs, Rounding, Tick, TickSpan};
use eventfull_view::absence::Absence;
use eventfull_view::arrange::{Area, Arrangement, Slot, SlotKind};
use eventfull_view::card::{Mark, Row};
use eventfull_view::card_place::{CardAsk, Held, Near, place};
use eventfull_view::decode::Tooltip;
use eventfull_view::events::Checked;
use eventfull_view::holes::HoleKind;
use eventfull_view::ruler::{MINUS, THIN_SPACE, YEAR_GROUP};
use eventfull_view::time_text::{clock_time, duration, duration_on};
use eventfull_view::{CardAct, Orientation, TimeAxis, ViewState};

use super::list::{HoverAsk, LaneBody};
use super::{Timeline, layers};
use crate::card::{self, Card, items_text};
use crate::cut::fit;
use crate::theme::Theme;
use crate::window;

/// Cards a timeline keeps pinned at most; one more closes the oldest.
pub const PINNED_CARDS_MAX: usize = 8;
/// A pinned card's width at most, its frame included, in points.
pub const PINNED_WIDTH_PX_MAX: f32 = 380.0;
/// A pinned card's height at most, as a share of the window's: a longer one scrolls.
const HEIGHT_SHARE_MAX: f32 = 0.6;
/// A card's height before it was drawn once, in points: which side of its lane has room for it.
const HEIGHT_PX_GUESS: f32 = 200.0;
/// How long a pin waits for its item to be read.
const PIN_WAIT_MAX: Duration = Duration::from_secs(5);
/// The dashes and the gaps of the line to an item, in points.
const DASH_PX: f32 = 2.0;
/// The radius of the dot on an item, in points.
const DOT_RADIUS_PX: f32 = 2.5;
/// The arrow at a lane's edge: its length and half its width, in points.
const ARROW_PX: (f32, f32) = (8.0, 4.0);
/// Between an arrow and its text, and around that text, in points.
const ARROW_TEXT_GAP_PX: f32 = 3.0;
/// The side of a category's or a lane's swatch in the title, in points.
const SWATCH_PX: f32 = 9.0;
/// The corner of a swatch, in points.
const SWATCH_CORNER_PX: f32 = 2.0;
/// Between the parts of the title row, in points.
const TITLE_GAP_PX: f32 = 10.0;
/// Between a mark and its text, in points.
const TEXT_GAP_PX: f32 = 4.0;
/// The side of the cross, in points.
const CROSS_PX: f32 = 7.0;
/// The least width of a pinned card's lines, in points.
const LINES_PX_MIN: f32 = 120.0;
/// The width a row's name takes at least and the gap after it, as [Card::rows] draws them, in points.
const NAME_PX: (f32, f32) = (72.0, 10.0);

/// The button that copies a pinned card's text.
pub const COPY_LABEL: &str = "Copy";
/// The button that brings a pinned card's item into view.
pub const GO_TO_LABEL: &str = "Go to";
/// The accessible name of a pinned card's cross.
pub const UNPIN_LABEL: &str = "Close pinned card";

/// The edge of a lane an item out of view lies past, as drawn on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PastEdge {
    /// Past the left edge.
    Left,
    /// Past the right edge.
    Right,
    /// Past the upper edge.
    Top,
    /// Past the lower edge.
    Bottom,
}

/// The line from a pinned card to its item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinLine {
    /// Where it leaves the card.
    pub from: Pos2,
    /// Where it ends: on the item, or on the lane's edge.
    pub to: Pos2,
    /// The edge the item lies past; none for an item in view.
    pub past: Option<PastEdge>,
}

/// A pinned card, as drawn in the last frame.
#[derive(Debug, Clone, PartialEq)]
pub struct PinnedAt {
    /// The lane of its items.
    pub track: LaneTrack,
    /// The ordinal of the first item it lists.
    pub first: u64,
    /// How many items it is about.
    pub count: u64,
    /// Where the card is on screen; none before its first frame.
    pub rect: Option<Rect>,
    /// Its line; none where the card covers its item or the lane is not shown.
    pub line: Option<PinLine>,
    /// The word for items no longer there: `dropped`.
    pub gone: Option<&'static str>,
}

/// The cards pinned, kept between frames.
#[derive(Debug, Default)]
pub(super) struct Pinned {
    /// In the order pinned.
    cards: Vec<Pin>,
    /// When a pin was asked for that still waits for its item to be read, in egui's seconds.
    wanted: Option<f64>,
    /// Cards pinned so far: the next one's number.
    made: u64,
    /// The card, by its number, whose item is to be brought into view, and which of those listed.
    go: Option<(u64, Option<usize>)>,
}

impl Pinned {
    /// Whether a pin waits for its item: the card under the pointer waits with it.
    pub(super) fn waits(&self) -> bool {
        self.wanted.is_some()
    }
}

/// A pinned card: what it says, and where it lies.
#[derive(Debug, Clone)]
struct Pin {
    number: u64,
    track: LaneTrack,
    run: Option<RunId>,
    /// The clock its ticks count.
    clock: Clock,
    count: u64,
    before: u64,
    items: Vec<ItemTimes>,
    shown: Vec<Option<Tick>>,
    tooltip: Tooltip,
    checked: Checked,
    unread: u32,
    /// The item of a group its line leads to, once a person went to it.
    sought: Option<usize>,
    /// The corner held and where; none until its first frame places it.
    at: Option<(Align2, Pos2)>,
    rect: Option<Rect>,
    /// The widest its lines have been, in points: a distance that changes with the cursor moves nothing.
    wide: f32,
    line: Option<PinLine>,
    gone: Option<&'static str>,
}

impl Pin {
    /// The ticks item `i` shows over; none past the items listed.
    fn span_of(&self, i: usize) -> Option<TickSpan> {
        let it = self.items.get(i)?;
        let start = self.shown.get(i).copied().flatten().unwrap_or(Tick(it.start));
        let end = start.0.saturating_add(it.end.saturating_sub(it.start)).max(start.0);
        TickSpan::new(start, Tick(end))
    }

    /// The ticks its line leads to: the item sought, else every item listed.
    fn span(&self) -> Option<TickSpan> {
        if let Some(i) = self.sought {
            return self.span_of(i);
        }
        let spans = || (0..self.items.len()).filter_map(|i| self.span_of(i));
        let start = spans().map(|s| s.start()).min()?;
        TickSpan::new(start, spans().map(|s| s.end()).max()?)
    }

    /// Whether it is about one item alone.
    fn lone(&self) -> bool {
        self.count == 1 && self.items.len() == 1
    }

    /// The title of the item it is about, or how many it is about.
    fn title(&self) -> (String, Mark) {
        match self.items.first() {
            Some(it) if self.lone() => card::title(&self.tooltip, it.ordinal),
            _ => (items_text(self.count), Mark::None),
        }
    }

    /// The times of the lone item, each by its name, every digit written; the cursor's distance while `cursor` counts
    /// the card's clock.
    fn times(&self, cursor: Option<Tick>) -> Vec<(String, String)> {
        let (Some(span), Some(it)) = (self.span_of(0), self.items.first()) else {
            return Vec::new();
        };
        let start = span.start();
        let mut rows = vec![("at".to_owned(), clock_time(&self.clock, start, None).to_string())];
        let ticks = |from: Tick, to: Tick| i128::from(to.0) - i128::from(from.0);
        let length = |n: i128| duration_on(&self.clock, n.abs()).in_full().to_string();
        let side = |n: i128| if n < 0 { "before" } else { "after" };
        if span.end() != start {
            rows.push(("lasts".to_owned(), length(ticks(start, span.end()))));
        }
        if let Some(c) = cursor {
            let n = ticks(c, start);
            rows.push((format!("{} cursor", side(n)), length(n)));
        }
        if let Some(l) = self.tooltip.items().find(|d| d.ordinal() == it.ordinal).and_then(|d| d.last()) {
            let n = ticks(l.at, start);
            rows.push((format!("{} last {}", side(n), l.kind), length(n)));
        }
        if start.0 != it.start {
            rows.push(("decode time".to_owned(), clock_time(&self.clock, Tick(it.start), None).to_string()));
        }
        if it.flags != 0 {
            rows.push(("flags".to_owned(), format!("0x{:X}", it.flags)));
        }
        rows
    }

    /// Each item listed: its time in full, and its title.
    fn listed(&self) -> Vec<(String, String, Mark)> {
        let row = |(i, it): (usize, &ItemTimes)| {
            let start = self.span_of(i).map_or(Tick(it.start), |s| s.start());
            let (title, mark) = card::title(&self.tooltip, it.ordinal);
            (clock_time(&self.clock, start, None).to_string(), title, mark)
        };
        self.items.iter().enumerate().map(row).collect()
    }

    /// The items it is about that it does not list: before the first listed, and after the last.
    fn rest(&self) -> (u64, u64) {
        let more = self.count.saturating_sub(self.items.len() as u64);
        let before = self.before.min(more);
        (before, more - before)
    }

    /// The card as text, a line per row, tabs between a row's parts, its numbers [plain].
    fn text(&self, cursor: Option<Tick>) -> String {
        let mut lines = vec![self.title().0];
        if self.lone() {
            lines.extend(self.times(cursor).into_iter().map(|(name, value)| format!("{name}\t{value}")));
            for r in self.tooltip.items().flat_map(|d| d.rows()) {
                lines.extend(r.heading.map(str::to_owned));
                let gap = if r.unit.is_empty() { "" } else { " " };
                lines.push(format!("{}\t{}{gap}{}", r.name, r.value, r.unit));
            }
        } else {
            lines.extend(self.listed().into_iter().map(|(time, title, _)| format!("{time}\t{title}")));
            let (before, after) = self.rest();
            if before + after > 0 {
                lines.push(card::rest_text(before, after));
            }
        }
        plain(&lines.join("\n"))
    }
}

/// `text` with its numbers as a script or a sheet reads them: no space between groups of digits, and `-` for a minus.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let before_digit = chars.peek().is_some_and(char::is_ascii_digit);
        let after_digit = out.ends_with(|c: char| c.is_ascii_digit());
        match c {
            THIN_SPACE | YEAR_GROUP if before_digit && after_digit => {}
            MINUS if before_digit => out.push('-'),
            _ => out.push(c),
        }
    }
    out
}

/// What was clicked in a pinned card.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    Close,
    /// Its item, or the one listed there.
    GoTo(Option<usize>),
    /// Moved by its title.
    Move(Vec2),
}

/// Where a card's item is drawn.
#[derive(Debug, Clone, Copy)]
struct Target {
    /// The middle of what shows of it along time and across its band; past the lane's edge across where its lane is
    /// scrolled out.
    at: Pos2,
    /// Its lane as on screen, cut to where lanes draw.
    clip: Rect,
    /// How far it lies past an end of the window along time, and on which side.
    past: Option<(PastEdge, FloatSecs)>,
}

/// The line from `card` to `item` in a lane that shows in `clip`, an item `past` an end of the window along time; none
/// where the card covers the line's end.
fn pin_line(card: Rect, item: Pos2, clip: Rect, past: Option<PastEdge>) -> Option<PinLine> {
    let across = [
        (item.y < clip.min.y, PastEdge::Top),
        (item.y > clip.max.y, PastEdge::Bottom),
        (item.x < clip.min.x, PastEdge::Left),
        (item.x > clip.max.x, PastEdge::Right),
    ];
    let past = past.or_else(|| across.into_iter().find_map(|(out, edge)| out.then_some(edge)));
    let to = clip.clamp(item);
    if card.contains(to) {
        return None;
    }
    Some(PinLine { from: card.clamp(to), to, past })
}

/// The arrow's three corners, its tip `at` the edge `past`.
fn arrow(at: Pos2, past: PastEdge) -> [Pos2; 3] {
    let (len, half) = ARROW_PX;
    let (back, side) = match past {
        PastEdge::Left => (vec2(len, 0.0), vec2(0.0, half)),
        PastEdge::Right => (vec2(-len, 0.0), vec2(0.0, half)),
        PastEdge::Top => (vec2(0.0, len), vec2(half, 0.0)),
        PastEdge::Bottom => (vec2(0.0, -len), vec2(half, 0.0)),
    };
    [at, at + back + side, at + back - side]
}

/// Where a text of `size` lies by the arrow whose tip is `at` the edge `past`.
fn arrow_text(at: Pos2, past: PastEdge, size: Vec2) -> Rect {
    let off = ARROW_PX.0 + 2.0 * ARROW_TEXT_GAP_PX;
    let (align, at) = match past {
        PastEdge::Left => (Align2::LEFT_CENTER, at + vec2(off, 0.0)),
        PastEdge::Right => (Align2::RIGHT_CENTER, at - vec2(off, 0.0)),
        PastEdge::Top => (Align2::CENTER_TOP, at + vec2(0.0, off)),
        PastEdge::Bottom => (Align2::CENTER_BOTTOM, at - vec2(0.0, off)),
    };
    align.anchor_size(at, size)
}

impl Timeline {
    /// The cards pinned, in the order pinned, as drawn in the last frame.
    pub fn pinned_cards(&self) -> impl ExactSizeIterator<Item = PinnedAt> + '_ {
        self.pinned.cards.iter().map(|p| PinnedAt {
            track: p.track,
            first: p.items.first().map_or(0, |i| i.ordinal),
            count: p.count,
            rect: p.rect,
            line: p.line,
            gone: p.gone,
        })
    }

    /// Takes the keys of the cards and what commands asked of them, before Esc clears a selection; pins the card asked
    /// for once its item is read.
    pub(super) fn pinned_keys(&mut self, ui: &Ui, view: &mut ViewState) {
        let mut acts = view.take_card_acts();
        if self.standing.keys && !ui.ctx().egui_wants_keyboard_input() {
            if crate::input::pressed(ui, card::PIN_KEY) {
                acts.push(CardAct::Pin);
            }
            if !self.pinned.cards.is_empty() && crate::input::pressed(ui, "select.clear") {
                acts.push(CardAct::CloseLast);
            }
        }
        for act in acts {
            match act {
                CardAct::Pin => self.pinned.wanted = Some(ui.input(|i| i.time)),
                CardAct::CloseLast => {
                    self.pinned.cards.pop();
                    ui.ctx().request_repaint();
                }
                CardAct::GoToLast => {
                    self.pinned.go = self.pinned.cards.last().map(|p| (p.number, p.sought));
                }
            }
        }
        self.pin_wanted(ui, view);
    }

    /// Pins what was read for the pin asked for; gives up where there is nothing to pin.
    fn pin_wanted(&mut self, ui: &Ui, view: &ViewState) {
        let Some(since) = self.pinned.wanted else { return };
        let ctx = ui.ctx();
        let hovered = &self.shown.hovered;
        match hovered.read_for(self.request.hover.as_ref()) {
            Some(ask) => {
                let ask = ask.clone();
                self.pinned.wanted = None;
                if !hovered.items.is_empty() {
                    self.pin(ui, &ask, view);
                }
                ctx.request_repaint();
            }
            None if (self.request.hover.is_none() && self.pin_ask(view).is_none())
                || ui.input(|i| i.time) - since > PIN_WAIT_MAX.as_secs_f64() =>
            {
                self.pinned.wanted = None;
            }
            // the layout's next answers bring it
            None => ctx.request_repaint(),
        }
    }

    /// The selected item as what is hovered, while a pin waits and nothing is under the pointer.
    pub(super) fn pin_ask(&self, view: &ViewState) -> Option<HoverAsk> {
        self.pinned.wanted?;
        let (track, ordinal) = match view.selection().items() {
            [item] => {
                let part = self.shown.tracks.parts(item.track).find(|f| f.run == item.run)?;
                (part.lane(), item.ordinal)
            }
            _ => self.selected?,
        };
        Some(HoverAsk::new(track, (ordinal..ordinal.saturating_add(1), true), 0.0))
    }

    /// Pins the card of the items read for `ask`; one pinned already comes to the front.
    fn pin(&mut self, ui: &Ui, ask: &HoverAsk, view: &ViewState) {
        let h = &self.shown.hovered;
        let first = h.items.first().map(|i| i.ordinal);
        let count = ask.ordinals.end.saturating_sub(ask.ordinals.start);
        let same = |p: &&Pin| p.track == ask.track && p.count == count && p.items.first().map(|i| i.ordinal) == first;
        if let Some(p) = self.pinned.cards.iter().find(same) {
            ui.ctx().move_to_top(LayerId::new(Order::Tooltip, self.card_id(p.number)));
            return;
        }
        let mark = match self.shown.lanes.get(&ask.track) {
            Some(LaneBody::Events(lane)) => lane.marks.iter().find(|m| m.ordinals.start == ask.ordinals.start),
            _ => None,
        };
        // it takes the place of the card under the pointer: the corner by the pointer stays
        let at = self.popup.rect().zip(ui.ctx().pointer_hover_pos()).map(|(r, p)| {
            let held = |far: f32, p: f32| if far <= p { Align::Max } else { Align::Min };
            let pivot = Align2([held(r.max.x, p.x), held(r.max.y, p.y)]);
            (pivot, pivot.pos_in_rect(&r))
        });
        let pin = Pin {
            number: self.pinned.made,
            track: ask.track,
            run: self.shown.tracks.get(ask.track).map(|f| f.run),
            clock: view.clock().clone(),
            count,
            before: first.map_or(0, |f| f.saturating_sub(ask.ordinals.start)),
            items: h.items.clone(),
            shown: h.shown.clone(),
            tooltip: h.tooltip.clone(),
            checked: mark.map_or(Checked::Read, |m| m.checked()),
            unread: mark.map_or(0, |m| m.unread),
            sought: None,
            at,
            rect: None,
            wide: 0.0,
            line: None,
            gone: None,
        };
        self.pinned.made += 1;
        if self.pinned.cards.len() >= PINNED_CARDS_MAX {
            self.pinned.cards.remove(0);
        }
        self.pinned.cards.push(pin);
    }

    /// The egui id of the card numbered `number`.
    fn card_id(&self, number: u64) -> Id {
        self.id.key("pinned-card").with(number)
    }

    /// Draws the pinned cards over the lanes `a` places from `origin`, each with its line, and does what a click in one
    /// asks.
    pub(super) fn pinned_frame(
        &mut self,
        ui: &Ui,
        (theme, origin): (&Theme, Pos2),
        (a, axis): (&Arrangement, &TimeAxis),
        view: &mut ViewState,
    ) {
        let mut cards = core::mem::take(&mut self.pinned.cards);
        let ctx = ui.ctx();
        let mut closed = None;
        let mut go = self.pinned.go.take();
        let mut texts: Vec<Rect> = Vec::new();
        for p in &mut cards {
            let target = self.target_of(p, (a, axis, origin), view);
            p.gone = self.gone(p);
            if p.at.is_none() {
                p.at = Some(first_place(ctx.content_rect(), target.as_ref(), a.orientation));
            }
            let there = self.shown.tracks.get(p.track).is_some() && p.span().and_then(|s| self.on_view(p, s, view)).is_some();
            let cursor = view.cursor().filter(|_| p.clock.key() == view.clock().key());
            let id = self.card_id(p.number);
            let ink = self.colours.get(&p.track).map_or(theme.colors.ink3, |hue| theme.colors.lane(hue.colour));
            let asked = show(ui, (id, theme, ink), p, (cursor, there));
            // a card under the pointer lies under the pinned ones
            if self.popup.rect().is_some() {
                ctx.move_to_top(LayerId::new(Order::Tooltip, id));
            }
            p.line = p.rect.zip(target.as_ref()).and_then(|(r, t)| pin_line(r, t.at, t.clip, t.past.map(|(e, _)| e)));
            if let Some(line) = p.line {
                paint_line(ui, theme, (&line, &*p, target.and_then(|t| t.past)), &mut texts);
            }
            match asked {
                Some(Asked::Close) => closed = Some(p.number),
                Some(Asked::GoTo(i)) => go = Some((p.number, i.or(p.sought))),
                Some(Asked::Move(by)) => {
                    p.at = p.at.map(|(pivot, at)| (pivot, at + by));
                    ctx.request_repaint();
                }
                None => {}
            }
        }
        if let Some((number, item)) = go
            && let Some(p) = cards.iter_mut().find(|p| p.number == number)
        {
            p.sought = item;
            self.bring_back(p, a, view);
            ctx.request_repaint();
        }
        if let Some(number) = closed {
            cards.retain(|p| p.number != number);
            ctx.request_repaint();
        }
        self.pinned.cards = cards;
    }

    /// Brings the item of `p` into view: the window along time, the cursor at its start, and the lanes to its lane.
    fn bring_back(&mut self, p: &Pin, a: &Arrangement, view: &mut ViewState) {
        if let Some(span) = p.span().and_then(|s| self.on_view(p, s, view)) {
            view.reveal(span).ok();
        }
        let Some(slot) = self.slot_of(p.track, a).filter(|s| !s.pinned) else {
            return;
        };
        // a lane wholly in view stays where it is
        if slot.body.intersect(&a.clip_of(slot)) != slot.body {
            self.set_lane_scroll(slot.across0);
        }
    }

    /// `span` of `p` on the view's clock; none where no map leads there.
    fn on_view(&self, p: &Pin, span: TickSpan, view: &ViewState) -> Option<TickSpan> {
        let to = view.clock().key();
        TickSpan::new(self.mapped((p.clock.key(), to), span.start())?, self.mapped((p.clock.key(), to), span.end())?)
    }

    /// Tick `t` of the clock `from` on the clock `to`; none where no map leads there.
    fn mapped(&self, (from, to): (ClockKey, ClockKey), t: Tick) -> Option<Tick> {
        if from == to {
            return Some(t);
        }
        let route = self.shown.tracks.clock_graph().route(from, to).ok()?;
        route.map.segment_at(t)?.map(t, Rounding::NearestEven)
    }

    /// The lane `track` draws in: its own, or the one it is a layer of, else the folded group that holds it. An open
    /// group's own row lists its lanes too, and draws none of them.
    fn slot_of<'a>(&self, track: LaneTrack, a: &'a Arrangement) -> Option<&'a Slot> {
        let holds = |drawn: &Vec<layers::Drawn>| drawn.iter().any(|(t, _)| *t == track);
        let host = self.layers.iter().find(|(_, drawn)| holds(drawn)).map_or(track, |(host, _)| *host);
        let lane = |t: LaneTrack| a.slots.iter().find(|s| s.track() == Some(t));
        let folded = |s: &&Slot| matches!(&s.kind, SlotKind::Group { collapsed: true, members, .. } if members.contains(&host));
        lane(track).or_else(|| lane(host)).or_else(|| a.slots.iter().find(folded))
    }

    /// Where the item of `p` is drawn; none while its lane is not shown or its clock has no place in the view.
    fn target_of(&self, p: &Pin, (a, axis, origin): (&Arrangement, &TimeAxis, Pos2), view: &ViewState) -> Option<Target> {
        let slot = self.slot_of(p.track, a)?;
        let span = self.on_view(p, p.span()?, view)?;
        let from = axis.offset_of(view.clock(), span.start())?;
        let to = axis.offset_of(view.clock(), span.end())?;
        let (before, after) = match a.orientation {
            Orientation::Horizontal => (PastEdge::Left, PastEdge::Right),
            Orientation::Vertical => (PastEdge::Top, PastEdge::Bottom),
        };
        let past = if to.get() < axis.start().get() {
            Some((before, FloatSecs::of(axis.start().get() - to.get())))
        } else if from.get() > axis.end().get() {
            Some((after, FloatSecs::of(from.get() - axis.end().get())))
        } else {
            None
        };
        let along = f64::midpoint(axis.along_clamped(from), axis.along_clamped(to));
        let along = a.sweep.and_then(|s| s.screen_of(along)).unwrap_or(along) as f32;
        let across = slot.track().and_then(|_| self.band_of(p)).unwrap_or_else(|| {
            (match a.orientation {
                Orientation::Horizontal => slot.body.height(),
                Orientation::Vertical => slot.body.width(),
            }) / 2.0
        });
        let at = match a.orientation {
            Orientation::Horizontal => origin + vec2(a.body.x0 + along, slot.body.y0 + across),
            Orientation::Vertical => origin + vec2(slot.body.x0 + across, a.body.y0 + along),
        };
        let body = window::rect(origin, a.body_now(slot));
        let area = window::rect(origin, a.clip_of(slot));
        let shown = body.intersect(area);
        // a lane scrolled out leaves its area's edge
        let clip = if shown.is_positive() { shown } else { area };
        Some(Target { at, clip, past })
    }

    /// The middle of the band the first item listed, or the one sought, is drawn in, across from its lane's start.
    fn band_of(&self, p: &Pin) -> Option<f32> {
        let ordinal = p.items.get(p.sought.unwrap_or(0))?.ordinal;
        let LaneBody::Events(lane) = self.shown.lanes.get(&p.track)? else {
            return None;
        };
        let mark = lane.marks.iter().find(|m| m.ordinals.contains(&ordinal));
        let band = mark.map_or(lane.band, |m| m.band);
        let at = self.request.lanes.iter().find(|l| l.track == p.track).map_or(0.0, |l| l.at_px);
        Some(at + f64::midpoint(band.0, band.1) as f32)
    }

    /// Why the items of `p` are no longer there, in the word their lane says; none while one of them is.
    fn gone(&self, p: &Pin) -> Option<&'static str> {
        let Some(facts) = self.shown.tracks.get(p.track) else {
            return Some(Absence::Hole(HoleKind::Missing).word());
        };
        let last = Tick(p.items.last()?.start);
        let evicted = self.store.evicted(p.run?, p.track.track);
        // most runs drop nothing: no map is looked up for them
        if evicted.is_empty() {
            return None;
        }
        let at = self.mapped((p.clock.key(), facts.clock), last)?;
        let dropped = evicted.iter().any(|e| e.span.start() <= at && at < e.span.end());
        dropped.then(|| Absence::Hole(HoleKind::Evicted).word())
    }
}

/// Where a card without a card under the pointer goes first: beside its item's lane, as that card would.
fn first_place(screen: Rect, target: Option<&Target>, orientation: Orientation) -> (Align2, Pos2) {
    let Some(t) = target else {
        return (Align2::CENTER_CENTER, screen.center());
    };
    let area = |r: Rect| Area::new(r.min.x, r.min.y, r.max.x, r.max.y);
    let item = t.clip.clamp(t.at);
    let placed = place(&CardAsk {
        window: area(screen),
        near: Near::Lane(area(t.clip)),
        pointer: (item.x, item.y),
        size: (PINNED_WIDTH_PX_MAX, HEIGHT_PX_GUESS),
        orientation,
    });
    let edge = |held: Held| match held {
        Held::Start(at) => (Align::Min, at),
        Held::End(at) => (Align::Max, at),
    };
    let ((x_align, x), (y_align, y)) = (edge(placed.x), edge(placed.y));
    (Align2([x_align, y_align]), pos2(x, y))
}

/// Draws the card `p` where it is held, `cursor` on its clock, `there` whether its item has a place in the view; what was
/// clicked in it. Keeps where it came to lie.
fn show(ui: &Ui, (id, theme, lane): (Id, &Theme, egui::Color32), p: &mut Pin, (cursor, there): (Option<Tick>, bool)) -> Option<Asked> {
    let ctx = ui.ctx();
    let screen = ctx.content_rect();
    let (pivot, at) = p.at.unwrap_or((Align2::CENTER_CENTER, screen.center()));
    let r = egui::Area::new(id)
        .order(Order::Tooltip)
        .fade_in(false)
        .pivot(pivot)
        .fixed_pos(at)
        .constrain_to(screen)
        .show(ctx, |ui| {
            let frame = card::frame(theme).shadow(ui.style().visuals.popup_shadow);
            let room = PINNED_WIDTH_PX_MAX - frame.total_margin().sum().x;
            frame.show(ui, |ui| contents(ui, (theme, lane), p, (cursor, there, room))).inner
        });
    let rect = r.response.rect;
    p.rect = Some(rect);
    // where the window's edge held it is where a drag goes on from
    p.at = Some((pivot, pivot.pos_in_rect(&rect)));
    r.inner
}

/// The title row and the lines of `p`, no wider than `room` and no narrower than before.
fn contents(
    ui: &mut Ui,
    (theme, lane): (&Theme, egui::Color32),
    p: &mut Pin,
    (cursor, there, room): (Option<Tick>, bool, f32),
) -> Option<Asked> {
    ui.style_mut().interaction.selectable_labels = true;
    let times = if p.lone() { p.times(cursor) } else { Vec::new() };
    let times: Vec<Row<'_>> = times
        .iter()
        .map(|(name, value)| Row { heading: None, name, value, unit: "", mark: Mark::None })
        .collect();
    let fields: Vec<Row<'_>> = if p.lone() {
        p.tooltip.items().flat_map(|d| d.rows()).collect()
    } else {
        Vec::new()
    };
    let listed = if p.lone() { Vec::new() } else { p.listed() };
    let (title, mark) = p.title();

    let columns = Columns::of(ui, theme, [&times, &fields]);
    let rows = times.iter().chain(&fields).map(|r| columns.width(ui, theme, r));
    let items = listed.iter().map(|(time, title, _)| item_width(ui, theme, time, title));
    let wanted = rows.chain(items).fold(title_width(ui, theme, &title), f32::max);
    let width = wanted.ceil().max(p.wide).clamp(LINES_PX_MIN, room);
    p.wide = width;
    ui.set_width(width);

    let asked = title_row(ui, (theme, lane), (&title, mark), (width, there));
    if asked == Some(TitlePick::Copy) {
        ui.ctx().copy_text(p.text(cursor));
    }
    if let Some(word) = p.gone {
        Card::new(ui, theme).note(word);
    }
    let height = ui.ctx().content_rect().height() * HEIGHT_SHARE_MAX;
    let picked = ScrollArea::vertical()
        .max_height(height)
        .show(ui, |ui| {
            if let Some(read) = card::read_note(p.checked, p.unread) {
                Card::new(ui, theme).note(&read);
            }
            lines(ui, theme, &times, (&columns, width));
            lines(ui, theme, &fields, (&columns, width));
            let mut picked = None;
            for (i, item) in listed.iter().enumerate() {
                if item_row(ui, theme, item, (width, i, p.sought == Some(i))) {
                    picked = Some(i);
                }
            }
            let (before, after) = p.rest();
            if before + after > 0 && !p.lone() {
                Card::new(ui, theme).note(&card::rest_text(before, after));
            }
            picked
        })
        .inner;
    if picked.is_some() {
        return Some(Asked::GoTo(picked));
    }
    match asked? {
        TitlePick::Copy => None,
        TitlePick::GoTo => Some(Asked::GoTo(None)),
        TitlePick::Close => Some(Asked::Close),
        TitlePick::Move(by) => Some(Asked::Move(by)),
    }
}

/// The width of `text` in `font`.
fn text_width(ui: &Ui, text: &str, font: &egui::FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER).size().x
}

/// The columns a card's rows line up in, in points: each as wide as its widest text.
#[derive(Debug, Clone, Copy)]
struct Columns {
    names: f32,
    whole: f32,
    decimals: f32,
}

impl Columns {
    /// Those of every row of `groups`: a group drawn alone takes no more.
    fn of(ui: &Ui, theme: &Theme, groups: [&[Row<'_>]; 2]) -> Self {
        let rows = || groups.into_iter().flatten();
        let font = theme.label_font();
        let swatch = |r: &Row<'_>| {
            if matches!(r.mark, Mark::Category(_)) {
                SWATCH_PX + TEXT_GAP_PX
            } else {
                0.0
            }
        };
        let numbers = || rows().filter_map(card::number);
        Self {
            names: rows().map(|r| swatch(r) + text_width(ui, r.name, &theme.ui_font())).fold(NAME_PX.0, f32::max) + NAME_PX.1,
            whole: numbers().map(|(w, _)| text_width(ui, w, &font)).fold(0.0, f32::max),
            decimals: numbers().map(|(_, d)| text_width(ui, d, &font)).fold(0.0, f32::max),
        }
    }

    /// The width of `r` on one line.
    fn width(&self, ui: &Ui, theme: &Theme, r: &Row<'_>) -> f32 {
        let font = theme.label_font();
        let value = if card::number(r).is_some() {
            self.whole + self.decimals
        } else {
            text_width(ui, r.value, &font)
        };
        let unit = if r.unit.is_empty() {
            0.0
        } else {
            TEXT_GAP_PX + text_width(ui, r.unit, &font)
        };
        let bar = if matches!(r.mark, Mark::Bar { .. }) {
            card::BAR_PX.0 + 2.0 * TEXT_GAP_PX
        } else {
            0.0
        };
        self.names + value + unit + bar
    }
}

/// Draws `rows` in columns, one longer than `width` with its text whole under its name.
fn lines(ui: &mut Ui, theme: &Theme, rows: &[Row<'_>], (columns, width): (&Columns, f32)) {
    let fits: Vec<bool> = rows.iter().map(|r| columns.width(ui, theme, r) <= width).collect();
    let mut from = 0;
    for run in fits.chunk_by(|a, b| a == b) {
        let part = rows.get(from..from + run.len()).unwrap_or_default();
        from += run.len();
        if run.first() == Some(&true) {
            Card::new(ui, theme).rows(part.iter().copied());
            continue;
        }
        for r in part {
            if let Some(h) = r.heading {
                Card::new(ui, theme).heading(h);
            }
            Card::new(ui, theme).note(r.name);
            let mut job = LayoutJob::default();
            job.wrap.max_width = width;
            job.append(r.value, 0.0, TextFormat::simple(theme.label_font(), theme.colors.ink));
            if !r.unit.is_empty() {
                job.append(r.unit, TEXT_GAP_PX, TextFormat::simple(theme.label_font(), theme.colors.ink3));
            }
            ui.label(job);
        }
    }
}

/// The width of a listed item's row.
fn item_width(ui: &Ui, theme: &Theme, time: &str, title: &str) -> f32 {
    text_width(ui, time, &theme.label_font()) + TITLE_GAP_PX + SWATCH_PX + TEXT_GAP_PX + text_width(ui, title, &theme.label_font())
}

/// Draws the `i`th item listed, `sought` while the line leads to it; whether it was clicked.
fn item_row(ui: &mut Ui, theme: &Theme, (time, title, mark): &(String, String, Mark), (width, i, sought): (f32, usize, bool)) -> bool {
    let c = &theme.colors;
    let font = theme.label_font();
    let time_px = text_width(ui, time, &font);
    let (rect, _) = ui.allocate_exact_size(vec2(width, ui.text_style_height(&egui::TextStyle::Body)), Sense::hover());
    let r = ui
        .interact(rect, ui.id().with(("item", i)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let says = format!("{time} {title}");
    r.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, sought, &says));
    if r.hovered() || sought {
        ui.painter().rect_filled(rect, SWATCH_CORNER_PX, c.stripe);
    }
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, time, font.clone(), c.ink2);
    let x = rect.min.x + time_px + TITLE_GAP_PX;
    let mut ink = c.ink;
    if let Mark::Category(n) = *mark {
        ink = card::category(theme, n).0;
        swatch(ui, pos2(x, rect.center().y), ink);
    }
    let x = x + SWATCH_PX + TEXT_GAP_PX;
    let (text, _) = fit(ui.painter(), title, &font, rect.max.x - x);
    ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, font, ink);
    r.clicked()
}

/// A swatch of `ink`, the middle of its left edge `at`.
fn swatch(ui: &Ui, at: Pos2, ink: egui::Color32) {
    let rect = Align2::LEFT_CENTER.anchor_size(at, vec2(SWATCH_PX, SWATCH_PX));
    ui.painter().rect_filled(rect, SWATCH_CORNER_PX, ink);
}

/// What was picked in the title row.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TitlePick {
    Copy,
    GoTo,
    Close,
    Move(Vec2),
}

/// The width the buttons take at the right of the title row, the gap before them included.
fn buttons_width(ui: &Ui, theme: &Theme) -> f32 {
    let font = card::small_font(theme);
    text_width(ui, COPY_LABEL, &font) + text_width(ui, GO_TO_LABEL, &font) + CROSS_PX + 3.0 * TITLE_GAP_PX
}

/// The width of the title row whose title is `title`, on one line.
fn title_width(ui: &Ui, theme: &Theme, title: &str) -> f32 {
    SWATCH_PX + TEXT_GAP_PX + text_width(ui, title, &theme.caption_font()) + buttons_width(ui, theme)
}

/// The title row, `width` points wide: the item's colour, or its lane's, the title, which drags the card, then Copy,
/// Go to and the cross. Go to is off where the item has no place in the view (`there`).
fn title_row(
    ui: &mut Ui,
    (theme, lane): (&Theme, egui::Color32),
    (title, mark): (&str, Mark),
    (width, there): (f32, bool),
) -> Option<TitlePick> {
    let c = &theme.colors;
    let font = theme.caption_font();
    let height = ui.fonts_mut(|f| f.row_height(&font)).max(SWATCH_PX) + 2.0;
    let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let ink = card::mark_ink(theme, mark).unwrap_or(lane);
    swatch(ui, row.left_center(), ink);
    let x = row.min.x + SWATCH_PX + TEXT_GAP_PX;
    let end = row.max.x - buttons_width(ui, theme);
    let (text, cut) = fit(ui.painter(), title, &font, end - x);
    ui.painter().text(pos2(x, row.center().y), Align2::LEFT_CENTER, text, font, c.ink);
    let grip = Rect::from_min_max(row.min, pos2(end, row.max.y));
    let mut grip = ui.interact(grip, ui.id().with("title"), Sense::drag()).on_hover_and_drag_cursor(CursorIcon::Grab);
    grip.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, title));
    if cut {
        grip = grip.on_hover_text(title);
    }
    let mut pick = grip
        .dragged()
        .then(|| TitlePick::Move(grip.drag_delta()))
        .filter(|m| *m != TitlePick::Move(Vec2::ZERO));

    let small = card::small_font(theme);
    let word_at = |ui: &Ui, right: f32, label: &str| {
        let w = text_width(ui, label, &small);
        Rect::from_min_max(pos2(right - w, row.min.y), pos2(right, row.max.y))
    };
    let cross = Rect::from_min_max(pos2(row.max.x - CROSS_PX, row.min.y), row.max);
    let go = word_at(ui, cross.min.x - TITLE_GAP_PX, GO_TO_LABEL);
    let copy = word_at(ui, go.min.x - TITLE_GAP_PX, COPY_LABEL);

    if button(ui, theme, copy, (COPY_LABEL, true)).on_hover_text("Copies the card's text").clicked() {
        pick = Some(TitlePick::Copy);
    }
    let tip = if there {
        "Brings the item into view"
    } else {
        "Its track or clock is not in this view"
    };
    if button(ui, theme, go, (GO_TO_LABEL, there)).on_hover_text(tip).clicked() {
        pick = Some(TitlePick::GoTo);
    }
    let close = button(ui, theme, cross, (UNPIN_LABEL, true));
    let stroke = Stroke::new(1.0, if close.hovered() { c.ink } else { c.ink2 });
    let square = Rect::from_center_size(cross.center(), Vec2::splat(CROSS_PX));
    ui.painter().line_segment([square.left_top(), square.right_bottom()], stroke);
    ui.painter().line_segment([square.right_top(), square.left_bottom()], stroke);
    if close.on_hover_text("Closes the card; Esc closes the one pinned last").clicked() {
        pick = Some(TitlePick::Close);
    }
    pick
}

/// A button in the title row at `rect`: its word, unless it is the cross; dim where not `enabled`.
fn button(ui: &Ui, theme: &Theme, rect: Rect, (label, enabled): (&str, bool)) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let r = ui.interact(rect.expand2(vec2(TITLE_GAP_PX / 2.0, 0.0)), ui.id().with(label), sense);
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    let c = &theme.colors;
    let ink = match (enabled, r.hovered()) {
        (false, _) => c.ink4,
        (true, false) => c.ink2,
        (true, true) => c.ink,
    };
    if label != UNPIN_LABEL {
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, label, card::small_font(theme), ink);
    }
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

/// What stands by an arrow: `title`, cut to the `room` the whole takes at most, and how far past the edge its item lies
/// (`past`), whole.
fn arrow_says(painter: &egui::Painter, (title, past): (&str, Option<(PastEdge, FloatSecs)>), font: &egui::FontId, room: f32) -> String {
    let far = match past {
        Some((PastEdge::Left | PastEdge::Top, by)) => format!(", {} earlier", duration(by)),
        Some((PastEdge::Right | PastEdge::Bottom, by)) => format!(", {} later", duration(by)),
        None => String::new(),
    };
    let taken = painter.layout_no_wrap(far.clone(), font.clone(), egui::Color32::PLACEHOLDER).size().x;
    fit(painter, title, font, room - taken).0 + &far
}

/// `rect` inside `screen` along the lines of text and off the `texts` painted before: the next free place towards the
/// middle of the screen.
fn free_place(rect: Rect, texts: &[Rect], screen: Rect) -> Rect {
    let x = rect.min.x.min(screen.max.x - rect.width()).max(screen.min.x);
    let mut rect = rect.translate(vec2(x - rect.min.x, 0.0));
    let down = rect.center().y < screen.center().y;
    while let Some(taken) = texts.iter().find(|t| t.intersects(rect)) {
        let by = if down {
            taken.max.y - rect.min.y + 1.0
        } else {
            taken.min.y - rect.max.y - 1.0
        };
        rect = rect.translate(vec2(0.0, by));
    }
    rect
}

/// Paints the line of `p` over the lanes: dashed, a dot on its item; for an item out of view an arrow at the edge with
/// its title and how far past the edge it lies. Its text stays in the window, clear of the `texts` painted before.
fn paint_line(ui: &Ui, theme: &Theme, (line, p, past): (&PinLine, &Pin, Option<(PastEdge, FloatSecs)>), texts: &mut Vec<Rect>) {
    let c = &theme.colors;
    let painter = ui.ctx().layer_painter(ui.layer_id());
    let stroke = Stroke::new(theme.sizes.hairline_px, c.ink3);
    painter.extend(Shape::dashed_line(&[line.from, line.to], stroke, DASH_PX, DASH_PX));
    let Some(edge) = line.past else {
        painter.circle_filled(line.to, DOT_RADIUS_PX, c.ink3);
        return;
    };
    painter.add(Shape::convex_polygon(arrow(line.to, edge).to_vec(), c.ink2, Stroke::NONE));
    let title = match p.sought.and_then(|i| p.items.get(i)) {
        Some(it) => card::title(&p.tooltip, it.ordinal).0,
        None => p.title().0,
    };
    let screen = ui.ctx().content_rect();
    let off = ARROW_PX.0 + 3.0 * ARROW_TEXT_GAP_PX;
    let room = match edge {
        PastEdge::Left => screen.max.x - line.to.x - off,
        PastEdge::Right => line.to.x - screen.min.x - off,
        PastEdge::Top | PastEdge::Bottom => screen.width() - 2.0 * ARROW_TEXT_GAP_PX,
    };
    let says = arrow_says(&painter, (&title, past), &theme.label_font(), room);
    let text = painter.layout_no_wrap(says, theme.label_font(), c.ink2);
    let rect = free_place(arrow_text(line.to, edge, text.size()).expand(ARROW_TEXT_GAP_PX), texts, screen);
    texts.push(rect);
    painter.rect_filled(rect, theme.sizes.corner_px, c.raised);
    painter.galley(rect.min + Vec2::splat(ARROW_TEXT_GAP_PX), text, c.ink2);
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Context, FontId, Rect, pos2, vec2};

    use eventfull_core::TrackId;
    use eventfull_store::{ItemTimes, LaneTrack};
    use eventfull_time::{Clock, ClockKey, ClockOrigin, FloatSecs, Rate};
    use eventfull_view::card::Mark;
    use eventfull_view::decode::Tooltip;
    use eventfull_view::events::Checked;
    use eventfull_view::group_digits;

    use super::{PINNED_CARDS_MAX, PastEdge, Pin, arrow, arrow_says, arrow_text, free_place, pin_line, plain};

    fn lane() -> Rect {
        Rect::from_min_max(pos2(100.0, 50.0), pos2(900.0, 80.0))
    }

    fn card() -> Rect {
        Rect::from_min_size(pos2(300.0, 120.0), vec2(200.0, 150.0))
    }

    /// Copy gives a number without the spaces between its groups of digits, with its unit; the card shows them.
    #[test]
    fn copied_numbers_are_plain() {
        let mut tooltip = Tooltip::default();
        tooltip.item(0);
        tooltip.title(format_args!("config"), Mark::None);
        tooltip.row("rate", format_args!("{}", group_digits(4_096_000))).unit("Hz");
        tooltip.row("offset", format_args!("\u{2212}12\u{2009}340.5e\u{2212}9"));
        assert_eq!(
            tooltip.items().flat_map(|d| d.rows()).next().map(|r| r.value),
            Some("4\u{2009}096\u{2009}000"),
            "as shown"
        );
        let pin = pin(1, tooltip);
        assert_eq!(pin.text(None), "config\nat\t0:00:03.400120\nrate\t4096000 Hz\noffset\t-12340.5e-9");
    }

    /// The card of `count` items at 3.4 s, the first alone read.
    fn pin(count: u64, tooltip: Tooltip) -> Pin {
        let rate = Rate::new(exact_units::Magnitude::ratio(1_000_000, 1));
        Pin {
            number: 0,
            track: LaneTrack::from(TrackId(1)),
            run: None,
            clock: Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "t".to_owned()).expect("a clock"),
            count,
            before: 0,
            items: vec![ItemTimes { ordinal: 0, start: 3_400_120, end: 3_400_120, flags: 0 }],
            shown: vec![None],
            tooltip,
            checked: Checked::Read,
            unread: 0,
            sought: None,
            at: None,
            rect: None,
            wide: 0.0,
            line: None,
            gone: None,
        }
    }

    /// A group's card groups the digits of its count, and copies them plain.
    #[test]
    fn a_group_s_title_groups_its_digits() {
        let pin = pin(12_345, Tooltip::default());
        assert_eq!(pin.title().0, "12\u{2009}345 items");
        assert!(pin.text(None).starts_with("12345 items\n"), "{:?}", pin.text(None));
    }

    /// A long title by an arrow is cut to the room; how far its item is stays whole.
    #[test]
    fn a_long_title_by_the_arrow_leaves_the_distance_whole() {
        let ctx = Context::default();
        let font = FontId::monospace(11.0);
        let past = Some((PastEdge::Left, FloatSecs::of(5.0)));
        let mut said = Vec::new();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for title in ["config", &"a very long name ".repeat(20)] {
                let says = arrow_says(ui.painter(), (title, past), &font, 300.0);
                let wide = ui.painter().layout_no_wrap(says.clone(), font.clone(), Color32::WHITE).size().x;
                said.push((says, wide));
            }
        });
        out.textures_delta.clear();
        let [short, long] = said.as_slice() else {
            panic!("two texts: {said:?}")
        };
        assert!(short.0.starts_with("config, ") && short.0.ends_with(" earlier"), "{short:?}");
        let far = short.0.trim_start_matches("config");
        assert!(long.0.starts_with("a very") && long.0.ends_with(&format!("\u{2026}{far}")), "{long:?}");
        assert!(long.1 <= 301.0, "{long:?}");
    }

    /// Texts by arrows at one place lie clear of each other and in the window, at its foot too.
    #[test]
    fn texts_by_arrows_stay_in_the_window() {
        let screen = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        for at in [pos2(4.0, 2.0), pos2(380.0, 284.0)] {
            let mut texts: Vec<Rect> = Vec::new();
            for _ in 0..PINNED_CARDS_MAX {
                let rect = free_place(Rect::from_min_size(at, vec2(120.0, 14.0)), &texts, screen);
                assert!(screen.contains_rect(rect), "{rect:?}");
                assert!(texts.iter().all(|t| !t.intersects(rect)), "{rect:?} over {texts:?}");
                texts.push(rect);
            }
        }
    }

    /// Only a space inside a number goes: words, a unit after a thin space and a lone minus stay.
    #[test]
    fn plain_leaves_what_is_no_number() {
        let text = "3 min 20 s, 5\u{2009}ms, a \u{2212} b, 4 5";
        assert_eq!(plain(text), text);
    }

    /// The line runs from the card's nearest edge onto an item in view.
    #[test]
    fn a_line_leads_from_the_nearest_edge_to_the_item() {
        let line = pin_line(card(), pos2(400.0, 65.0), lane(), None).expect("a line");
        assert_eq!((line.from, line.to, line.past), (pos2(400.0, 120.0), pos2(400.0, 65.0), None));
    }

    /// An item past an end of the window along time ends its line at that edge of its lane.
    #[test]
    fn an_item_out_of_view_ends_its_line_at_the_edge() {
        let line = pin_line(card(), pos2(100.0, 65.0), lane(), Some(PastEdge::Left)).expect("a line");
        assert_eq!((line.to, line.past), (pos2(100.0, 65.0), Some(PastEdge::Left)));
        let line = pin_line(card(), pos2(900.0, 65.0), lane(), Some(PastEdge::Right)).expect("a line");
        assert_eq!((line.to, line.past), (pos2(900.0, 65.0), Some(PastEdge::Right)));
    }

    /// An item whose lane is scrolled out across points there.
    #[test]
    fn an_item_scrolled_out_across_points_up_or_down() {
        let up = pin_line(card(), pos2(400.0, -30.0), lane(), None).expect("a line");
        assert_eq!((up.to, up.past), (pos2(400.0, 50.0), Some(PastEdge::Top)));
        let far = Rect::from_min_size(pos2(300.0, 0.0), vec2(200.0, 30.0));
        let down = pin_line(far, pos2(400.0, 300.0), lane(), None).expect("a line");
        assert_eq!((down.to, down.past), (pos2(400.0, 80.0), Some(PastEdge::Bottom)));
    }

    /// A card over its item draws no line.
    #[test]
    fn a_card_over_its_item_has_no_line() {
        let over = Rect::from_min_size(pos2(350.0, 40.0), vec2(100.0, 100.0));
        assert_eq!(pin_line(over, pos2(400.0, 65.0), lane(), None), None);
    }

    /// The arrow and its text lie inside the edge the arrow points at.
    #[test]
    fn the_arrow_and_its_text_lie_inside_the_edge() {
        let size = vec2(80.0, 12.0);
        let left = arrow_text(pos2(100.0, 65.0), PastEdge::Left, size);
        assert!(left.min.x > 100.0 && arrow(pos2(100.0, 65.0), PastEdge::Left).iter().all(|p| p.x >= 100.0));
        let right = arrow_text(pos2(900.0, 65.0), PastEdge::Right, size);
        assert!(right.max.x < 900.0 && arrow(pos2(900.0, 65.0), PastEdge::Right).iter().all(|p| p.x <= 900.0));
    }
}
