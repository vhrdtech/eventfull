//! The card under the pointer (TL-182): one popup that stays up while the pointer moves from one lane or item to the
//! next.
//!
//! It lies under its lane beside the pointer's column ([eventfull_view::card_place]). It stays still while the pointer
//! moves inside one item, and follows the column over a series, a heat map or a stretch where nothing happened.
//!
//! - It opens once the pointer rests over something for [Motion::card_rest](crate::theme::Motion::card_rest), at once by
//!   default; over content that moves, for [Motion::still](crate::theme::Motion::still).
//! - It never hides and shows again between neighbours: over nothing it keeps what it showed last for
//!   [Motion::hover_grace](crate::theme::Motion::hover_grace), then goes, or says that nothing happened there.
//! - A held button, a file dragged over the window ([in_hand]), the wheel, a key that moves the view and an open menu
//!   put it away at once, till the pointer rests anew, for [Motion::still](crate::theme::Motion::still) at least.
//! - Under a resting pointer, or one that moves over one mark, it changes at most every [Motion::card_update](crate::theme::Motion::card_update), and while
//!   the lanes scroll on it keeps its item until that leaves the window.
//!
//! - While the lanes' content moves, a moving pointer meets another mark in every frame: the card keeps its item until the
//!   pointer rests on others or leaves the lane (TL-206).
//!
//! Times are wall time, egui's input's; one repaint is asked for the end of each wait.
//!
//! An [egui::Area] on the tooltip layer in the theme's raised colour. It takes no hover from the lanes under it, except
//! one with the host's entries (TL-363): that one stays while the pointer is on it, and outlasts what the pointer passes
//! on its way there for the grace time. Its size only grows while one subject stays under the pointer, so a shorter value does not make
//! it jump; another lane or other items start it again at their own size.

use core::ops::Range;

use eventfull_store::ItemTimes;
use eventfull_store::LaneTrack;
use eventfull_time::{Clock, FloatSecs, Moment, Tick, TickSpan};
use eventfull_view::Orientation;
use eventfull_view::card::{CardClock, GroupCard, PairCard, PairTime};
use eventfull_view::card_place::{CardAsk, Near, place};
use eventfull_view::colour::LaneColour;
use eventfull_view::decode::Tooltip;
use eventfull_view::events::Checked;
use eventfull_view::lane_card::LaneCard;
use eventfull_view::no_data::NoDataCard;

use egui::{Align2, Id, Order, Pos2, Rect, Vec2, pos2};

use ve_theme::menu::LinkButton;

use crate::card::value::{area_of, edge};
use crate::card::{self, ItemsCard};
use crate::models::ModelProvider;
use crate::theme::{Motion, Theme};
use crate::widget::heads::{LaneAction, LaneActionChosen};
use crate::widget::hovered::ItemsSubject;
use crate::widget::list::OwnClock;
use crate::widget::pair::PairOver;
use crate::widget::turns::TurnCard;

