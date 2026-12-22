//! Where a lane's head puts its parts (TL-312): one grid for every kind of lane, so nothing a lane has or lacks moves a
//! name, a button or the light.
//!
//! With time across: the rail, the icon, the name, the gear and the i button, the light, and the scale's column at the
//! edge toward the lane. With time down the scale runs along the foot and the light sits near the head's far edge.

use egui::{Pos2, Rect, pos2, vec2};
use eventfull_view::Orientation;

use super::kind::ICON_PX;

/// The rail at a head's near edge: its project's colour, or the unsaved hatch.
pub const RAIL_PX: f32 = 3.0;
/// The scale's column with time across.
pub const SCALE_PX: f32 = 46.0;
/// The scale's foot with time down.
pub const SCALE_FOOT_PX: f32 = 16.0;
/// How far one level of groups moves a head's parts in.
pub const INDENT_PX: f32 = 10.0;
/// From a head's near edge to its icon.
const ICON_AT_PX: f32 = 6.0;
/// From the icon's start to the name.
const NAME_AT_PX: f32 = 19.0;
/// The light's room, its centre in the middle.
const LIGHT_ROOM_PX: f32 = 16.0;
/// A button's side.
pub const BUTTON_PX: f32 = 16.0;
/// Between the gear and the i button.
const BUTTON_GAP_PX: f32 = 1.0;
/// From the buttons to the light's room.
const BUTTONS_GAP_PX: f32 = 3.0;
/// Between the name and what follows it.
const NAME_GAP_PX: f32 = 4.0;
/// Past the light's room with time down, in place of the scale's column.
const DOWN_END_PX: f32 = 4.0;
/// A head lower than this has one line, in its middle.
pub const ONE_LINE_BELOW_PX: f32 = 36.0;
/// With time down, a head narrower than this has no line: a folded lane's, a folded group's.
pub const COLUMN_BELOW_PX: f32 = 40.0;
/// The first line's top in a head of several.
const FIRST_LINE_PX: f32 = 5.0;
/// The second line's top.
const SECOND_LINE_PX: f32 = 22.0;
/// From one line under the first to the next.
pub const LINE_STEP_PX: f32 = 19.0;
/// The height of a line under the first.
pub const LINE_PX: f32 = 16.0;

/// The places of a head's parts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadGrid {
    /// The whole head.
    pub head: Rect,
    /// The rail along its near edge.
    pub rail: Rect,
    /// The icon's box.
    pub icon: Rect,
    /// Where the name starts, at the first line's top; in a column the middle of its start.
    pub name: Pos2,
    /// The gear's box.
    pub gear: Rect,
    /// The i button's box.
    pub info: Rect,
    /// The light's room; its centre is the light's.
    pub light: Rect,
    /// Where the name, the lines under it and the light's room end.
    pub end: f32,
    /// The scale's column, or its foot with time down.
    pub scale: Rect,
    /// It has one line.
    pub one_line: bool,
    /// It stands in a column too narrow for a line, with time down: its parts one under the other, the name written
    /// down it.
    pub column: bool,
}

impl HeadGrid {
    /// The grid of the head `rect` with time along `o`, `depth` groups in. With time down, `scaled` keeps the foot free
    /// for the lane's scale; with time across the column is always kept.
    pub fn new(rect: Rect, o: Orientation, depth: u8, scaled: bool) -> Self {
        let (end, scale, foot, depth) = match o {
            Orientation::Horizontal => {
                let end = rect.right() - SCALE_PX;
                (end, rect.with_min_x(end), rect.bottom(), depth)
            }
            Orientation::Vertical => {
                let foot = rect.bottom() - if scaled { SCALE_FOOT_PX } else { 0.0 };
                (rect.right() - DOWN_END_PX, rect.with_min_y(foot), foot, 0)
            }
        };
        if o == Orientation::Vertical && rect.width() < COLUMN_BELOW_PX {
            return Self::column(rect);
        }
        let high = foot - rect.top();
        let one_line = high < ONE_LINE_BELOW_PX;
        let top = rect.top()
            + if one_line {
                ((high - 1.0) / 2.0 - ICON_PX / 2.0).round()
            } else {
                FIRST_LINE_PX
            };
        let x = rect.left() + ICON_AT_PX + f32::from(depth) * INDENT_PX;
        let side = vec2(BUTTON_PX, BUTTON_PX);
        let light = Rect::from_min_size(pos2(end - LIGHT_ROOM_PX, top - 1.0), vec2(LIGHT_ROOM_PX, BUTTON_PX));
        let info = Rect::from_min_size(pos2(light.left() - BUTTONS_GAP_PX - BUTTON_PX, top - 1.0), side);
        Self {
            head: rect,
            rail: Rect::from_min_max(rect.min, pos2(rect.left() + RAIL_PX, foot)),
            icon: Rect::from_min_size(pos2(x, top), vec2(ICON_PX, ICON_PX)),
            name: pos2(x + NAME_AT_PX, top),
            gear: info.translate(vec2(-BUTTON_PX - BUTTON_GAP_PX, 0.0)),
            info,
            light,
            end,
            scale,
            one_line,
            column: false,
        }
    }

    /// The grid of a head in a narrow column `rect`: the icon, the light and the name under each other. Its buttons have
    /// no room.
    fn column(rect: Rect) -> Self {
        let mid = rect.center().x;
        let icon = Rect::from_min_size(pos2((mid - ICON_PX / 2.0).round(), rect.top() + FIRST_LINE_PX), vec2(ICON_PX, ICON_PX));
        let light = Rect::from_center_size(pos2(icon.center().x, icon.bottom() + LIGHT_ROOM_PX / 2.0), vec2(LIGHT_ROOM_PX, LIGHT_ROOM_PX));
        let none = Rect::from_min_size(light.left_bottom(), vec2(0.0, 0.0));
        Self {
            head: rect,
            rail: Rect::from_min_max(rect.min, pos2(rect.left() + RAIL_PX, rect.bottom())),
            icon,
            name: pos2(icon.center().x, light.bottom() + 1.0),
            gear: none,
            info: none,
            light,
            end: rect.right(),
            scale: rect.with_min_y(rect.bottom()),
            one_line: true,
            column: true,
        }
    }

    /// The name's room, before `next`: what follows it on its line. In a column, down to the head's foot.
    pub fn name_room(&self, next: f32) -> f32 {
        if self.column {
            return (self.head.bottom() - NAME_GAP_PX - self.name.y).max(0.0);
        }
        (next - NAME_GAP_PX - self.name.x).max(0.0)
    }

    /// Line `k` under the first, from the name's start to [Self::end]; none where the head is too low for it.
    pub fn line(&self, k: u8) -> Option<Rect> {
        if self.one_line {
            return None;
        }
        let top = self.head.top() + SECOND_LINE_PX + f32::from(k) * LINE_STEP_PX;
        let r = Rect::from_min_max(pos2(self.name.x, top), pos2(self.end - 2.0, top + LINE_PX));
        (r.bottom() <= self.rail.bottom() && r.width() > 0.0).then_some(r)
    }

    /// How many lines it has under the first.
    pub fn lines(&self) -> u8 {
        (0..u8::MAX).take_while(|k| self.line(*k).is_some()).count().try_into().unwrap_or(u8::MAX)
    }

    /// The buttons, where the head is wide enough for both after the name's start: the gear, then the i button.
    pub fn buttons(&self) -> Option<(Rect, Rect)> {
        (!self.column && self.gear.left() >= self.name.x - NAME_AT_PX).then_some((self.gear, self.info))
    }
}
