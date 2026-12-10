//! The host's input mapping in egui (IX-11, IX-23): [set_input_map] once, and every view in that context follows it.
//!
//! The widgets read their own keys ([WIDGET_KEYS](eventfull_view::WIDGET_KEYS)) from it each frame: [pressed] takes the
//! press of a key's chord.
//!
//! egui turns a wheel with its zoom key held into a zoom before a widget sees it, and folds a wheel with Alt or Shift
//! held onto one axis. Setting a map therefore sets the context's zoom key (`InputOptions::zoom_modifier`) to the
//! map's, for the host's other widgets too; [WheelTurn] undoes the fold.

use std::sync::Arc;

use egui::{Context, Id, Key, Modifiers, Ui, Vec2, vec2};
use eventfull_view::arrange::{FAST_WHEEL, StripAction, StripWheel, strip_wheel};
use eventfull_view::edit::KeyChord;
use eventfull_view::{InputMap, StripKeys, ViewState, Viewport, WheelKey, WindowError};

/// Points of wheel scroll that zoom a picture or a plane by a factor of e.
const WHEEL_ZOOM_PX: f32 = 200.0;

fn key() -> Id {
    Id::new("eventfull-input-map")
}

/// Gives every view in `ctx` the mapping `map`, from the next frame.
pub fn set_input_map(ctx: &Context, map: InputMap) {
    let zoom = modifiers(map.wheel.zoom());
    ctx.data_mut(|d| d.insert_temp(key(), Arc::new(map)));
    ctx.options_mut(|o| o.input_options.zoom_modifier = zoom);
}

/// The mapping the views in `ctx` follow: the default until [set_input_map].
pub fn input_map(ctx: &Context) -> Arc<InputMap> {
    ctx.data(|d| d.get_temp(key())).unwrap_or_default()
}

/// `chord` as egui's modifiers and key; none for a key egui does not name.
pub fn chord_keys(chord: &KeyChord) -> Option<(Modifiers, Key)> {
    let mut m = Modifiers::NONE;
    m.command = chord.command;
    m.shift = chord.shift;
    m.alt = chord.alt;
    Some((m, Key::from_name(&chord.key)?))
}

/// The chords of the widget key `id` in `ctx`'s map, as egui's modifiers and keys, the chords with more modifiers
/// first, so Alt+Shift+N is tried before Alt+N.
pub fn key_chords(ctx: &Context, id: &str) -> Vec<(Modifiers, Key)> {
    let mut keys: Vec<(Modifiers, Key)> = input_map(ctx).keys.chords(id).iter().filter_map(chord_keys).collect();
    keys.sort_by_key(|(m, _)| core::cmp::Reverse(u8::from(m.command) + u8::from(m.shift) + u8::from(m.alt)));
    keys
}

/// The chords of the widget key `id` as the platform writes them (`Ctrl+Z or [`); none while it is unbound.
pub fn key_label(ctx: &Context, id: &str) -> Option<String> {
    let texts: Vec<String> = key_chords(ctx, id).into_iter().map(|(m, k)| chord_label(ctx, m, k)).collect();
    (!texts.is_empty()).then(|| texts.join(" or "))
}

/// `modifiers` and `key` as the platform writes them, the key by its symbol where it has one: `Ctrl+[`.
pub fn chord_label(ctx: &Context, modifiers: Modifiers, key: Key) -> String {
    let names = egui::ModifierNames::NAMES;
    let mut text = names.format(&modifiers, ctx.os() == egui::os::OperatingSystem::Mac);
    if !text.is_empty() {
        text.push_str(names.concat);
    }
    text.push_str(key.symbol_or_name());
    text
}

/// Whether a chord of the widget key `id` was pressed this frame; takes the press, so nothing else runs on it.
pub fn pressed(ui: &Ui, id: &str) -> bool {
    key_chords(ui.ctx(), id).into_iter().any(|(m, k)| ui.input_mut(|i| i.consume_key(m, k)))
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

/// Whether the strip key `key` is held in `held`: the plain wheel's while no key is held but `keys`' fast one.
pub fn holds_strip(held: Modifiers, key: Option<WheelKey>, keys: StripKeys) -> bool {
    match key {
        Some(k) => holds(held, k),
        None => WheelKey::ALL.into_iter().filter(|k| keys.fast() != Some(*k)).all(|k| !holds(held, k)),
    }
}

/// What this frame's wheel and pinch do over one of time's strips (IX-26).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StripTurn {
    /// Points to scroll time along the strip: positive is later.
    pub time_px: f32,
    /// The factor to zoom time by about the pointer: above 1 zooms in.
    pub zoom: f64,
}