/// What is under the pointer this frame.
pub(crate) enum Under<'a> {
    /// Nothing: time outside the project, a lane without a card.
    Nothing,
    /// Something whose card the layout has not read yet: the card shows what it showed while it is up.
    Pending,
    /// The items of an event lane's mark, read, which mark it is and which of its items the card tells.
    Items((ItemsSubject, Range<u64>), ItemsCard<'a>),
    /// What a lane of values holds at the pointer: its track and the card, its ticks on the scene's clock.
    /// How the thing it draws stands there, for the lane of an orientation (TL-390).
    Lane(LaneTrack, &'a LaneCard, Option<&'a TurnCard>),
    /// What a view lane's hit names (TL-202): the view's id, then the card's title and lines.
    View(&'a str, &'a crate::lane_view::ViewHit),
    /// A stretch of a lane without data (TL-325).
    NoData(&'a NoDataHit),
    /// What the host holds the item or the values against.
    Pair(&'a PairOver),
}

/// A stretch without data under the pointer: what its card says, its ticks on `clock`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NoDataHit {
    /// The lane.
    pub track: LaneTrack,
    /// What the card says.
    pub card: NoDataCard<'static>,
    /// The clock of the card's ticks: the track's, or the view's.
    pub clock: Clock,
    /// The stretch, by the ticks it lies between: the card is about one stretch wherever the pointer is on it.
    pub stretch: (Option<Tick>, Option<Tick>),
    /// No event is there: the card is about the point, so it follows the pointer, and an item's card outlasts it for the
    /// grace time.
    pub quiet: bool,
    /// The lane's colour; none for a lane without one.
    pub colour: Option<LaneColour>,
    /// The host's entries the card carries (TL-363).
    pub entries: Vec<LaneAction>,
}

impl Under<'_> {
    /// What a card of it is about; None where there is none to read.
    fn subject(&self) -> Option<Subject> {
        match self {
            Self::Nothing | Self::Pending => None,
            Self::Items((mark, _), _) => Some(Subject::Items(*mark)),
            Self::Lane(track, ..) => Some(Subject::Lane(*track)),
            Self::View(id, hit) => Some(Subject::View((*id).to_owned(), hit.title.clone())),
            Self::NoData(hit) => Some(Subject::NoData(hit.track, hit.card.title, hit.stretch)),
            Self::Pair(p) => Some(Subject::Pair(p.lane, p.item)),
        }
    }
}

/// Where the view stands this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stand {
    /// The ticks in the window.
    pub visible: Option<TickSpan>,
    /// How far the lanes are scrolled.
    pub scroll: f32,
}

/// The view a card shows over.
#[derive(Clone, Copy)]
pub(crate) struct Scene<'a> {
    pub theme: &'a Theme,
    /// The clock the times are on.
    pub clock: &'a Clock,
    /// The lane groups on clocks of their own, as laid out.
    pub own: &'a [OwnClock],
    /// What a point covers, the times' precision.
    pub point: Option<FloatSecs>,
    pub stand: Stand,
    /// Whether the window glides to where a person sent it.
    pub gliding: bool,
    /// Whether the lanes' content moves on screen, or stood for too short a time to count as still (TL-206).
    pub moving: bool,
}

/// The input of a frame that decides on the card.
pub(super) struct Input {
    pub(super) now: FloatSecs,
    pub(super) pointer: Option<Pos2>,
    /// How long the pointer has not moved.
    pub(super) rested: FloatSecs,
    /// A button is down, or went up in this frame.
    pressed: bool,
    /// A file is dragged over the window, or was dropped in this frame.
    dragged: bool,
    /// The wheel or a pinch turns.
    wheeled: bool,
    /// A key went down.
    key: bool,
}

/// Whether something is in the pointer's hand: a button held or let go of in this frame, or a file dragged over the
/// window. No card opens or stays then, and no lane dims (TL-206).
pub(super) fn in_hand(ctx: &egui::Context) -> bool {
    ctx.input(|i| pressed(i) || file_dragged(i))
}

/// Whether a button is held or was let go of in this frame.
fn pressed(i: &egui::InputState) -> bool {
    i.pointer.any_down() || i.pointer.any_released()
}

/// Whether a file from outside is dragged over the window or was dropped in this frame.
fn file_dragged(i: &egui::InputState) -> bool {
    !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty()
}

impl Input {
    pub(super) fn read(ctx: &egui::Context) -> Self {
        ctx.input(|i| Self {
            now: FloatSecs::of(i.time),
            pointer: i.pointer.hover_pos(),
            rested: FloatSecs::of(f64::from(i.pointer.time_since_last_movement())),
            pressed: pressed(i),
            dragged: file_dragged(i),
            wheeled: i.smooth_scroll_delta != Vec2::ZERO
                || i.events.iter().any(|e| matches!(e, egui::Event::MouseWheel { .. } | egui::Event::Zoom(_))),
            key: i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })),
        })
    }

    /// Whether a person put the card away: a press, the wheel, or a key in a frame whose view `moved`.
    pub(super) fn puts_away(&self, moved: bool) -> bool {
        self.pressed || self.dragged || self.wheeled || (moved && self.key)
    }
}

