//! The card over a thing of the timeline that is not a lane's data (TL-55): a part of a head, a folded lane, a group, a
//! flag on the ruler, a marker, an end of the project. The painters leave where they put these; [Timeline::thing_card]
//! finds the one under the pointer once the frame is drawn. A lane's items and values have [the hover card](super::hover).

mod card;
mod heads;
mod keep;
mod ruler;

use egui::{Align2, Id, Order, Pos2, Rect, Ui, Vec2, pos2};
use eventfull_time::{FloatSecs, TickSpan};
use eventfull_view::arrange::Arrangement;
use eventfull_view::card_place::{CardAsk, Near, place};
use eventfull_view::{LayoutOwned, Orientation, TimeAxis, ViewState};

pub(super) use self::card::{Lead, ThingCard};
use super::Timeline;
use super::hover::{Input, repaint_after, secs};
use crate::card::value::{area_of, edge};
use crate::theme::Theme;
use crate::window::{self, Marker, WindowResponse};

/// A thing under the pointer.
struct Thing {
    /// Tells it from every other thing: a card keeps its size only while this stays.
    id: Id,
    /// What its card is placed at.
    near: Near,
    card: ThingCard,
}

/// The frame as drawn, which the things are found in.
#[derive(Clone, Copy)]
pub(super) struct Drawn<'a> {
    pub(super) origin: Pos2,
    pub(super) a: &'a Arrangement,
    pub(super) axis: &'a TimeAxis,
    pub(super) window: &'a WindowResponse,
    pub(super) markers: &'a [Marker<'a>],
    pub(super) view: &'a ViewState,
    pub(super) layout: &'a LayoutOwned,
}

/// The card, kept between frames.
#[derive(Default)]
pub(super) struct ThingPopup {
    /// The thing it is about; none while it is down.
    shown: Option<Thing>,
    /// Whether the next draw is the thing's first: that draw's size is not kept.
    first: bool,
    /// The wall time the card last took what it says.
    taken: FloatSecs,
    /// The wall time a thing was last under the pointer while the card was up.
    over: FloatSecs,
    /// The wall time the card was last put away: the pointer's rest counts from here.
    away: FloatSecs,
    /// The time the view showed last frame.
    stood: Option<TickSpan>,
    /// The pointer the card was placed at.
    at: Pos2,
    /// The largest the card's content has been for its thing, and the card's own size on screen.
    size: Vec2,
    outer: Vec2,
    /// Where the card was last drawn; none while it is down.
    rect: Option<Rect>,
}

impl ThingPopup {
    /// Shows the card of the thing `under` the pointer as egui's area `area`, a view lane's own words through `tip`. It
    /// opens once the pointer rests, goes from thing to thing at once, and is put away by a press, the wheel or a glide.
    /// Over one thing it changes at most every [card_update](crate::theme::Motion::card_update).
    fn frame(
        &mut self,
        (ui, area): (&Ui, Id),
        (theme, orientation, view): (&Theme, Orientation, &ViewState),
        under: Option<Thing>,
        tip: &dyn Fn(&str, &mut Ui),
    ) {
        let ctx = ui.ctx();
        let input = Input::read(ctx);
        let rest = FloatSecs::of(f64::from(ui.style().interaction.tooltip_delay));
        let visible = view.window().visible(view.clock()).ok();
        let moved = core::mem::replace(&mut self.stood, visible) != visible;
        if input.puts_away(moved) || view.gliding() || egui::Popup::is_any_open(ctx) {
            self.close();
            self.away = input.now;
            if under.is_some() {
                repaint_after(ctx, rest);
            }
            return;
        }
        match (under, input.pointer) {
            (Some(thing), Some(pointer)) => {
                let same = self.shown.as_ref().is_some_and(|s| s.id == thing.id);
                if self.shown.is_none() {
                    let rested = FloatSecs::of(input.rested.get().min((input.now - self.away).get()));
                    let wait = rest - rested;
                    if wait.get() > 0.0 {
                        repaint_after(ctx, wait);
                        return;
                    }
                }
                if !same {
                    (self.first, self.at, self.size, self.outer) = (true, pointer, Vec2::ZERO, Vec2::ZERO);
                }
                self.over = input.now;
                let left = secs(theme.motion.card_update) - (input.now - self.taken);
                if same && left.get() > 0.0 {
                    repaint_after(ctx, left);
                } else {
                    self.shown = Some(thing);
                    self.taken = input.now;
                }
            }
            _ if self.shown.is_some() => {
                let left = secs(theme.motion.hover_grace) - (input.now - self.over);
                if left.get() <= 0.0 {
                    self.close();
                    return;
                }
                repaint_after(ctx, left);
            }
            _ => return,
        }
        self.show(ui, area, (theme, orientation), tip);
    }

    fn close(&mut self) {
        (self.shown, self.rect) = (None, None);
        (self.size, self.outer) = (Vec2::ZERO, Vec2::ZERO);
    }

    /// Draws the card where [place] puts it.
    fn show(&mut self, ui: &Ui, area: Id, (theme, orientation): (&Theme, Orientation), tip: &dyn Fn(&str, &mut Ui)) {
        let Some(thing) = &self.shown else { return };
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        let placed = place(&CardAsk {
            window: area_of(screen),
            near: thing.near,
            pointer: (self.at.x, self.at.y),
            size: (self.outer.x, self.outer.y),
            orientation,
        });
        let ((left, x), (top, y)) = (edge(placed.x), edge(placed.y));
        let size = self.size;
        let r = egui::Area::new(area)
            .order(Order::Tooltip)
            .interactable(false)
            .fade_in(false)
            .pivot(Align2([left, top]))
            .fixed_pos(pos2(x, y))
            .constrain_to(screen)
            .show(ctx, |ui| {
                crate::card::frame(theme)
                    .shadow(ui.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_min_size(size);
                        crate::theme::compact(ui);
                        thing.card.draw(ui, theme, tip);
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

impl Timeline {
    /// Where the card over a head, a group, a flag of the ruler, a marker or an end of the project is on screen as last
    /// drawn (TL-55); none while it is down.
    pub fn thing_popup(&self) -> Option<Rect> {
        self.things.rect
    }

    /// The card over the thing under the pointer in the frame `drawn`; none while a lane's own card is up.
    pub(super) fn thing_card(&mut self, ui: &Ui, theme: &Theme, drawn: Drawn<'_>) {
        let under = window::hover_pos(ui).filter(|_| self.popup.rect().is_none()).and_then(|p| {
            self.head_thing(ui, theme, (p, drawn))
                .or_else(|| self.keep_thing(theme, drawn))
                .or_else(|| self.time_thing(ui, theme, (p, drawn)))
        });
        let area = self.id.key("thing-card");
        let Self { things, views, comments, .. } = self;
        let tip = |id: &str, ui: &mut Ui| views.head_tip(comments.as_ref(), id, ui, theme);
        things.frame((ui, area), (theme, drawn.a.orientation, drawn.view), under, &tip);
    }
}
