//! The host's input mapping in egui (IX-11, IX-23): [set_input_map] once, and every view in that context follows it.
//!
//! The widgets read their own keys ([WIDGET_KEYS](eventfull_view::WIDGET_KEYS)) from it each frame: [pressed] takes the
//! press of a key's chord.
//!
//! The views read the wheel from the platform's events themselves ([WheelTurn]), each turn with the keys of its own
//! event: egui's reading keeps a touch's keys until the touch ends, turns a wheel with its zoom key held into a zoom
//! and folds one with Alt or Shift held onto one axis. Setting a map still sets the context's zoom key
//! (`InputOptions::zoom_modifier`) to the map's, so the host's other widgets zoom with the same key.

use std::sync::Arc;

use egui::{Context, Id, Key, Modifiers, Ui};
use eventfull_view::edit::KeyChord;
use eventfull_view::{InputMap, ViewState, Viewport, WindowError};
pub use ve_chart_ui::{ChartTurn, StripTurn, WheelTurn, holds, holds_strip, modifiers};

fn key() -> Id {
    Id::unique("eventfull-input-map")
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
    keys_label(ctx, &[id])
}

/// The chords of every widget key of `ids`, all doing one action, as the platform writes them (`Space or K`), each
/// once; none while every one is unbound.
pub fn keys_label(ctx: &Context, ids: &[&str]) -> Option<String> {
    let mut texts: Vec<String> = Vec::new();
    for text in ids.iter().flat_map(|id| key_chords(ctx, id)).map(|(m, k)| chord_label(ctx, m, k)) {
        if !texts.contains(&text) {
            texts.push(text);
        }
    }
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

/// This frame's turn over one of time's strips (IX-26), with the widget `id` under the pointer.
///
/// The keys are the map's [StripKeys](eventfull_view::StripKeys): [StripTurn::along_px] scrolls time, a pinch zooms. It
/// takes the scroll, so nothing around the strip scrolls with it.
pub fn strip_turn(ui: &Ui, id: Id) -> StripTurn {
    StripTurn::take(ui, id, input_map(ui.ctx()).strips)
}

/// Moves `view`, `vp` long, by `turn` over one of its strips: zoomed about `at_px` along it and scrolled.
///
/// # Errors
///
/// [WindowError] when the view cannot move so.
pub fn move_by_strip(view: &mut ViewState, turn: StripTurn, at_px: f64, vp: Viewport) -> Result<(), WindowError> {
    if turn.zoom != 1.0 {
        view.zoom_about_px(at_px, turn.zoom, vp)?;
    }
    if turn.along_px != 0.0 {
        view.pan_px(f64::from(turn.along_px), vp)?;
    }
    Ok(())
}

/// This frame's turn over a chart (IX-23), the widget `id` under the pointer, with the wheel's keys of the map: as
/// [ChartTurn::take] says.
pub fn chart_turn(ui: &Ui, id: Id, moves_down: bool) -> ChartTurn {
    ChartTurn::take(ui, id, input_map(ui.ctx()).wheel, moves_down)
}

/// This frame's zoom over a picture or a plane, for the widget `id` under the pointer, with the fast key of the map.
///
/// Every wheel zooms (in when turned up), a pinch too. Takes the scroll, so nothing around the widget scrolls with it.
pub fn zoom_factor(ui: &Ui, id: Id) -> f64 {
    ve_chart_ui::zoom_factor(ui, id, input_map(ui.ctx()).wheel)
}
