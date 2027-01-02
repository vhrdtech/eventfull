//! The input mapping a host keeps (IX-11, IX-23): one for every view of the host, from a preset or bound by hand.
//!
//! A key may mean different things in different contexts. Over time (a timeline) the wheel's keys scroll, hurry or
//! zoom as [WheelKeys] says; over its strips, the ruler and a host's strip along time, the plain wheel may take a gesture
//! too ([StripKeys]). These types are `ve_chart`'s, so a chart in the host takes the same keys. Over a picture or a plane every wheel zooms, and only the [WheelGesture::Fast] key changes
//! it. The keys the widgets take themselves ([WIDGET_KEYS]) each belong to a [KeyContext]; [KeyBindings] holds the
//! host's chords over their defaults, one chord to one key per context.

use core::fmt;

pub use ve_chart::{
    GestureKey, GestureKeys, GestureKeysError, StripKeys, StripKeysError, WheelGesture, WheelKey, WheelKeys, WheelKeysError, WheelPreset,
};

use crate::edit::KeyChord;

/// Where a widget's key works: the pointer over it, or the widget taking the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyContext {
    /// Stable id.
    pub id: &'static str,
    /// What a settings page shows.
    pub title: &'static str,
}

/// The timeline's transport, while it takes the transport keys.
pub const TRANSPORT_KEYS: KeyContext = KeyContext { id: "transport", title: "Timeline transport" };
/// A timeline's lanes.
pub const LANE_KEYS: KeyContext = KeyContext { id: "lanes", title: "Timeline lanes" };
/// The commentary lane and its threads (MRK-5).
pub const COMMENT_KEYS: KeyContext = KeyContext { id: "comments", title: "Comments" };
/// A series lane's value axis, the pointer over it.
pub const VALUE_AXIS_KEYS: KeyContext = KeyContext { id: "value_axis", title: "Value axis" };

/// A key a widget takes itself, with its default chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WidgetKey {
    /// Stable id, kept across versions: a view command's or a comment command's where it is one.
    pub id: &'static str,
    /// What a settings page shows.
    pub title: &'static str,
    /// Where it works.
    pub context: KeyContext,
    /// The chord bound unless the host binds another, as [KeyChord::parse] reads it; none leaves it unbound.
    pub key: Option<&'static str>,
}

const fn key(id: &'static str, title: &'static str, context: KeyContext, key: Option<&'static str>) -> WidgetKey {
    WidgetKey { id, title, context, key }
}