/// What the card is about: its size is kept only while this stays the same.
#[derive(Debug, PartialEq, Eq)]
enum Subject {
    Items(ItemsSubject),
    /// A lane of values, wherever the pointer is on it.
    Lane(LaneTrack),
    View(String, String),
    /// A lane's stretch without data: its title and the ticks it lies between.
    NoData(LaneTrack, &'static str, (Option<Tick>, Option<Tick>)),
    /// An item of a lane, or the lane's values, held against another.
    Pair(LaneTrack, Option<u64>),
}

/// The items of [ItemsCard], kept while the card is up.
#[derive(Debug)]
struct Items {
    /// The items it tells: all of the mark's, or those of a wide group at the pointer.
    lit: Range<u64>,
    /// The clock their ticks count where it is not the view's: their lane group's own.
    clock: Option<Box<Clock>>,
    cursor: Option<Moment>,
    count: u64,
    group: Option<GroupCard>,
    near: u64,
    items: Vec<ItemTimes>,
    shown: Vec<Option<Tick>>,
    tooltip: Tooltip,
    checked: Checked,
    unread: u32,
}

/// What the card shows: the last card something under the pointer gave.
#[derive(Debug, Default)]
enum Content {
    #[default]
    Empty,
    Items(Box<Items>),
    Lane(Box<LaneCard>, Option<TurnCard>),
    View {
        title: String,
        lines: Vec<String>,
    },
    NoData(Box<NoDataHit>),
    Pair(Box<PairCard>),
}

/// What a group's card tells: the pinned card takes it over.
#[derive(Debug, Clone)]
pub(super) struct Told {
    /// The items.
    pub(super) lit: Range<u64>,
    /// The item nearest the pointer.
    pub(super) near: u64,
    /// From the first item's start to the latest end.
    pub(super) time: Option<TickSpan>,
}

/// The card under the pointer, kept between frames.
#[derive(Debug, Default)]
pub(crate) struct HoverPopup {
    content: Content,
    /// What `content` is about.
    subject: Option<Subject>,
    /// Whether the next draw is the subject's first: that draw's size is not kept.
    first: bool,
    /// Whether the card is up.
    open: bool,
    /// The wall time something was last under the pointer while the card was up.
    over: FloatSecs,
    /// The wall time the card was last put away: the pointer's rest counts from here.
    away: FloatSecs,
    /// When and where the pointer took the content, and where the view stood.
    taken: Option<(FloatSecs, Pos2, Stand)>,
    /// Where the view stood last frame.
    stand: Option<Stand>,
    /// The pointer the card is placed beside.
    at: Pos2,
    /// The largest the card's content has been for its subject, and the card's own size on screen.
    size: Vec2,
    outer: Vec2,
    /// The lane the card is about, as drawn, and which way its time runs.
    lane: Option<(Rect, Orientation)>,
    /// Where the card was last drawn; None while it is down.
    rect: Option<Rect>,
}

impl HoverPopup {
    /// Where the card is on screen as last drawn; None while it is down.
    pub(crate) fn rect(&self) -> Option<Rect> {
        self.rect
    }

    /// What the card shows of the group `of`: its items told, the nearest of them, and when they are. None while it shows
    /// anything else.
    pub(super) fn told(&self, of: ItemsSubject) -> Option<Told> {
        let Content::Items(it) = &self.content else { return None };
        let group = it.group.as_ref().filter(|_| self.open && self.subject == Some(Subject::Items(of)))?;
        Some(Told { lit: it.lit.clone(), near: it.near, time: group.time })
    }