impl StripTurn {
    /// This frame's turn over one of time's strips, the widget `id` under the pointer, with the keys of the map's
    /// [StripKeys]: the wheel scrolls and zooms time as [strip_wheel] says, a pinch zooms. Takes the scroll, so nothing
    /// around the strip scrolls with it.
    pub fn take(ui: &Ui, id: Id) -> Self {
        let keys = input_map(ui.ctx()).strips;
        let turn = WheelTurn::last(ui, id);
        let (scroll, pinch) = ui.input_mut(|i| (std::mem::take(&mut i.smooth_scroll_delta), i.zoom_delta()));
        let delta = turn.own_axis(scroll);
        let StripAction { time, zoom } = strip_wheel(StripWheel {
            dx: delta.x,
            dy: delta.y,
            zoom: holds_strip(turn.modifiers, keys.zoom(), keys),
            along: holds_strip(turn.modifiers, keys.along(), keys),
            fast: holds_strip(turn.modifiers, keys.fast(), keys),
        });
        Self {
            time_px: time,
            zoom: f64::from(pinch) * f64::from((zoom / WHEEL_ZOOM_PX).exp()),
        }
    }

    /// Moves `view`, `vp` long, by this turn: zoomed about `at_px` along it and scrolled.
    ///
    /// # Errors
    ///
    /// [WindowError] when the view cannot move so.
    pub fn apply(self, view: &mut ViewState, at_px: f64, vp: Viewport) -> Result<(), WindowError> {
        if self.zoom != 1.0 {
            view.zoom_about_px(at_px, self.zoom, vp)?;
        }
        if self.time_px != 0.0 {
            view.pan_px(f64::from(self.time_px), vp)?;
        }
        Ok(())
    }
}

/// How many times its folded sum a turn may be split back into, at most: a turn whose two ways nearly cancel lost them
/// in egui's sum, and goes back the larger way only.
const UNFOLD_GAIN_MAX: f32 = 4.0;

/// The last wheel event: its delta as the platform reported it and the modifiers held then.
#[derive(Debug, Clone, Copy, Default)]
pub struct WheelTurn {
    /// The event's delta before egui folded it.
    delta: Vec2,
    /// The modifiers held at the event.
    pub modifiers: Modifiers,
}

impl WheelTurn {
    /// This frame's last wheel event, else the one kept from before for the widget `id`: egui's smoothing spreads one
    /// event over later frames, also past the modifier's release.
    pub fn last(ui: &Ui, id: Id) -> Self {
        let turned = ui.input(|i| {
            i.raw.events.iter().rev().find_map(|e| match e {
                egui::Event::MouseWheel { delta, modifiers, .. } => Some(Self { delta: *delta, modifiers: *modifiers }),
                _ => None,
            })
        });
        if let Some(turn) = turned {
            ui.data_mut(|d| d.insert_temp(id, turn));
        }
        ui.data(|d| d.get_temp::<Self>(id)).unwrap_or_default()
    }

    /// `delta` on the axes the wheel was turned on.
    ///
    /// egui folds a wheel with Alt held onto y, and one with Shift held onto x (with both, neither), as the sum of its
    /// two ways. The sum goes back onto both in the proportions of the turn, so a touchpad moved diagonally keeps both
    /// ways (IX-25); a turn whose ways nearly cancel goes back the larger way only.
    pub fn own_axis(self, delta: Vec2) -> Vec2 {
        let folded = match (self.modifiers.alt, self.modifiers.shift) {
            (true, false) if delta.x == 0.0 => delta.y,
            (false, true) if delta.y == 0.0 => delta.x,
            _ => return delta,
        };
        let r = self.delta;
        let (sum, size) = (r.x + r.y, r.x.abs() + r.y.abs());
        if size == 0.0 {
            delta
        } else if sum.abs() * UNFOLD_GAIN_MAX >= size {
            r * (folded / sum)
        } else if r.x.abs() > r.y.abs() {
            vec2(folded, 0.0)
        } else {
            vec2(0.0, folded)
        }
    }
}

/// This frame's zoom over a picture or a plane, for the widget `id` under the pointer.
///
/// Every wheel zooms (in when turned up), a pinch too, and the map's fast key goes [FAST_WHEEL] times as far a turn.
/// Takes the scroll, so nothing around the widget scrolls with it.
pub fn zoom_factor(ui: &Ui, id: Id) -> f64 {
    let keys = input_map(ui.ctx()).wheel;
    let turn = WheelTurn::last(ui, id);
    let (scroll, pinch) = ui.input_mut(|i| (std::mem::take(&mut i.smooth_scroll_delta), i.zoom_delta()));
    let fast = if holds(turn.modifiers, keys.fast()) { FAST_WHEEL } else { 1.0 };
    f64::from(pinch) * f64::from((turn.own_axis(scroll).y * fast / WHEEL_ZOOM_PX).exp())
}
