//! The card under the pointer (TL-182): one popup that stays up while the pointer moves from one lane or item to the
//! next.
//!
//! It lies under its lane beside the pointer's column ([eventfull_view::card_place]), and its content changes in place; it never hides and shows again between neighbours. It
//! opens once the pointer rests over something for the context's tooltip delay (the timeline's is
//! [TOOLTIP_DELAY](crate::theme::TOOLTIP_DELAY)), and goes when the pointer leaves the timeline, presses, or rests
//! over nothing for [Motion::hover_grace](crate::theme::Motion::hover_grace) of wall time: the time of egui's
//! input. While the grace time runs, the card keeps what it showed last; one repaint is asked for its end.
//!
//! An [egui::Area] on the tooltip layer in the theme's raised colour, never interactable, so it takes no hover from
//! the lanes under it. Its size only grows while one subject stays under the pointer, so a shorter value does not make
//! it jump; another lane or other items start it again at their own size.

use std::time::Duration;

use eventfull_store::ItemTimes;
use eventfull_store::LaneTrack;
use eventfull_time::{Clock, FloatSecs, Tick};
use eventfull_view::Orientation;
use eventfull_view::arrange::Area;
use eventfull_view::card_place::{CardAsk, Held, Near, place};
use eventfull_view::decode::Tooltip;
use eventfull_view::events::Checked;

use egui::{Align, Align2, Id, Order, Pos2, Rect, Stroke, Vec2, pos2};

use crate::card::{self, ItemsCard};
use crate::theme::Theme;
use crate::widget::list::ItemsSubject;

