//! Pinned cards (TL-352): a card of the items under the pointer, or of the selected item, kept open with every field.
//!
//! A pinned card stays where it is in the window while the lanes scroll and zoom. A thin dashed line leads from it to its
//! item. While the item is out of view the line ends at that edge of the lane with an arrow that names it. The card's
//! values are those of its item when it was pinned; only the distance from the cursor goes on. A group's card lists
//! every item, read as the list scrolls ([items]).
//!
//! Its title row moves it, copies its text, brings its item into view and closes it; Esc closes the card pinned last.
//! The commands `card.pin`, `card.close` and `card.go_to` do the same through [ViewState::take_card_acts].

mod items;

use core::ops::Range;
use core::time::Duration;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Align2, CursorIcon, Id, LayerId, Order, Pos2, Rect, Response, Role, ScrollArea, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo,
    pos2, vec2,
};
use eventfull_core::{ItemRef, RunId};
use eventfull_store::{HoleWhy, ItemTimes, LaneTrack};
use eventfull_time::{Clock, ClockKey, FloatSecs, Moment, Rounding, Tick, TickSpan};
use eventfull_view::absence::Absence;
use eventfull_view::arrange::{Area, Arrangement, Slot, SlotKind};
use eventfull_view::card::{Mark, Row};
use eventfull_view::card_place::{CardAsk, Held, Near, place};
use eventfull_view::decode::Tooltip;
use eventfull_view::events::Checked;
use eventfull_view::holes::HoleKind;
use eventfull_view::ruler::{MINUS, THIN_SPACE, YEAR_GROUP};
use eventfull_view::series::Digits;
use eventfull_view::time_text::{clock_time, duration, duration_exact, duration_on};
use eventfull_view::{CardAct, Orientation, TimeAxis, ViewState};

use self::items::{ItemList, Line, Read};
use super::hover::Told;
use super::hovered::{HoverAsk, Hovered};
use super::list::OwnClock;
use super::{Timeline, layers};
use crate::card::{self, Card, items_text};
use crate::cut::fit;
use crate::lane::layout::LaneBody;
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
    /// The ordinal of its first item.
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
    /// The card, by its number, whose item is to be brought into view, and which of a group's.
    go: Option<(u64, Option<Line>)>,
}

impl Pinned {
    /// Counts the wait of a pin from now, in the time of `ctx`, which the cards are drawn in from now on.
    pub(super) fn moved(&mut self, ctx: &egui::Context) {
        self.wanted = self.wanted.map(|_| ctx.input(|i| i.time));
    }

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
    /// Its items on the lane as it numbered them at [Self::seen]
    ordinals: Range<u64>,
    /// The first and the last of them, by the runs that hold them: a late item before them moves their numbers.
    ends: Option<(ItemRef, ItemRef)>,
    /// The count of the store's changes when they were numbered.
    seen: u64,
    /// The digits its values are written with, also once its lane is out of view.
    digits: Digits,
    /// From its first item's start to its latest end.
    span: Option<TickSpan>,
    /// Where its last item starts.
    last: Option<Tick>,
    /// The item it is about alone; none for a group.
    lone: Option<Lone>,
    /// Every item of a group; none for a lone item.
    list: Option<ItemList>,
    checked: Checked,
    unread: u32,
    /// The item of a group its line leads to, once a person went to it.
    sought: Option<Line>,
    /// The corner held and where; none until its first frame places it.
    at: Option<(Align2, Pos2)>,
    rect: Option<Rect>,
    /// The widest its lines have been, in points: a distance that changes with the cursor moves nothing.
    wide: f32,
    line: Option<PinLine>,
    gone: Option<&'static str>,
}

/// The ticks `it` shows over, from `shown` where its decoder says that is not its start.
fn span_of(it: &ItemTimes, shown: Option<Tick>) -> Option<TickSpan> {
    let start = shown.unwrap_or(Tick(it.start));
    let end = start.0.saturating_add(it.end.saturating_sub(it.start)).max(start.0);
    TickSpan::new(start, Tick(end))
}

/// An item a card is about alone.
#[derive(Debug, Clone)]
struct Lone {
    times: ItemTimes,
    tooltip: Tooltip,
}

impl Pin {
    /// How many items it is about.
    fn count(&self) -> u64 {
        self.ordinals.end.saturating_sub(self.ordinals.start)
    }