/// Every key eventfull's widgets take themselves, by context. A host lists them with its own and rebinds them through
/// [KeyBindings]; an edit area's keys are the host's [EditKeys](crate::edit::EditKeys).
pub const WIDGET_KEYS: &[WidgetKey] = &[
    key("transport.play_stretch", "Play to the end of a recording", TRANSPORT_KEYS, Some("Space")),
    key("transport.play_pause", "Play to the end of the run", TRANSPORT_KEYS, Some("Shift+Space")),
    key("transport.reverse", "Play backward", TRANSPORT_KEYS, Some("J")),
    key("transport.slower", "Play slower", TRANSPORT_KEYS, Some("Shift+J")),
    key("transport.pause", "Pause", TRANSPORT_KEYS, Some("K")),
    key("transport.stop", "Stop", TRANSPORT_KEYS, None),
    key("transport.forward", "Play forward", TRANSPORT_KEYS, Some("L")),
    key("transport.loop", "Loop the selection", TRANSPORT_KEYS, Some("Ctrl+L")),
    key(
        "transport.previous_edge",
        "Back to a recording's start or end",
        TRANSPORT_KEYS,
        Some("Shift+OpenBracket"),
    ),
    key(
        "transport.next_edge",
        "Forward to a recording's start or end",
        TRANSPORT_KEYS,
        Some("Shift+CloseBracket"),
    ),
    key(
        "transport.previous_lane_edge",
        "Back to a start or end on any lane",
        TRANSPORT_KEYS,
        Some("Ctrl+Shift+OpenBracket"),
    ),
    key(
        "transport.next_lane_edge",
        "Forward to a start or end on any lane",
        TRANSPORT_KEYS,
        Some("Ctrl+Shift+CloseBracket"),
    ),
    key("lanes.jump_before", "Step to the previous item", LANE_KEYS, Some("OpenBracket")),
    key("lanes.jump_after", "Step to the next item", LANE_KEYS, Some("CloseBracket")),
    key("nav.previous_match", "Step to the previous match", LANE_KEYS, Some("Alt+OpenBracket")),
    key("nav.next_match", "Step to the next match", LANE_KEYS, Some("Alt+CloseBracket")),
    key("select.range", "Select a time range", LANE_KEYS, Some("Alt+1")),
    key("select.rect", "Select with a rectangle", LANE_KEYS, Some("Alt+2")),
    key("select.lasso", "Select with a lasso", LANE_KEYS, Some("Alt+3")),
    key("select.stroke", "Select with a free stroke", LANE_KEYS, Some("Alt+4")),
    key("select.clear", "Clear selection", LANE_KEYS, Some("Escape")),
    key("card.pin", "Pin card", LANE_KEYS, Some("P")),
    key("keep.selection", "Keep selection", LANE_KEYS, None),
    key("keep.just_happened", "Keep what just happened", LANE_KEYS, Some("Shift+K")),
    key("comments.compose", "Comment", COMMENT_KEYS, Some("C")),
    key("nav.next_thread", "Next comment", COMMENT_KEYS, Some("Alt+N")),
    key("nav.previous_thread", "Previous comment", COMMENT_KEYS, Some("Alt+Shift+N")),
    key("nav.next_anchor", "Next anchor", COMMENT_KEYS, Some("Alt+A")),
    key("nav.previous_anchor", "Previous anchor", COMMENT_KEYS, Some("Alt+Shift+A")),
    key("comment.show_all_anchors", "Show all anchors", COMMENT_KEYS, None),
    key("comment.unfocus", "Unfocus comment", COMMENT_KEYS, None),
    key("series.value_scale", "Linear or log", VALUE_AXIS_KEYS, Some("L")),
];

/// The widget key with id `id`.
pub const fn widget_key(id: &str) -> Option<&'static WidgetKey> {
    let mut rest = WIDGET_KEYS;
    while let [key, tail @ ..] = rest {
        if same(key.id, id) {
            return Some(key);
        }
        rest = tail;
    }
    None
}

/// Whether `a` and `b` are the same text, in a constant.
const fn same(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a, b) {
            ([], []) => return true,
            ([x, ra @ ..], [y, rb @ ..]) if *x == *y => (a, b) = (ra, rb),
            _ => return false,
        }
    }
}

/// The key column of a command table's row for a widget key: its default chord is its [WIDGET_KEYS] entry's, the one
/// place it is written.
pub(crate) const WIDGET: Option<&str> = None;

/// The default chord of command `id`, `key` in its table: a widget key's from [WIDGET_KEYS], where its table writes
/// [WIDGET].
///
/// # Panics
///
/// At compile time, where a command table writes a widget key's chord itself.
pub(crate) const fn default_chord(id: &str, key: Option<&'static str>) -> Option<&'static str> {
    match widget_key(id) {
        Some(widget) => {
            assert!(key.is_none(), "a widget key's default chord is written in WIDGET_KEYS alone");
            widget.key
        }
        None => key,
    }
}

/// Most chords one key may take.
pub const CHORDS_PER_KEY_MAX: usize = 8;

/// Why a binding was refused; nothing changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyBindError {
    /// No widget key has this id.
    Unknown {
        /// The id asked for.
        id: String,
    },
    /// More than [CHORDS_PER_KEY_MAX] chords.
    TooMany {
        /// The key's id.
        id: &'static str,
    },
    /// Another key of the same context holds the chord.
    Taken {
        /// The chord.
        chord: KeyChord,
        /// The key that holds it.
        holder: &'static WidgetKey,
    },
}

