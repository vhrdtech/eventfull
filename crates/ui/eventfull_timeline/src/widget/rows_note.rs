//! The line under the last lane while the layout names tracks that count rows and no time (DATA-2): which they are and
//! [ROWS_NOT_TIME], once for all of them. A click lists their names. It stands before the hidden lanes' line, over the
//! empty room beside the heads too, where the sentence is read whole; with time down it is as wide as that line, and the
//! list says the sentence whole.

use egui::{Align2, Pos2, Rect, Ui, UiBuilder, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::arrange::{Arrangement, HiddenRoom};
use eventfull_view::lanes::ROWS_NOT_TIME;

use super::hidden::{DOWN_PX, MENU_PX, PAD_PX, row};
use crate::cut;
use crate::theme::Theme;
use crate::window;

/// The tracks of rows the layout names.
#[derive(Debug, Default)]
pub(super) struct RowsNote {
    /// Their names in lane order; no line while there is none.
    names: Vec<String>,
}

impl RowsNote {
    /// Takes the tracks named `names` from now on.
    pub(super) fn follow(&mut self, names: Vec<String>) {
        self.names = names;
    }

    /// `hidden`, the room of the hidden lanes, with the room of this line before it.
    pub(super) fn with(&self, hidden: HiddenRoom, theme: &Theme, o: Orientation) -> HiddenRoom {
        HiddenRoom { line: hidden.line + self.across(theme, o), ..hidden }
    }

    /// Points across the line takes.
    fn across(&self, theme: &Theme, o: Orientation) -> f32 {
        match o {
            _ if self.names.is_empty() => 0.0,
            Orientation::Horizontal => theme.sizes.lane_small_px,
            Orientation::Vertical => DOWN_PX,
        }
    }

    /// Draws the line of `a` at `origin` with its list. Gives the place left for the hidden lanes.
    pub(super) fn frame(&self, ui: &mut Ui, theme: &Theme, (origin, a): (Pos2, &Arrangement)) -> Rect {
        let place = window::rect(origin, a.hidden);
        let across = self.across(theme, a.orientation);
        let heads = window::rect(origin, a.heads);
        let (line, rest, clip) = match a.orientation {
            Orientation::Horizontal => {
                let (line, rest) = place.split_top_bottom_at_y(place.top() + across);
                (line, rest, heads.union(window::rect(origin, a.body)))
            }
            Orientation::Vertical => {
                let (line, rest) = place.split_left_right_at_x(place.left() + across);
                (line, rest, heads)
            }
        };
        if !self.names.is_empty() && line.intersect(clip).is_positive() {
            self.line(ui, theme, (line, clip), a.orientation);
        }
        rest
    }

    /// The line at `place`, cut to `clip`.
    fn line(&self, ui: &mut Ui, theme: &Theme, (place, clip): (Rect, Rect), o: Orientation) {
        let text = self.text();
        let right = match o {
            Orientation::Horizontal => clip.right(),
            Orientation::Vertical => place.right(),
        };
        let font = theme.label_font();
        let (shown, _) = cut::fit(ui.painter(), &text, &font, right - place.left() - 2.0 * PAD_PX);
        let long = ui.painter().layout_no_wrap(shown.clone(), font.clone(), theme.colors.ink3).size().x + 2.0 * PAD_PX;
        let size = match o {
            Orientation::Horizontal => vec2(long.max(place.width()), place.height()),
            Orientation::Vertical => vec2(place.width(), theme.sizes.lane_small_px.min(place.height())),
        };
        let r = Rect::from_min_size(place.min, size);
        ui.scope_builder(UiBuilder::new().id_salt("eventfull-rows-note").max_rect(r), |ui| {
            ui.set_clip_rect(clip.intersect(ui.clip_rect()));
            // the grid of the lanes' bodies runs on under it
            ui.painter().rect_filled(r, 0.0, theme.colors.bg);
            ui.painter().rect_filled(r, 0.0, theme.colors.wash);
            let (r, resp) = row(ui, theme, size, &text);
            let at = pos2(r.left() + PAD_PX, r.center().y);
            ui.painter().text(at, Align2::LEFT_CENTER, shown, font, theme.colors.ink3);
            egui::Popup::menu(&resp).show(|ui| {
                crate::theme::compact(ui);
                ui.set_width(MENU_PX);
                ui.label(ROWS_NOT_TIME);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for name in &self.names {
                        ui.label(name);
                    }
                });
            });
        });
    }

    /// What the line says: of one track by its name, of more by how many.
    fn text(&self) -> String {
        match self.names.as_slice() {
            [name] => format!("{name}: {ROWS_NOT_TIME}"),
            many => format!("{} tracks: {ROWS_NOT_TIME}", many.len()),
        }
    }
}
