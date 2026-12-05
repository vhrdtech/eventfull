//! The host's input mapping in egui (IX-23): [set_input_map] once, and every view in that context follows it.
//!
//! egui turns a wheel with its zoom key held into a zoom before a widget sees it, and folds a wheel with Alt or Shift
//! held onto one axis. Setting a map therefore sets the context's zoom key (`InputOptions::zoom_modifier`) to the
//! map's, for the host's other widgets too; [WheelTurn] undoes the fold.

use egui::{Context, Id, Modifiers, Ui, Vec2, vec2};
use eventfull_view::arrange::FAST_WHEEL;
use eventfull_view::{InputMap, WheelKey};

/// Points of wheel scroll that zoom a picture or a plane by a factor of e.
const WHEEL_ZOOM_PX: f32 = 200.0;

fn key() -> Id {
    Id::new("eventfull-input-map")
}

/// Gives every view in `ctx` the mapping `map`, from the next frame.
pub fn set_input_map(ctx: &Context, map: InputMap) {
    ctx.data_mut(|d| d.insert_temp(key(), map));
    ctx.options_mut(|o| o.input_options.zoom_modifier = modifiers(map.wheel.keys().zoom));
}

/// The mapping the views in `ctx` follow: the default until [set_input_map].
pub fn input_map(ctx: &Context) -> InputMap {
    ctx.data(|d| d.get_temp(key())).unwrap_or_default()
}

/// `key` as egui writes it.
pub fn modifiers(key: WheelKey) -> Modifiers {
    match key {
        WheelKey::Command => Modifiers::COMMAND,
        WheelKey::Alt => Modifiers::ALT,
        WheelKey::Shift => Modifiers::SHIFT,
    }
}

/// Whether `key` is held in `held`.
pub fn holds(held: Modifiers, key: WheelKey) -> bool {
    held.matches_any(modifiers(key))
}

/// The last wheel event: the axis it was turned on and the modifiers held then.
#[derive(Debug, Clone, Copy, Default)]
pub struct WheelTurn {
    sideways: bool,
    /// The modifiers held at the event.
    pub modifiers: Modifiers,
}

impl WheelTurn {
    /// This frame's last wheel event, else the one kept from before for the widget `id`: egui's smoothing spreads one
    /// event over later frames, also past the modifier's release.
    pub fn last(ui: &Ui, id: Id) -> Self {
        let turned = ui.input(|i| {
            i.raw.events.iter().rev().find_map(|e| match e {
                egui::Event::MouseWheel { delta, modifiers, .. } => {
                    Some(Self { sideways: delta.x.abs() > delta.y.abs(), modifiers: *modifiers })
                }
                _ => None,
            })
        });
        if let Some(turn) = turned {
            ui.data_mut(|d| d.insert_temp(id, turn));
        }
        ui.data(|d| d.get_temp::<Self>(id)).unwrap_or_default()
    }

    /// `delta` on the axis the wheel was turned on.
    ///
    /// egui folds a wheel with Alt held onto y, and one with Shift held onto x (with both, neither).
    pub fn own_axis(self, delta: Vec2) -> Vec2 {
        let (alt, shift) = (self.modifiers.alt, self.modifiers.shift);
        if alt && !shift && self.sideways && delta.x == 0.0 {
            vec2(delta.y, 0.0)
        } else if shift && !alt && !self.sideways && delta.y == 0.0 {
            vec2(0.0, delta.x)
        } else {
            delta
        }
    }
}

/// This frame's zoom over a picture or a plane, for the widget `id` under the pointer.
///
/// Every wheel zooms (in when turned up), a pinch too, and the map's fast key goes [FAST_WHEEL] times as far a turn.
/// Takes the scroll, so nothing around the widget scrolls with it.
pub fn zoom_factor(ui: &Ui, id: Id) -> f64 {
    let keys = input_map(ui.ctx()).wheel.keys();
    let turn = WheelTurn::last(ui, id);
    let (scroll, pinch) = ui.input_mut(|i| (std::mem::take(&mut i.smooth_scroll_delta), i.zoom_delta()));
    let fast = if holds(turn.modifiers, keys.fast) { FAST_WHEEL } else { 1.0 };
    f64::from(pinch) * f64::from((turn.own_axis(scroll).y * fast / WHEEL_ZOOM_PX).exp())
}
