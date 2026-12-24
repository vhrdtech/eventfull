//! Where a host's widgets go on a lane's head (TL-215). The lane's name gives way last (TL-312): the widgets go before
//! the gear where the whole name keeps its room, else to the right end of the line under it, else nowhere. On a head of
//! one line a mark, no wider than the line is high, stays before the gear and the name is cut.
//!
//! Their width is the one they took a frame before. A frame that has none, or no place for them, lays them out unseen
//! to learn it.

use std::collections::BTreeMap;

use egui::{Align, Layout, Rangef, Rect, Ui, UiBuilder};
use eventfull_store::LaneTrack;

use super::heads::HeadExtras;
use crate::head::{ExtrasAt, HeadGrid, LINE_PX, NAME_FROM_PX};

/// Between the widgets and what follows them on their line.
const GAP_PX: f32 = 4.0;
/// Their row reaches this far over and under a button of the head.
const ROW_PAD_PX: f32 = 2.0;
/// The room they are laid out in unseen.
const UNSEEN_PX: f32 = 4096.0;

/// How wide each lane's widgets are, as last laid out.
pub(super) type Widths = BTreeMap<LaneTrack, f32>;

/// The host's widgets of a frame, and how wide they were.
pub(super) struct Row<'a> {
    pub(super) host: &'a mut dyn HeadExtras,
    pub(super) widths: &'a mut Widths,
}

impl Row<'_> {
    /// Lays the widgets of `track` out in `ui`, cut to `clip`, on the head of `grid` whose whole name is `name` wide.
    /// Where they went; none where the host added none or the head has no place for them.
    pub(super) fn show(&mut self, ui: &mut Ui, clip: Rect, track: LaneTrack, (grid, name): (&HeadGrid, f32)) -> Option<(Rect, ExtrasAt)> {
        let known = self.widths.get(&track).copied();
        let Some((row, under)) = known.and_then(|wide| place(grid, name, wide)) else {
            let row = Rect::from_x_y_ranges(grid.name.x - UNSEEN_PX..=grid.name.x, grid.icon.y_range());
            let wide = self.lay(ui, (row, Rect::NOTHING), track, false).width();
            self.keep(ui, track, wide);
            return None;
        };
        let used = self.lay(ui, (row, clip.intersect(row)), track, true);
        self.keep(ui, track, used.width());
        let used = used.intersect(row);
        let at = if under {
            ExtrasAt::Under(used.left())
        } else {
            ExtrasAt::First(used.left())
        };
        (used.width() > 0.0).then_some((used, at))
    }

    /// Lays the widgets of `track` out from the right end of `row`, `seen` or not, cut to `clip`. Where they went.
    fn lay(&mut self, ui: &mut Ui, (row, clip): (Rect, Rect), track: LaneTrack, seen: bool) -> Rect {
        let builder = UiBuilder::new()
            .max_rect(row)
            .layout(Layout::right_to_left(Align::Center))
            .id_salt(("eventfull-head-extras", track));
        let mut child = ui.new_child(if seen { builder } else { builder.invisible() });
        child.set_clip_rect(clip);
        self.host.head_extra(track, &mut child);
        child.min_rect()
    }

    /// Keeps that `track`'s widgets are `wide`; a width that changed places them again in the next frame.
    fn keep(&mut self, ui: &Ui, track: LaneTrack, wide: f32) {
        let before = self.widths.insert(track, wide).unwrap_or_default();
        if (before - wide).abs() > 0.5 {
            ui.ctx().request_repaint();
        }
    }
}

/// The row for widgets `wide` points wide on the head of `grid` whose whole name is `name` wide, and whether it is
/// under the first line; none where they have no place.
fn place(grid: &HeadGrid, name: f32, wide: f32) -> Option<(Rect, bool)> {
    if wide <= 0.0 {
        return None;
    }
    before_the_gear(grid, name, wide)
        .map(|row| (row, false))
        .or_else(|| under_the_name(grid, wide).map(|row| (row, true)))
}

/// The row before the gear: where the whole name keeps its room, and for a mark on a head with no line under it, where a cut name does.
fn before_the_gear(grid: &HeadGrid, name: f32, wide: f32) -> Option<Rect> {
    let (gear, info) = grid.buttons()?;
    let right = gear.left() - GAP_PX;
    let room = grid.name_room(right - wide);
    let mark = grid.line(0).is_none() && wide <= LINE_PX && room >= NAME_FROM_PX;
    (name <= room || mark).then(|| Rect::from_x_y_ranges(grid.name.x..=right, info.y_range().expand(ROW_PAD_PX)))
}

/// The row on the line under the name, where the head has one wide enough.
fn under_the_name(grid: &HeadGrid, wide: f32) -> Option<Rect> {
    let line = grid.line(0).filter(|line| line.width() >= wide)?;
    let middle = line.center().y;
    let high = Rangef::new(middle - LINE_PX / 2.0, middle + LINE_PX / 2.0);
    Some(Rect::from_x_y_ranges(line.x_range(), high.expand(ROW_PAD_PX)))
}