/// What is under the pointer this frame.
pub(crate) enum Under<'a, 'v> {
    /// Nothing: a gap, an empty stretch of a lane, a lane without a card.
    Nothing,
    /// Something whose card the layout has not read yet: the card shows what it showed while it is up.
    Pending,
    /// The items of an event lane's mark, read, and which mark it is.
    Items(ItemsSubject, ItemsCard<'a>),
    /// A series lane's values at the pointer: its track, the time there, then each channel's value.
    Values(LaneTrack, &'a str, &'a mut dyn Iterator<Item = &'v str>),
    /// What a view lane's hit names (TL-202): the view's id, then the card's title and lines.
    View(&'a str, &'a crate::lane_view::ViewHit),
}

/// What the card is about: its size is kept only while this stays the same.
#[derive(Debug, PartialEq, Eq)]
enum Subject {
    Items(ItemsSubject),
    Values(LaneTrack),
    View(String, String),
}

/// The items of [ItemsCard], kept while the card is up.
#[derive(Debug)]
struct Items {
    count: u64,
    before: u64,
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
    Items(Items),
    Values {
        time: String,
        values: Vec<String>,
    },
    View {
        title: String,
        lines: Vec<String>,
    },
}

/// The card under the pointer, kept between frames.
#[derive(Debug, Default)]
pub(crate) struct HoverPopup {
    content: Content,
    /// What `content` is about.
    subject: Option<Subject>,
    /// Whether the next draw is the subject's first: egui lays its grids out in the last card's column widths, so that
    /// draw's size is not kept.
    first: bool,
    /// Whether the card is up.
    open: bool,
    /// The wall time something was last under the pointer while the card was up.
    over: FloatSecs,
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

    /// Shows the card, egui's area `card`, over `area`, the timeline's response, for what is `under` the pointer, its times on `clock`.
    pub(crate) fn frame(
        &mut self,
        (area, card): (&egui::Response, Id),
        (theme, clock, point): (&Theme, &Clock, Option<FloatSecs>),
        (lane, under): (Option<(Rect, Orientation)>, Under<'_, '_>),
    ) {
        let ctx = &area.ctx;
        let (now, pointer, rested, pressed) = ctx.input(|i| {
            let p = &i.pointer;
            let clicked_last = p.time_since_last_click() < p.time_since_last_movement() + CLICK_SLACK.as_secs_f32();
            let rested = FloatSecs::of(f64::from(p.time_since_last_movement()));
            (FloatSecs::of(i.time), p.hover_pos(), rested, p.any_down() || clicked_last)
        });
        let over = area.hovered() && !pressed && !egui::Popup::is_any_open(ctx);
        let Some(pointer) = pointer.filter(|_| over) else {
            self.close();
            return;
        };
        let read = matches!(under, Under::Items(..) | Under::Values(..) | Under::View(..));
        let something = match under {
            Under::Nothing => false,
            Under::Pending => true,
            Under::Items(mark, card) => {
                self.take_subject(Subject::Items(mark));
                self.take_items(&card);
                true
            }
            Under::Values(track, time, values) => {
                self.take_subject(Subject::Values(track));
                self.take_values(time, values);
                true
            }
            Under::View(id, hit) => {
                self.take_subject(Subject::View(id.to_owned(), hit.title.clone()));
                if !matches!(&self.content, Content::View { title, lines } if *title == hit.title && *lines == hit.lines) {
                    self.content = Content::View { title: hit.title.clone(), lines: hit.lines.clone() };
                }
                true
            }
        };
        if something {
            self.over = now;
            self.lane = lane.or(self.lane);
        }
        if !self.open {
            // opens over a card read, once the pointer has rested
            if !read {
                return;
            }
            let wait = FloatSecs::of(f64::from(ctx.global_style().interaction.tooltip_delay)) - rested;
            if wait.get() > 0.0 {
                repaint_after(ctx, wait);
                return;
            }
            self.open = true;
        } else if !something {
            let left = FloatSecs::of(theme.motion.hover_grace.as_secs_f64()) - (now - self.over);
            if left.get() <= 0.0 {
                self.close();
                return;
            }
            repaint_after(ctx, left);
        }
        self.show((ctx, card), (theme, clock, point), pointer);
    }

    /// Forgets the card's size when `subject` is not what it was about.
    fn take_subject(&mut self, subject: Subject) {
        if self.subject.as_ref() != Some(&subject) {
            self.subject = Some(subject);
            self.first = true;
            self.size = Vec2::ZERO;
            self.outer = Vec2::ZERO;
        }
    }

    /// Takes `card` as the content, copying only what changed.
    fn take_items(&mut self, card: &ItemsCard<'_>) {
        if !matches!(self.content, Content::Items(_)) {
            self.content = Content::Items(Items {
                count: 0,
                before: 0,
                items: Vec::new(),
                shown: Vec::new(),
                tooltip: Tooltip::default(),
                checked: card.checked,
                unread: 0,
            });
        }
        let Content::Items(it) = &mut self.content else { return };
        (it.count, it.before) = (card.count, card.before);
        it.items.clear();
        it.items.extend_from_slice(card.items);
        it.shown.clear();
        it.shown.extend_from_slice(card.shown);
        if it.tooltip != *card.tooltip {
            it.tooltip.clone_from(card.tooltip);
        }
        (it.checked, it.unread) = (card.checked, card.unread);
    }

    /// Takes the series values as the content, in the room the last ones left.
    fn take_values(&mut self, at: &str, from: &mut dyn Iterator<Item = &str>) {
        if !matches!(self.content, Content::Values { .. }) {
            self.content = Content::Values { time: String::new(), values: Vec::new() };
        }
        let Content::Values { time, values } = &mut self.content else {
            return;
        };
        time.clear();
        time.push_str(at);
        let mut n = 0;
        for v in from {
            match values.get_mut(n) {
                Some(s) => {
                    s.clear();
                    s.push_str(v);
                }
                None => values.push(v.to_owned()),
            }
            n += 1;
        }
        values.truncate(n);
    }

    /// Takes the card down: the next one opens after the rest delay, at its own size.
    fn close(&mut self) {
        self.open = false;
        self.subject = None;
        self.rect = None;
        self.size = Vec2::ZERO;
        self.outer = Vec2::ZERO;
    }

    /// Draws the card where [place] puts it for `pointer`.
    fn show(&mut self, (ctx, card): (&egui::Context, Id), (theme, clock, point): (&Theme, &Clock, Option<FloatSecs>), pointer: Pos2) {
        let Some((lane, orientation)) = self.lane else { return };
        let screen = ctx.content_rect();
        let placed = place(&CardAsk {
            window: area_of(screen),
            near: Near::Lane(area_of(lane)),
            pointer: (pointer.x, pointer.y),
            size: (self.outer.x, self.outer.y),
            orientation,
        });
        let ((left, x), (top, y)) = (edge(placed.x), edge(placed.y));
        let (pivot, at) = (Align2([left, top]), pos2(x, y));
        let size = self.size;
        let content = &self.content;
        let r = egui::Area::new(card)
            .order(Order::Tooltip)
            .interactable(false)
            .pivot(pivot)
            .fixed_pos(at)
            .constrain_to(screen)
            .show(ctx, |ui| {
                // egui's popup margins and shadow, in the theme's colours: the card's text is in the theme's ink
                egui::Frame::popup(ui.style())
                    .fill(theme.colors.raised)
                    .stroke(Stroke::new(theme.sizes.hairline_px, theme.colors.line))
                    .corner_radius(theme.sizes.corner_px)
                    .show(ui, |ui| {
                        ui.set_min_size(size);
                        draw(ui, (theme, clock, point), content);
                        ui.min_rect().size()
                    })
                    .inner
            });
        if core::mem::take(&mut self.first) {
            ctx.request_repaint();
        } else {
            self.size = self.size.max(r.inner);
        }
        self.outer = self.outer.max(r.response.rect.size());
        self.rect = Some(r.response.rect);
    }
}

/// How soon after a click the pointer may still move a little without the click hiding the card: egui's own slack for
/// a tooltip.
const CLICK_SLACK: Duration = Duration::from_millis(100);

/// `r` as the view model's area.
fn area_of(r: Rect) -> Area {
    Area::new(r.min.x, r.min.y, r.max.x, r.max.y)
}

/// The edge of the card that `held` holds, and where.
fn edge(held: Held) -> (Align, f32) {
    match held {
        Held::Start(at) => (Align::Min, at),
        Held::End(at) => (Align::Max, at),
    }
}

/// Asks `ctx` to repaint after `wait`, under a second, in egui's f32 seconds.
#[expect(clippy::cast_possible_truncation, reason = "a wait of under a second")]
fn repaint_after(ctx: &egui::Context, wait: FloatSecs) {
    ctx.request_repaint_after_secs(wait.get() as f32);
}

/// Draws `content` in the card.
fn draw(ui: &mut egui::Ui, (theme, clock, point): (&Theme, &Clock, Option<FloatSecs>), content: &Content) {
    match content {
        Content::Empty => {}
        Content::Items(it) => {
            let card = ItemsCard {
                clock,
                point,
                count: it.count,
                before: it.before,
                items: &it.items,
                shown: &it.shown,
                tooltip: &it.tooltip,
                checked: it.checked,
                unread: it.unread,
            };
            card::items(ui, theme, &card);
        }
        Content::Values { time, values } => card::values(ui, theme, time, values.iter().map(String::as_str)),
        Content::View { title, lines } => {
            let mut c = card::Card::new(ui, theme);
            c.title(title, eventfull_view::card::Mark::None, "");
            for l in lines {
                c.line(l);
            }
        }
    }
}
