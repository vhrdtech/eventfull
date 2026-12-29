//! The card of a value in a chart (AX-2): what the pointer is over, with its numbers, beside the pointer's column.
//!
//! It is one of the quick cards ([super::quick]) without a time. It moves with what it is about and not with the
//! pointer, so it stands still while the pointer crosses a bar.

use egui::{Align, Align2, AreaState, Id, LayerId, Order, Pos2, Rect, Ui, pos2};
use eventfull_view::Orientation;
use eventfull_view::arrange::Area;
use eventfull_view::card::{KeyValue, Row};
use eventfull_view::card_place::{CardAsk, Held, Near, place};

use super::{Quick, frame, with_unit};
use crate::theme::Theme;

/// What the card of a value says.
#[derive(Debug, Clone, Copy)]
pub struct ValueCard<'a> {
    /// What it is.
    pub title: &'a str,
    /// The value at the title's right.
    pub key: Option<KeyValue<'a>>,
    /// Its numbers: [CARD_FIELDS_MAX](eventfull_view::card::CARD_FIELDS_MAX) of them read at a glance.
    pub fields: &'a [Row<'a>],
}

impl ValueCard<'_> {
    /// Shows the card this frame as egui's area `id`, about the column at `about` of the chart's `plot`.
    ///
    /// It stays in `chart`, outside the plot where that has room, and takes no input. It opens once the pointer rests
    /// for [card_rest](crate::theme::Motion::card_rest).
    pub fn show(&self, ui: &Ui, (id, theme): (Id, &Theme), (chart, plot): (Rect, Rect), about: Pos2) {
        let ctx = ui.ctx();
        let is_open = ctx.memory(|m| m.areas().visible_last_frame(&LayerId::new(Order::Tooltip, id)));
        let wait = theme.motion.card_rest.as_secs_f32() - ui.input(|i| i.pointer.time_since_last_movement());
        if !is_open && wait > 0.0 {
            ctx.request_repaint_after_secs(wait);
            return;
        }
        // egui keeps the size from the frame before, and hides the first one
        let size = AreaState::load(ctx, id).and_then(|state| state.size).unwrap_or_default();
        let placed = place(&CardAsk {
            window: area_of(chart),
            near: Near::Lane(area_of(plot)),
            pointer: (about.x, about.y),
            size: (size.x, size.y),
            orientation: Orientation::Horizontal,
        });
        let ((left, x), (top, y)) = (edge(placed.x), edge(placed.y));
        egui::Area::new(id)
            .order(Order::Tooltip)
            .interactable(false)
            .fade_in(false)
            .pivot(Align2([left, top]))
            .fixed_pos(pos2(x, y))
            .constrain_to(ctx.content_rect())
            .show(ctx, |ui| {
                frame(theme).shadow(ui.style().visuals.popup_shadow).show(ui, |ui| {
                    crate::theme::compact(ui);
                    Quick::show(ui, theme, |card| {
                        let key = self.key.map(|KeyValue { value, unit, tone }| (with_unit(value, unit), tone));
                        card.title(self.title, key, |_, _| {});
                        card.fields(self.fields);
                    });
                });
            });
    }
}

/// `r` as the view model's area.
pub(crate) fn area_of(r: Rect) -> Area {
    Area::new(r.min.x, r.min.y, r.max.x, r.max.y)
}

/// The edge of the card that `held` holds, and where.
pub(crate) fn edge(held: Held) -> (Align, f32) {
    match held {
        Held::Start(at) => (Align::Min, at),
        Held::End(at) => (Align::Max, at),
    }
}