    /// Shows the card, egui's area `card`, over `area`, the timeline's response, for what is `under` the pointer in `lane`.
    /// A turned model on it is drawn by `models`. The host's entry clicked on it.
    pub(crate) fn frame(
        &mut self,
        (area, card, models): (&egui::Response, Id, Option<&mut dyn ModelProvider>),
        scene: Scene<'_>,
        (lane, under): (Option<(Rect, Orientation)>, Under<'_>),
    ) -> Option<LaneActionChosen> {
        let ctx = &area.ctx;
        let input = Input::read(ctx);
        let motion = &scene.theme.motion;
        let moved = self.stand.replace(scene.stand).is_some_and(|s| s != scene.stand);
        if !input.wheeled && !input.dragged && !scene.gliding && input.pointer.is_some_and(|p| self.takes(p)) {
            self.over = input.now;
            let chosen = self.show((ctx, card, models), scene);
            if chosen.is_some() {
                self.close();
                self.away = input.now;
            }
            return chosen;
        }
        // before the hover: a widget pressed takes it from the timeline
        if input.puts_away(moved) || scene.gliding || egui::Popup::is_any_open(ctx) {
            self.close();
            self.away = input.now;
            if input.pointer.is_some() {
                repaint_after(ctx, still(motion));
            }
            return None;
        }
        let Some(pointer) = input.pointer.filter(|_| area.hovered()) else {
            self.close();
            return None;
        };
        if !self.open {
            // opens over a card read, once the pointer has rested
            under.subject()?;
            let wait = self.wait(&input, scene);
            if wait.get() > 0.0 {
                repaint_after(ctx, wait);
                return None;
            }
            self.open = true;
        }
        let under = if self.passes(&under, input.now, motion.hover_grace) {
            Under::Nothing
        } else {
            under
        };
        let read = under.subject().is_some();
        if let Some(wait) = self.held(&under, (&input, pointer), scene) {
            self.over = input.now;
            // texts change rarely, to be read; a model turns with every frame
            if under.subject() == self.subject {
                self.take_turn(&under);
            }
            if wait.get() > 0.0 {
                repaint_after(ctx, wait);
            }
        } else if self.take(&under, pointer, scene.clock) {
            // what is not read yet leaves the card as and where it is
            if read {
                self.taken = Some((input.now, pointer, scene.stand));
                self.lane = lane.or(self.lane);
            }
            self.over = input.now;
        } else {
            let left = secs(motion.hover_grace) - (input.now - self.over);
            if left.get() <= 0.0 {
                self.close();
                return None;
            }
            repaint_after(ctx, left);
        }
        self.show((ctx, card, models), scene)
    }

    /// Shows the card for what is `under` the point `at` in `lane`, wherever the pointer is.
    pub(crate) fn stand_at(
        &mut self,
        on: (&egui::Context, Id, Option<&mut dyn ModelProvider>),
        scene: Scene<'_>,
        (lane, at): ((Rect, Orientation), Pos2),
        under: &Under<'_>,
    ) {
        self.open = true;
        if let Some(subject) = under.subject() {
            self.take_subject(subject);
        }
        (self.lane, self.at) = (Some(lane), at);
        self.take_content(under, scene.clock);
        self.show(on, scene);
    }

    /// Takes the card down.
    pub(crate) fn put_away(&mut self) {
        if self.open {
            self.close();
        }
    }

    /// The host's entries on the card.
    fn entries(&self) -> &[LaneAction] {
        match &self.content {
            Content::NoData(hit) => &hit.entries,
            _ => &[],
        }
    }

    /// Whether the card, one with entries, is up at `p`: the pointer is on it, not on the lanes under it.
    fn takes(&self, p: Pos2) -> bool {
        self.open && !self.entries().is_empty() && self.rect.is_some_and(|r| r.contains(p))
    }

    /// How long until the card may open: the pointer rests for the card's rest time, longer where the content moves or the
    /// card was just put away. Zero or less once it may.
    fn wait(&self, input: &Input, scene: Scene<'_>) -> FloatSecs {
        let motion = &scene.theme.motion;
        let rested = secs(motion.card_rest) - input.rested;
        let since = if scene.moving { self.rested(input) } else { input.now - self.away };
        let still = still(motion) - since;
        if rested.get() > still.get() { rested } else { still }
    }

    /// How long the pointer has rested since it moved and since the card was put away.
    fn rested(&self, input: &Input) -> FloatSecs {
        let away = input.now - self.away;
        if away.get() < input.rested.get() { away } else { input.rested }
    }

    /// Whether the pointer only passes what is `under` it, a quiet stretch on its way to the next item or anything on its
    /// way to the entries of the card: what the card shows then stays for the `grace` time.
    fn passes(&self, under: &Under<'_>, now: FloatSecs, grace: core::time::Duration) -> bool {
        (matches!(under, Under::NoData(hit) if hit.quiet) || !self.entries().is_empty())
            && self.subject.is_some()
            && under.subject() != self.subject
            && (now - self.over).get() < secs(grace).get()
    }

    /// Whether the card keeps its content under a pointer at rest, or over marks that slide past, whatever is `under` it
    /// now, and for how long at most; zero for as long as nothing else changes.
    fn held(&self, under: &Under<'_>, (input, pointer): (&Input, Pos2), scene: Scene<'_>) -> Option<FloatSecs> {
        let (at, from, stand) = self.taken?;
        let subject = under.subject();
        if from != pointer {
            // over one group its numbers change as rarely as under a pointer at rest: they can be read (TL-55)
            if matches!(self.subject, Some(Subject::Items(_))) && subject == self.subject {
                let left = secs(scene.theme.motion.card_update) - (input.now - at);
                return (left.get() > 0.0).then_some(left);
            }
            // marks slide past a pointer that moves too: none of them is what it went to
            let left = still(&scene.theme.motion) - self.rested(input);
            let on_lane = self.lane.is_some_and(|(r, _)| r.contains(pointer));
            let slides = scene.moving && on_lane && subject != self.subject && matches!(self.subject, Some(Subject::Items(_)));
            return (slides && left.get() > 0.0 && self.item_in(scene)).then_some(left);
        }
        if subject.is_some() && subject == self.subject {
            let left = secs(scene.theme.motion.card_update) - (input.now - at);
            return (left.get() > 0.0).then_some(left);
        }
        // the lanes scrolled on under the pointer: the card keeps its item while that is in the window
        (stand != scene.stand && self.item_in(scene)).then_some(FloatSecs::of(0.0))
    }

    /// Whether the item or the group the card is about is in the window of `scene`.
    fn item_in(&self, scene: Scene<'_>) -> bool {
        let own = match &self.content {
            Content::Items(it) => it.clock.as_deref(),
            _ => None,
        };
        let visible = match own {
            Some(on) => {
                let own = scene.own.iter().find(|o| o.clock.key() == on.key());
                own.and_then(|o| o.window.visible(&o.clock).ok())
            }
            None => scene.stand.visible,
        };
        let Some(visible) = visible else { return false };
        if let Content::Pair(p) = &self.content
            && let PairTime::Item(t) = p.time
        {
            return t.start() < visible.end() && t.end() >= visible.start();
        }
        let Content::Items(it) = &self.content else { return false };
        if let Some(span) = it.group.as_ref().and_then(|g| g.whole.as_ref().map_or(g.time, |w| w.time)) {
            return span.start() < visible.end() && span.end() >= visible.start();
        }
        let shown = it.shown.iter().copied().chain(core::iter::repeat(None));
        it.items.iter().zip(shown).any(|(i, at)| {
            let start = at.unwrap_or(Tick(i.start));
            start < visible.end() && Tick(i.end).max(start) >= visible.start()
        })
    }

    /// Takes what is `under` the `pointer` as the content; false where there is nothing. What is not read yet leaves the
    /// content as it is.
    fn take(&mut self, under: &Under<'_>, pointer: Pos2, view: &Clock) -> bool {
        let subject = under.subject();
        let follows = match under {
            Under::Lane(..) | Under::Pair(PairOver { item: None, .. }) => true,
            Under::NoData(hit) => hit.quiet,
            _ => false,
        };
        if let Some(subject) = subject
            && (self.take_subject(subject) || follows)
        {
            self.at = pointer;
        }
        self.take_content(under, view);
        !matches!(under, Under::Nothing)
    }

    /// Takes what `under` shows as the content, copying only what changed; `view` is the view's clock.
    fn take_content(&mut self, under: &Under<'_>, view: &Clock) {
        match under {
            Under::Nothing | Under::Pending => {}
            Under::Items((_, lit), card) => self.take_items(lit, card, view),
            Under::Lane(_, card, turn) => {
                if !matches!(&self.content, Content::Lane(kept, _) if **kept == **card) {
                    self.content = Content::Lane(Box::new((*card).clone()), turn.cloned());
                }
                self.take_turn(under);
            }
            Under::View(_, hit) => {
                if !matches!(&self.content, Content::View { title, lines } if *title == hit.title && *lines == hit.lines) {
                    self.content = Content::View { title: hit.title.clone(), lines: hit.lines.clone() };
                }
            }
            Under::NoData(hit) => {
                if !matches!(&self.content, Content::NoData(kept) if **kept == **hit) {
                    self.content = Content::NoData(Box::new((*hit).clone()));
                }
            }
            Under::Pair(p) => {
                if !matches!(&self.content, Content::Pair(kept) if **kept == p.card) {
                    self.content = Content::Pair(Box::new(p.card.clone()));
                }
            }
        }
    }

    /// Takes the turn of the lane `under` the pointer alone: the card's texts stay.
    fn take_turn(&mut self, under: &Under<'_>) {
        if let (Content::Lane(_, kept), Under::Lane(_, _, turn)) = (&mut self.content, under)
            && kept.as_ref() != *turn
        {
            *kept = turn.cloned();
        }
    }

    /// Forgets the card's size when `subject` is not what it was about; whether it is not.
    fn take_subject(&mut self, subject: Subject) -> bool {
        let new = self.subject.as_ref() != Some(&subject);
        if new {
            self.subject = Some(subject);
            self.first = true;
            self.size = Vec2::ZERO;
            self.outer = Vec2::ZERO;
        }
        new
    }

    /// Takes `card` as the content, copying only what changed; `view` is the view's clock.
    fn take_items(&mut self, lit: &Range<u64>, card: &ItemsCard<'_>, view: &Clock) {
        if !matches!(self.content, Content::Items(_)) {
            self.content = Content::Items(Box::new(Items {
                lit: 0..0,
                clock: None,
                cursor: None,
                count: 0,
                group: None,
                near: 0,
                items: Vec::new(),
                shown: Vec::new(),
                tooltip: Tooltip::default(),
                checked: card.checked,
                unread: 0,
            }));
        }
        let Content::Items(it) = &mut self.content else { return };
        it.lit.clone_from(lit);
        let own = Some(card.clock).filter(|c| c.key() != view.key());
        if it.clock.as_deref() != own {
            it.clock = own.cloned().map(Box::new);
        }
        (it.cursor, it.count, it.near) = (card.cursor, card.count, card.near);
        if it.group.as_ref() != card.group {
            it.group = card.group.cloned();
        }
        it.items.clear();
        it.items.extend_from_slice(card.items);
        it.shown.clear();
        it.shown.extend_from_slice(card.shown);
        if it.tooltip != *card.tooltip {
            it.tooltip.clone_from(card.tooltip);
        }
        (it.checked, it.unread) = (card.checked, card.unread);
    }

    /// Takes the card down: the next one opens after the rest delay, at its own size.
    fn close(&mut self) {
        self.open = false;
        self.subject = None;
        self.taken = None;
        self.rect = None;
        self.size = Vec2::ZERO;
        self.outer = Vec2::ZERO;
    }

    /// Draws the card where [place] puts it; the host's entry clicked on it.
    fn show(
        &mut self,
        (ctx, card, models): (&egui::Context, Id, Option<&mut dyn ModelProvider>),
        Scene { theme, clock, point, .. }: Scene<'_>,
    ) -> Option<LaneActionChosen> {
        let (lane, orientation) = self.lane?;
        let screen = ctx.content_rect();
        let placed = place(&CardAsk {
            window: area_of(screen),
            near: Near::Lane(area_of(lane)),
            pointer: (self.at.x, self.at.y),
            size: (self.outer.x, self.outer.y),
            orientation,
        });
        let ((left, x), (top, y)) = (edge(placed.x), edge(placed.y));
        let (pivot, at) = (Align2([left, top]), pos2(x, y));
        let size = self.size;
        let content = &self.content;
        let r = egui::Area::new(card)
            .order(Order::Tooltip)
            .interactable(!self.entries().is_empty())
            .fade_in(false)
            .pivot(pivot)
            .fixed_pos(at)
            .constrain_to(screen)
            .show(ctx, |ui| {
                // egui's popup shadow under the card's own frame
                card::frame(theme)
                    .shadow(ui.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_min_size(size);
                        crate::theme::compact(ui);
                        let chosen = draw(ui, (theme, clock, point), content, models);
                        (ui.min_rect().size(), chosen)
                    })
                    .inner
            });
        let (inner, chosen) = r.inner;
        if core::mem::take(&mut self.first) {
            ctx.request_repaint();
        } else {
            self.size = self.size.max(inner);
        }
        self.outer = self.outer.max(r.response.rect.size());
        self.rect = Some(r.response.rect);
        chosen
    }
}

/// `d` in seconds.
pub(super) fn secs(d: core::time::Duration) -> FloatSecs {
    FloatSecs::of(d.as_secs_f64())
}

/// How long the pointer rests before a card opens over content that moves, or anew once it was put away.
fn still(motion: &Motion) -> FloatSecs {
    secs(motion.card_rest.max(motion.still))
}

/// Asks `ctx` to repaint after `wait`, under a second, in egui's f32 seconds.
#[expect(clippy::cast_possible_truncation, reason = "a wait of under a second")]
pub(super) fn repaint_after(ctx: &egui::Context, wait: FloatSecs) {
    ctx.request_repaint_after_secs(wait.get() as f32);
}

/// Draws `content` in the card, a turned model by `models`; the host's entry clicked there.
fn draw(
    ui: &mut egui::Ui,
    (theme, clock, point): (&Theme, &Clock, Option<FloatSecs>),
    content: &Content,
    models: Option<&mut dyn ModelProvider>,
) -> Option<LaneActionChosen> {
    match content {
        Content::Empty => {}
        Content::Items(it) => {
            let card = ItemsCard {
                clock: it.clock.as_deref().unwrap_or(clock),
                cursor: it.cursor,
                point,
                count: it.count,
                group: it.group.as_ref(),
                near: it.near,
                items: &it.items,
                shown: &it.shown,
                tooltip: &it.tooltip,
                checked: it.checked,
                unread: it.unread,
            };
            card::items(ui, theme, &card);
        }
        Content::Lane(card, turn) => {
            let clock = turn.as_ref().and_then(|t| t.clock.as_deref()).unwrap_or(clock);
            card::lane::lane_turned(ui, theme, (card, turn.as_ref()), CardClock { clock, point }, models);
        }
        Content::View { title, lines } => {
            let mut c = card::Card::new(ui, theme);
            c.title(title, eventfull_view::card::Mark::None, "");
            for l in lines {
                c.line(l);
            }
        }
        Content::NoData(hit) => {
            let on = CardClock { clock: &hit.clock, point };
            let colour = hit.colour.map_or(theme.colors.ink2, |c| theme.colors.lane(c));
            card::no_data(ui, theme, &hit.card, (on, colour));
            return entries(ui, hit);
        }
        Content::Pair(p) => card::pair(ui, theme, p, CardClock { clock, point }),
    }
    None
}

/// The host's entries of `hit` as buttons, those that cannot be used disabled with why; the one clicked.
fn entries(ui: &mut egui::Ui, hit: &NoDataHit) -> Option<LaneActionChosen> {
    let mut chosen = None;
    for entry in &hit.entries {
        let button = LinkButton::new(entry.label.as_str())
            .tooltip(entry.hover.as_str())
            .disabled_because(entry.off.as_deref());
        if ui.add(button).clicked() {
            chosen = Some(LaneActionChosen { track: hit.track, id: entry.id.clone() });
        }
    }
    chosen
}
