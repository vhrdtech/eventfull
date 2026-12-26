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

use egui::{Context, Id, Key, Modifiers, Ui, Vec2};
use eventfull_view::arrange::{self, FAST_WHEEL, StripAction, StripWheel, Wheel, WheelAction, strip_wheel};
use eventfull_view::edit::KeyChord;
use eventfull_view::{InputMap, Orientation, StripKeys, ViewState, Viewport, WheelKey, WindowError};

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
        let turn = WheelTurn::take(ui, id);
        let StripAction { time, zoom } = strip_wheel(StripWheel {
            dx: turn.delta.x,
            dy: turn.delta.y,
            zoom: holds_strip(turn.modifiers, keys.zoom(), keys),
            along: holds_strip(turn.modifiers, keys.along(), keys),
            fast: holds_strip(turn.modifiers, keys.fast(), keys),
        });
        Self {
            time_px: time,
            zoom: f64::from(turn.pinch) * f64::from((zoom / WHEEL_ZOOM_PX).exp()),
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

/// What this frame's wheel and pinch do over a chart (IX-23): the axis across is what time is to a timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartTurn {
    /// Points to move along the axis across: positive shows greater values.
    pub across_px: f32,
    /// Points to move down the chart: positive shows smaller values.
    pub down_px: f32,
    /// The factor to zoom the axis across by about the pointer: above 1 zooms in.
    pub zoom: f64,
}

impl ChartTurn {
    /// This frame's turn over a chart, the widget `id` under the pointer, with the wheel's keys of the map: the zoom key
    /// zooms, the along key and a sideways turn move across.
    ///
    /// Takes the scroll it uses. A plain turn is left to what is around the chart unless the chart `moves_down` too.
    pub fn take(ui: &Ui, id: Id, moves_down: bool) -> Self {
        let keys = input_map(ui.ctx()).wheel;
        let turn = WheelTurn::read(ui, id);
        let (zooms, along) = (holds(turn.modifiers, keys.zoom()), holds(turn.modifiers, keys.along()));
        let WheelAction { time, across } = arrange::wheel(Wheel {
            dx: turn.delta.x,
            dy: turn.delta.y,
            along,
            fast: holds(turn.modifiers, keys.fast()),
            zoom: zooms,
            orientation: Orientation::Horizontal,
        });
        ui.input_mut(|i| {
            i.smooth_scroll_delta.x = 0.0;
            if zooms || along || moves_down {
                i.smooth_scroll_delta.y = 0.0;
            }
        });
        Self {
            across_px: time,
            down_px: if moves_down { across } else { 0.0 },
            zoom: if zooms { turn.zoom() } else { f64::from(turn.pinch) },
        }
    }
}

/// Points a wheel event may move at once: a larger one, a mouse wheel's notch say, is spread over the next frames.
const WHEEL_STEP_MAX: f32 = 8.0;

/// One widget's wheel this frame, read from the platform's events.
///
/// egui's own reading keeps the keys held at any time during a touch until the touch ends, and winit on Wayland starts
/// a touch for a high-resolution mouse wheel that never ends it: one turn with the zoom key left every later turn a
/// zoom. Here each turn keeps the keys of its own event, egui's options fold no axis into another, and a wheel's notch
/// spreads over a few frames as egui spreads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelTurn {
    /// Points the wheel moved the content this frame: positive x is right, positive y down.
    pub delta: Vec2,
    /// The keys held at the wheel's last event.
    pub modifiers: Modifiers,
    /// The factor a pinch zoomed by this frame: above 1 spreads.
    pub pinch: f32,
}

impl Default for WheelTurn {
    fn default() -> Self {
        Self { delta: Vec2::ZERO, modifiers: Modifiers::NONE, pinch: 1.0 }
    }
}

/// What a widget's wheel keeps between frames: the points of a notch not yet moved and the keys of its event.
#[derive(Debug, Clone, Copy, Default)]
struct WheelFeed {
    /// Points still to move.
    pending: Vec2,
    /// The keys held at the last event.
    modifiers: Modifiers,
    /// The pass it was read in last, and its turn then.
    read: Option<(u64, WheelTurn)>,
}

impl WheelTurn {
    /// This frame's turn for the widget `id` under the pointer; the same turn when read twice in a frame.
    ///
    /// A notch not moved whole by the frame after it was read is dropped, so a wheel turned elsewhere never arrives late.
    pub fn read(ui: &Ui, id: Id) -> Self {
        let pass = ui.ctx().cumulative_pass_nr();
        let line_px = ui.ctx().options(|o| o.input_options.line_scroll_speed);
        let mut feed = ui.data(|d| d.get_temp::<WheelFeed>(id)).unwrap_or_default();
        match feed.read {
            Some((p, turn)) if p == pass => return turn,
            Some((p, _)) if p + 1 == pass => {}
            _ => feed.pending = Vec2::ZERO,
        }
        let turn = ui.input(|i| {
            let mut delta = Vec2::ZERO;
            let mut pinch = 1.0;
            for e in &i.raw.events {
                match e {
                    egui::Event::MouseWheel { unit, delta: d, modifiers, .. } => {
                        let d = match unit {
                            egui::MouseWheelUnit::Point => *d,
                            egui::MouseWheelUnit::Line => *d * line_px,
                            egui::MouseWheelUnit::Page => *d * i.viewport_rect().height(),
                        };
                        if *unit == egui::MouseWheelUnit::Point && d.length() < WHEEL_STEP_MAX {
                            delta += d;
                        } else {
                            feed.pending += d;
                        }
                        feed.modifiers = *modifiers;
                    }
                    egui::Event::Zoom(f) => pinch *= f,
                    _ => {}
                }
            }
            let t = egui::emath::exponential_smooth_factor(0.90, 0.1, i.stable_dt.min(0.1));
            for axis in 0..2 {
                let moved = if feed.pending[axis].abs() < 1.0 {
                    feed.pending[axis]
                } else {
                    t * feed.pending[axis]
                };
                delta[axis] += moved;
                feed.pending[axis] -= moved;
            }
            let pinch = i.multi_touch().map_or(pinch, |touch| touch.zoom_delta);
            Self { delta, modifiers: feed.modifiers, pinch }
        });
        feed.read = Some((pass, turn));
        ui.data_mut(|d| d.insert_temp(id, feed));
        turn
    }

    /// [Self::read], and takes egui's scroll of this frame, so nothing around the widget scrolls with it.
    pub fn take(ui: &Ui, id: Id) -> Self {
        let turn = Self::read(ui, id);
        ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        turn
    }

    /// The factor the zoom key's turn zooms by, in when turned up, with a pinch's.
    pub fn zoom(self) -> f64 {
        f64::from(self.pinch) * f64::from(((self.delta.x + self.delta.y) / WHEEL_ZOOM_PX).exp())
    }
}

/// This frame's zoom over a picture or a plane, for the widget `id` under the pointer.
///
/// Every wheel zooms (in when turned up), a pinch too, and the map's fast key goes [FAST_WHEEL] times as far a turn.
/// Takes the scroll, so nothing around the widget scrolls with it.
pub fn zoom_factor(ui: &Ui, id: Id) -> f64 {
    let keys = input_map(ui.ctx()).wheel;
    let turn = WheelTurn::take(ui, id);
    let fast = if holds(turn.modifiers, keys.fast()) { FAST_WHEEL } else { 1.0 };
    f64::from(turn.pinch) * f64::from((turn.delta.y * fast / WHEEL_ZOOM_PX).exp())
}