impl fmt::Display for KeyBindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown { id } => write!(f, "no widget key \"{id}\""),
            Self::TooMany { id } => write!(f, "{id} takes at most {CHORDS_PER_KEY_MAX} chords"),
            Self::Taken { chord, holder } => {
                write!(f, "{chord} is held by {} in {}", holder.title, holder.context.title)
            }
        }
    }
}

impl core::error::Error for KeyBindError {}

/// The chords of the widget keys: the host's where it bound some, else the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyBindings {
    /// The host's chords, by key; an empty list unbinds the key.
    over: Vec<(&'static WidgetKey, Vec<KeyChord>)>,
}

impl KeyBindings {
    /// The chords bound to the key `id` now; empty for an unbound or unknown key.
    pub fn chords(&self, id: &str) -> Vec<KeyChord> {
        if let Some((_, chords)) = self.over.iter().find(|(k, _)| k.id == id) {
            return chords.clone();
        }
        widget_key(id).and_then(|k| k.key).and_then(KeyChord::parse).into_iter().collect()
    }

    /// Whether the key `id` has its default chords.
    pub fn is_default(&self, id: &str) -> bool {
        !self.over.iter().any(|(k, _)| k.id == id)
    }

    /// The key of `context` bound to `chord`.
    pub fn holder(&self, context: KeyContext, chord: &KeyChord) -> Option<&'static WidgetKey> {
        WIDGET_KEYS.iter().find(|k| k.context == context && self.chords(k.id).contains(chord))
    }

    /// `chords` run the key `id`, in place of its chords before; an empty list unbinds it.
    ///
    /// # Errors
    ///
    /// [KeyBindError] for an unknown id, too many chords, or a chord another key of its context holds.
    pub fn bind(&mut self, id: &str, chords: Vec<KeyChord>) -> Result<(), KeyBindError> {
        let key = widget_key(id).ok_or_else(|| KeyBindError::Unknown { id: id.to_owned() })?;
        if chords.len() > CHORDS_PER_KEY_MAX {
            return Err(KeyBindError::TooMany { id: key.id });
        }
        for chord in &chords {
            if let Some(holder) = self.holder(key.context, chord).filter(|h| h.id != key.id) {
                return Err(KeyBindError::Taken { chord: chord.clone(), holder });
            }
        }
        self.over.retain(|(k, _)| k.id != key.id);
        self.over.push((key, chords));
        Ok(())
    }

    /// The key `id` back to its default chords.
    ///
    /// # Errors
    ///
    /// [KeyBindError] for an unknown id, or a default chord another key of its context holds now.
    pub fn reset(&mut self, id: &str) -> Result<(), KeyBindError> {
        let key = widget_key(id).ok_or_else(|| KeyBindError::Unknown { id: id.to_owned() })?;
        let defaults: Vec<KeyChord> = key.key.and_then(KeyChord::parse).into_iter().collect();
        self.bind(id, defaults)?;
        self.over.retain(|(k, _)| k.id != key.id);
        Ok(())
    }
}

/// How a host's input maps to what its views do. A host keeps one and gives it to every view.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputMap {
    /// The wheel's keys over the lanes.
    pub wheel: WheelKeys,
    /// The wheel's keys over time's strips: the ruler and a host's strip along time (IX-26).
    pub strips: StripKeys,
    /// The keys the widgets take themselves.
    pub keys: KeyBindings,
}

impl InputMap {
    /// The map of `preset`'s wheel and the widgets' default keys.
    pub fn preset(preset: WheelPreset) -> Self {
        Self {
            wheel: preset.keys(),
            strips: preset.strip_keys(),
            keys: KeyBindings::default(),
        }
    }
}