    /// The ticks its line leads to: the item sought, else every item it is about.
    fn span(&self) -> Option<TickSpan> {
        self.sought.as_ref().map(|l| l.span).or(self.span)
    }

    /// The title of the item it is about, or how many it is about.
    fn title(&self) -> (String, Mark) {
        match &self.lone {
            Some(it) => card::title(&it.tooltip, it.times.ordinal),
            None => (items_text(self.count()), Mark::None),
        }
    }

    /// The times of the lone item, each by its name, every digit written; the cursor's distance while `cursor` counts
    /// the card's clock.
    fn times(&self, cursor: Option<Moment>) -> Vec<(String, String)> {
        let (Some(span), Some(Lone { times: it, tooltip })) = (self.span, &self.lone) else {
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
        match cursor.map(|c| (c.tick(), c)) {
            Some((Some(c), _)) => {
                let n = ticks(c, start);
                rows.push((format!("{} cursor", side(n)), length(n)));
            }
            Some((None, c)) => {
                let start = Moment::at(start);
                let (from, to, side) = if start >= c { (c, start, "after") } else { (start, c, "before") };
                if let Ok(d) = to.checked_since(from) {
                    rows.push((format!("{side} cursor"), duration_exact(&self.clock, d, None).to_string()));
                }
            }
            None => {}
        }
        if let Some(l) = tooltip.items().find(|d| d.ordinal() == it.ordinal).and_then(|d| d.last()) {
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

    /// The card as text, a line per row, tabs between a row's parts, its numbers [plain]; a group's items by `read`.
    fn text(&self, cursor: Option<Moment>, read: Read<'_>) -> String {
        let mut lines = vec![self.title().0];
        if let Some(it) = &self.lone {
            lines.extend(self.times(cursor).into_iter().map(|(name, value)| format!("{name}\t{value}")));
            for r in it.tooltip.items().flat_map(|d| d.rows()) {
                lines.extend(r.heading.map(str::to_owned));
                let gap = if r.unit.is_empty() { "" } else { " " };
                lines.push(format!("{}\t{}{gap}{}", r.name, r.value, r.unit));
            }
        } else if let Some(list) = &self.list {
            lines.extend(list.text(&self.clock, read));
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
#[derive(Debug, Clone, PartialEq)]
enum Asked {
    Close,
    /// Its item, or the one of a group clicked.
    GoTo(Option<Line>),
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
            first: p.ordinals.start,
            count: p.count(),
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
                    self.pinned.go = self.pinned.cards.last().map(|p| (p.number, p.sought.clone()));
                }
            }
        }
        self.pin_wanted(ui, view);
    }

    /// Pins what was read for the pin asked for; gives up where there is nothing to pin.
    fn pin_wanted(&mut self, ui: &Ui, view: &ViewState) {
        let Some(since) = self.pinned.wanted else { return };
        let ctx = ui.ctx();
        match self.shown.hovered.read_for(self.request.hover.as_ref()).cloned() {
            Some(ask) => {
                self.pinned.wanted = None;
                if !self.shown.hovered.items.is_empty() {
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
    pub(super) fn pin_ask(&mut self, view: &ViewState) -> Option<HoverAsk> {
        self.pinned.wanted?;
        let by = (&self.request, &*self.shown.tracks);
        let (track, ordinal) = if let [item] = view.selection().items() {
            self.list_layout.lane_of(&self.store, by, item)?
        } else {
            let (lane, item) = self.selected?;
            (lane, self.list_layout.ordinal_of(&self.store, by, lane, &item)?)
        };
        Some(HoverAsk::new(track, (ordinal..ordinal.saturating_add(1), true), 0.0))
    }

    /// Pins the card of the items read for `ask`; one pinned already comes to the front.
    fn pin(&mut self, ui: &Ui, ask: &HoverAsk, view: &ViewState) {
        let h = &self.shown.hovered;
        let Some(first) = h.items.first() else { return };
        // the card on screen may stand a moment behind the pointer: what it says is what is pinned
        let told = h.group.as_ref().map(|g| {
            let read = || Told { lit: h.lit.clone(), near: h.near, time: g.time };
            self.popup.told(ask.subject()).unwrap_or_else(read)
        });
        let ordinals = told.as_ref().map_or(&ask.ordinals, |t| &t.lit).clone();
        let same = |p: &&Pin| p.track == ask.track && p.ordinals == ordinals;
        if let Some(p) = self.pinned.cards.iter().find(same) {
            ui.ctx().move_to_top(LayerId::new(Order::Tooltip, self.card_id(p.number)));
            return;
        }
        let spans = || h.items.iter().zip(h.shown.iter().copied().chain(core::iter::repeat(None)));
        let digits = self.request.digits_of(ask.track);
        let clock = self.shown.own_clock(&self.request, ask.track).map_or(view.clock(), |o| &o.clock).clone();
        let mut span = match &told {
            Some(t) => t.time,
            None => spans().next().and_then(|(it, shown)| span_of(it, shown)),
        };
        let (lone, list, last) = if told.is_none() {
            let lone = Lone { times: *first, tooltip: h.tooltip.clone() };
            (Some(lone), None, Some(Tick(first.start)))
        } else {
            let end = ordinals.end;
            let last = self.list_layout.items(
                &self.store,
                (&self.request, &self.shown.tracks, &clock),
                (ask.track, end.saturating_sub(1)..end, digits),
            );
            let at = last.items.first().map(|i| Tick(i.start));
            match last.items.first() {
                // one item of the group has the card it has alone
                Some(it) if end.saturating_sub(ordinals.start) == 1 => {
                    span = span_of(it, last.shown.first().copied().flatten());
                    (Some(Lone { times: *it, tooltip: last.tooltip }), None, at)
                }
                _ => {
                    let near = told.as_ref().map_or(ordinals.start, |t| t.near);
                    (None, Some(ItemList::new(ordinals.clone(), near)), at)
                }
            }
        };
        let ends = self.ends_of(ask.track, &ordinals);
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
            clock,
            ends,
            seen: self.list_layout.changes(),
            ordinals,
            digits,
            span,
            last,
            lone,
            list,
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

    /// The first and the last of the items `ordinals` of `lane`, by the runs that hold them.
    fn ends_of(&mut self, lane: LaneTrack, ordinals: &Range<u64>) -> Option<(ItemRef, ItemRef)> {
        let by = (&self.request, &*self.shown.tracks);
        let mut at = |o: u64| self.list_layout.named(&self.store, by, (lane, &(o..o.saturating_add(1)))).pop();
        Some((at(ordinals.start)?, at(ordinals.end.checked_sub(1)?)?))
    }

    /// Takes the numbers the items of `p` have on their lane now, once the store changed.
    fn number_again(&mut self, p: &mut Pin) {
        let seen = self.list_layout.changes();
        let Some((first, last)) = p.ends.filter(|_| core::mem::replace(&mut p.seen, seen) != seen) else {
            return;
        };
        let by = (&self.request, &*self.shown.tracks);
        let mut at = |item: &ItemRef| self.list_layout.ordinal_of(&self.store, by, p.track, item);
        let (Some(first), Some(last)) = (at(&first), at(&last)) else {
            return;
        };
        let ordinals = first..last.saturating_add(1);
        if ordinals != p.ordinals {
            if let Some(list) = &mut p.list {
                list.number_again(ordinals.clone());
            }
            (p.ordinals, p.sought) = (ordinals, None);
        }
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
            self.number_again(p);
            let target = self.target_of(p, (a, axis, origin), view);
            p.gone = self.gone(p);
            if p.at.is_none() {
                p.at = Some(first_place(ctx.content_rect(), target.as_ref(), a.orientation));
            }
            let there = self.shown.tracks.get(p.track).is_some() && p.span().and_then(|s| self.on_view(p, s, view)).is_some();
            let cursor = view.cursor_moment().filter(|_| p.clock.key() == view.clock().key());
            let id = self.card_id(p.number);
            let ink = self.colours.get(&p.track).map_or(theme.colors.ink3, |hue| theme.colors.lane(hue.colour));
            let (track, run, digits, clock) = (p.track, p.run, p.digits, p.clock.clone());
            let mut read = |ordinals| {
                let tracks = &self.shown.tracks;
                // another run's items have ordinals of their own
                if tracks.get(track).map(|f| f.run) != run {
                    return Hovered::default();
                }
                self.list_layout.items(&self.store, (&self.request, tracks, &clock), (track, ordinals, digits))
            };
            let asked = show(ui, (id, theme, ink), (p, &mut read), (cursor, there));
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
                Some(Asked::GoTo(i)) => go = Some((p.number, i.or_else(|| p.sought.clone()))),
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
        self.bring_lane(p.track, a);
    }

    /// Scrolls the lanes to that of `track` where it is not wholly in view.
    pub(super) fn bring_lane(&mut self, track: LaneTrack, a: &Arrangement) {
        let Some(slot) = self.slot_of(track, a).filter(|s| !s.pinned) else {
            return;
        };
        // a lane wholly in view stays where it is
        if slot.body.intersect(&a.clip_of(slot)) != slot.body {
            self.set_lane_scroll(slot.across0);
        }
    }

    /// The clock of `p` where it is that of its lane's group, without a map to the view's.
    fn own_of(&self, p: &Pin) -> Option<&OwnClock> {
        self.shown.own_clock(&self.request, p.track).filter(|o| o.clock.key() == p.clock.key())
    }

    /// `span` of `p` on the view's clock; none where no map leads there and no group draws it beside the view's time.
    fn on_view(&self, p: &Pin, span: TickSpan, view: &ViewState) -> Option<TickSpan> {
        if let Some(own) = self.own_of(p) {
            return own.on_view(&self.request, span);
        }
        let to = view.clock().key();
        TickSpan::new(self.mapped(p, to, span.start())?, self.mapped(p, to, span.end())?)
    }

    /// Tick `t` of the clock of `p` on the clock `to`, by the maps of its run; none where none leads there.
    fn mapped(&self, p: &Pin, to: ClockKey, t: Tick) -> Option<Tick> {
        let from = p.clock.key();
        if from == to {
            return Some(t);
        }
        let graph = self.shown.tracks.clock_graph();
        let route = match p.run {
            Some(run) => graph.route_for(run, from, to),
            None => graph.route(from, to),
        };
        let route = route.ok()?;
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
        let (own, own_axis);
        let (axis, clock, span) = if let Some(o) = self.own_of(p) {
            (own, own_axis) = (o, o.axis(axis)?);
            (&own_axis, &own.clock, p.span()?)
        } else {
            (axis, view.clock(), self.on_view(p, p.span()?, view)?)
        };
        let from = axis.offset_of(clock, span.start())?;
        let to = axis.offset_of(clock, span.end())?;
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

    /// The middle of the band its first item, or the one sought, is drawn in, across from its lane's start.
    fn band_of(&self, p: &Pin) -> Option<f32> {
        let ordinal = p.sought.as_ref().map_or(p.ordinals.start, |l| l.ordinal);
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
        let run = p.run?;
        let evicted = self.store.evicted(run, p.track.track).into_iter().map(|e| (e.span, HoleKind::Evicted));
        let by_rules = self.store.dropped_by_rules(run, p.track.track).into_iter();
        let mut gone: Vec<(TickSpan, HoleKind)> = evicted.collect();
        gone.extend(by_rules.map(|h| (h.span, HoleKind::of(&HoleWhy::Dropped(h)))));
        // most runs drop nothing: no map is looked up for them
        if gone.is_empty() {
            return None;
        }
        let at = self.mapped(p, facts.clock, p.last?)?;
        let (_, kind) = gone.iter().find(|(s, _)| s.start() <= at && at < s.end())?;
        Some(Absence::Hole(*kind).word())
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
/// clicked in it. Keeps where it came to lie. `read` reads a group's items.
fn show(
    ui: &Ui,
    (id, theme, lane): (Id, &Theme, egui::Color32),
    (p, read): (&mut Pin, Read<'_>),
    (cursor, there): (Option<Moment>, bool),
) -> Option<Asked> {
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
            frame
                .show(ui, |ui| {
                    crate::theme::compact(ui);
                    contents(ui, (theme, lane), (p, read), (cursor, there, room))
                })
                .inner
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
    (p, read): (&mut Pin, Read<'_>),
    (cursor, there, room): (Option<Moment>, bool, f32),
) -> Option<Asked> {
    ui.style_mut().interaction.selectable_labels = true;
    let times = p.times(cursor);
    let times: Vec<Row<'_>> = times
        .iter()
        .map(|(name, value)| Row { heading: None, name, value, unit: "", mark: Mark::None })
        .collect();
    let fields: Vec<Row<'_>> = p.lone.iter().flat_map(|it| it.tooltip.items()).flat_map(|d| d.rows()).collect();
    let (title, mark) = p.title();

    let columns = Columns::of(ui, theme, [&times, &fields]);
    let rows = times.iter().chain(&fields).map(|r| columns.width(ui, theme, r));
    let list = p.list.as_mut().map(|l| l.width(ui, theme, &p.clock, read));
    let wanted = rows.chain(list).fold(title_width(ui, theme, &title), f32::max);
    let width = wanted.ceil().max(p.wide).clamp(LINES_PX_MIN, room);
    p.wide = width;
    ui.set_width(width);

    let asked = title_row(ui, (theme, lane), (&title, mark), (width, there));
    if asked == Some(TitlePick::Copy) {
        ui.ctx().copy_text(p.text(cursor, read));
    }
    if let Some(word) = p.gone {
        Card::new(ui, theme).note(word);
    }
    let height = ui.ctx().content_rect().height() * HEIGHT_SHARE_MAX;
    if let Some(read) = card::read_note(p.checked, p.unread) {
        Card::new(ui, theme).note(&read);
    }
    if let Some(list) = &mut p.list {
        let sought = p.sought.as_ref().map(|l| l.ordinal);
        let picked = list.show(ui, theme, ((width, height), sought, &p.clock), read);
        if picked.is_some() {
            return Some(Asked::GoTo(picked));
        }
    } else {
        ScrollArea::vertical().max_height(height).show(ui, |ui| {
            lines(ui, theme, &times, (&columns, width));
            lines(ui, theme, &fields, (&columns, width));
        });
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
    let mut grip = ui
        .interact(grip, ui.scope_id().with("title"), Sense::drag())
        .on_hover_and_drag_cursor(CursorIcon::Grab);
    grip.widget_info(|| WidgetInfo::labeled(Role::Label, true, title));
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
    let r = ui.interact(rect.expand2(vec2(TITLE_GAP_PX / 2.0, 0.0)), ui.scope_id().with(label), sense);
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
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
    let title = match &p.sought {
        Some(l) => l.title.clone(),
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
    use eventfull_time::{Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick, TickSpan};
    use eventfull_view::card::Mark;
    use eventfull_view::decode::Tooltip;
    use eventfull_view::events::Checked;
    use eventfull_view::group_digits;
    use eventfull_view::series::Digits;

    use super::items::{COPIED_ITEMS_MAX, ItemList};
    use super::{Lone, PINNED_CARDS_MAX, PastEdge, Pin, arrow, arrow_says, arrow_text, free_place, pin_line, plain};
    use crate::widget::hovered::Hovered;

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
        assert_eq!(
            pin.text(None, &mut |_| Hovered::default()),
            "config\nat\t0:00:03.400120\nrate\t4096000 Hz\noffset\t-12340.5e-9"
        );
    }

    /// The card of `count` items, a lone one at 3.4 s.
    fn pin(count: u64, tooltip: Tooltip) -> Pin {
        let rate = Rate::new(exact_units::Magnitude::ratio(1_000_000, 1));
        let at = Tick(3_400_120);
        let times = ItemTimes { ordinal: 0, start: at.0, end: at.0, flags: 0 };
        Pin {
            number: 0,
            track: LaneTrack::from(TrackId(1)),
            run: None,
            clock: Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "t".to_owned()).expect("a clock"),
            ordinals: 0..count,
            ends: None,
            seen: 0,
            digits: Digits::DEFAULT,
            span: TickSpan::new(at, at),
            last: Some(at),
            lone: (count == 1).then_some(Lone { times, tooltip }),
            list: (count > 1).then(|| ItemList::new(0..count, 0)),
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
        let text = pin.text(None, &mut |_| Hovered::default());
        assert!(text.starts_with("12345 items\n"), "{text:?}");
    }

    /// Copy counts the items past its limit, and says so of one that does not read.
    #[test]
    fn a_huge_group_s_copy_is_bounded() {
        let count = COPIED_ITEMS_MAX + 5;
        let text = pin(count, Tooltip::default()).text(None, &mut |_| Hovered::default());
        let lines: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(lines.len() as u64, COPIED_ITEMS_MAX + 1, "the items copied, and the rest");
        assert_eq!(lines.first(), Some(&"not readable"));
        assert_eq!(lines.last(), Some(&crate::card::rest_text(0, 5).as_str()));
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
