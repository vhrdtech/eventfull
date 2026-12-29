//! The paddings, corners and greys of the timeline's popovers, menus and inspector, where the app leaves egui's own.

use egui::style::{Spacing, WidgetVisuals, Widgets};
use egui::{Color32, CornerRadius, Ui, Vec2, Visuals, vec2};

/// Around the text of a button in egui's own menus.
const MENU_BUTTON_PADDING: Vec2 = vec2(2.0, 0.0);
/// Around the text of a field.
const FIELD_PADDING: Vec2 = vec2(4.0, 2.0);
/// Between two rows of a popover: a point less than egui's own, so a menu of many rows fits a small window.
const ITEM_SPACING: Vec2 = vec2(8.0, 3.0);
/// Around the text of a button.
const BUTTON_PADDING: Vec2 = vec2(4.0, 1.0);
/// The least height of a control.
const CONTROL_HEIGHT_PX: f32 = 18.0;
/// The corners of controls, and of the one under the pointer.
const CORNERS_PX: u8 = 2;
const CORNERS_HOVERED_PX: u8 = 3;

/// Gives what is drawn into `ui` from here on the timeline's compact look, where the app leaves egui's own.
///
/// It sets 3 points between rows, a button's text padded by 4 by 1, controls 18 points high with corners of 2 points (3
/// under the pointer), a button's greys a step apart in the dark theme, and no stripes in grids and tables.
///
/// Every popover, menu and panel of the timeline calls it on its own `Ui`, so an app calls nothing. It changes only a
/// value that still is egui's default, and the spacing only where all of these three are: the style an app sets,
/// `ve_theme::setup` among them, holds, and a second call changes nothing. What opens in a layer of its own, as the list of a dropdown, starts from the app's style anew.
pub fn compact(ui: &mut Ui) {
    let style = ui.style_mut();
    let (own, egui) = (&mut style.spacing, Spacing::default());
    let is_padding_eguis = own.button_padding == egui.button_padding || own.button_padding == MENU_BUTTON_PADDING;
    if is_padding_eguis && own.item_spacing == egui.item_spacing && own.interact_size == egui.interact_size {
        change(&mut own.button_padding, &egui.button_padding, BUTTON_PADDING);
        own.item_spacing = ITEM_SPACING;
        own.interact_size.y = CONTROL_HEIGHT_PX;
    }
    let own = &mut style.visuals;
    let dark = own.dark_mode;
    let egui = if dark { Visuals::dark() } else { Visuals::light() };
    change(&mut own.grid.striped, &egui.grid.striped, false);
    change(&mut own.table.striped, &egui.table.striped, false);
    let (own, egui): (&mut Widgets, &Widgets) = (&mut own.widgets, &egui.widgets);
    // the greys of a button's ground and of its text on the dark ground
    let greys = |ground: u8, text: u8| dark.then_some((Color32::from_gray(ground), Color32::from_gray(text)));
    control(&mut own.noninteractive, &egui.noninteractive, CORNERS_PX, None);
    control(&mut own.inactive, &egui.inactive, CORNERS_PX, greys(60, 180));
    control(&mut own.hovered, &egui.hovered, CORNERS_HOVERED_PX, greys(70, 240));
    control(&mut own.active, &egui.active, CORNERS_PX, greys(55, 255));
    control(&mut own.open, &egui.open, CORNERS_PX, None);
}

/// Draws `add` into `ui` in the compact look and gives `ui` its style back: for a panel in the app's own `Ui`.
pub(crate) fn within<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let style = std::sync::Arc::clone(ui.style());
    compact(ui);
    let r = add(ui);
    ui.set_style(style);
    r
}

/// Draws `add`, a text field, into `ui` with the timeline's padding of 4 by 2 points: egui gives a field a button's.
pub fn field<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let padding = std::mem::replace(&mut ui.spacing_mut().button_padding, FIELD_PADDING);
    let r = add(ui);
    ui.spacing_mut().button_padding = padding;
    r
}

fn control(own: &mut WidgetVisuals, egui: &WidgetVisuals, corners_px: u8, greys: Option<(Color32, Color32)>) {
    change(&mut own.corner_radius, &egui.corner_radius, CornerRadius::same(corners_px));
    if let Some((ground, text)) = greys {
        change(&mut own.weak_bg_fill, &egui.weak_bg_fill, ground);
        change(&mut own.fg_stroke.color, &egui.fg_stroke.color, text);
    }
}

fn change<T: PartialEq>(own: &mut T, egui: &T, to: T) {
    if own == egui {
        *own = to;
    }
}
