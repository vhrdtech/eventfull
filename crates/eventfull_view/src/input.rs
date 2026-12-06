//! The input mapping a host keeps (IX-11, IX-23): one for every view of the host, from a preset or bound by hand.
//!
//! A key may mean different things in different contexts. Over time (a timeline) the wheel's keys scroll, hurry or
//! zoom as [WheelKeys] says. Over a picture or a plane every wheel zooms, and only the [WheelGesture::Fast] key changes
//! it. The keys the widgets take themselves ([WIDGET_KEYS]) each belong to a [KeyContext]; [KeyBindings] holds the
//! host's chords over their defaults, one chord to one key per context.

use core::fmt;

use crate::edit::KeyChord;

/// A key held while the wheel turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WheelKey {
    /// Ctrl, Cmd on a Mac.
    Command,
    /// Alt, Option on a Mac.
    Alt,
    /// Shift.
    Shift,
}

impl WheelKey {
    /// Every key, in the order a settings page lists them.
    pub const ALL: [Self; 3] = [Self::Command, Self::Alt, Self::Shift];

    /// Its name as [KeyChord::parse] reads a modifier: `Ctrl`, `Alt`, `Shift`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Command => "Ctrl",
            Self::Alt => "Alt",
            Self::Shift => "Shift",
        }
    }

    /// The key named `name`, `Cmd` for [Self::Command] too.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Cmd" => Some(Self::Command),
            _ => Self::ALL.into_iter().find(|k| k.name() == name),
        }
    }
}

/// What a turn of the wheel with a key held does over time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WheelGesture {
    /// Zooms time about the pointer.
    Zoom,
    /// Scrolls time, whichever way the wheel turned.
    Along,
    /// Moves [FAST_WHEEL](crate::arrange::FAST_WHEEL) times as far; over a picture, zooms as far.
    Fast,
}

impl WheelGesture {
    /// Every gesture, in the order a settings page lists them.
    pub const ALL: [Self; 3] = [Self::Zoom, Self::Along, Self::Fast];

    /// Its stable id, which a host saves a binding by.
    pub fn id(self) -> &'static str {
        match self {
            Self::Zoom => "wheel.zoom",
            Self::Along => "wheel.along",
            Self::Fast => "wheel.fast",
        }
    }

    /// The gesture with [Self::id] `id`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.id() == id)
    }

    /// What a settings page shows.
    pub fn title(self) -> &'static str {
        match self {
            Self::Zoom => "Zoom time",
            Self::Along => "Scroll time",
            Self::Fast => "Five times as far",
        }
    }
}

/// Which key does what to the wheel over time: three keys, none held for two gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WheelKeys {
    zoom: WheelKey,
    along: WheelKey,
    fast: WheelKey,
}

/// A key asked for a wheel gesture while another gesture holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WheelKeysError {
    /// The key.
    pub key: WheelKey,
    /// The gesture that holds it.
    pub holder: WheelGesture,
    /// The gesture it was asked for.
    pub asked: WheelGesture,
}

impl fmt::Display for WheelKeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+Wheel is held by {}", self.key.name(), self.holder.title())
    }
}

impl core::error::Error for WheelKeysError {}

impl WheelKeys {
    /// `zoom` zooms, `along` scrolls time, `fast` hurries.
    ///
    /// # Errors
    ///
    /// [WheelKeysError] when one key is given for two gestures.
    pub const fn new(zoom: WheelKey, along: WheelKey, fast: WheelKey) -> Result<Self, WheelKeysError> {
        if same(zoom, along) {
            return Err(WheelKeysError {
                key: zoom,
                holder: WheelGesture::Zoom,
                asked: WheelGesture::Along,
            });
        }
        if same(zoom, fast) {
            return Err(WheelKeysError { key: zoom, holder: WheelGesture::Zoom, asked: WheelGesture::Fast });
        }
        if same(along, fast) {
            return Err(WheelKeysError {
                key: along,
                holder: WheelGesture::Along,
                asked: WheelGesture::Fast,
            });
        }
        Ok(Self { zoom, along, fast })
    }

    /// The key that zooms time.
    pub fn zoom(self) -> WheelKey {
        self.zoom
    }

    /// The key that scrolls time.
    pub fn along(self) -> WheelKey {
        self.along
    }

    /// The key that moves [FAST_WHEEL](crate::arrange::FAST_WHEEL) times as far.
    pub fn fast(self) -> WheelKey {
        self.fast
    }

    /// The key of `gesture`.
    pub fn key(self, gesture: WheelGesture) -> WheelKey {
        match gesture {
            WheelGesture::Zoom => self.zoom,
            WheelGesture::Along => self.along,
            WheelGesture::Fast => self.fast,
        }
    }

    /// The gesture `key` does, if any.
    pub fn gesture(self, key: WheelKey) -> Option<WheelGesture> {
        WheelGesture::ALL.into_iter().find(|g| self.key(*g) == key)
    }

    /// These keys with `key` for `gesture`, bound by hand.
    ///
    /// # Errors
    ///
    /// [WheelKeysError] naming the gesture that holds `key` already: bind that one to another key first.
    pub fn with(self, gesture: WheelGesture, key: WheelKey) -> Result<Self, WheelKeysError> {
        if let Some(holder) = self.gesture(key).filter(|h| *h != gesture) {
            return Err(WheelKeysError { key, holder, asked: gesture });
        }
        let mut keys = self;
        match gesture {
            WheelGesture::Zoom => keys.zoom = key,
            WheelGesture::Along => keys.along = key,
            WheelGesture::Fast => keys.fast = key,
        }
        Ok(keys)
    }

    /// These keys with `key` for `gesture`, and the gesture that held `key` given `gesture`'s key before: three keys
    /// for three gestures, so a settings page changes one by swapping two. The gesture that changed with it, if any.
    pub fn swapped(self, gesture: WheelGesture, key: WheelKey) -> (Self, Option<WheelGesture>) {
        let old = self.key(gesture);
        let holder = self.gesture(key).filter(|h| *h != gesture);
        let mut keys = self;
        for (g, k) in [(Some(gesture), key), (holder, old)] {
            match g {
                Some(WheelGesture::Zoom) => keys.zoom = k,
                Some(WheelGesture::Along) => keys.along = k,
                Some(WheelGesture::Fast) => keys.fast = k,
                None => {}
            }
        }
        (keys, holder)
    }

    /// The preset these keys are, if they are one.
    pub fn preset(self) -> Option<WheelPreset> {
        WheelPreset::ALL.into_iter().find(|p| p.keys() == self)
    }
}

impl Default for WheelKeys {
    fn default() -> Self {
        WheelPreset::default().keys()
    }
}

const fn same(a: WheelKey, b: WheelKey) -> bool {
    a as u8 == b as u8
}

/// A named set of [WheelKeys].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WheelPreset {
    /// eventfull's (TL-145): Ctrl zooms, Shift scrolls time, Alt goes faster.
    #[default]
    Eventfull,
    /// DaVinci Resolve's: Ctrl scrolls time, Alt zooms, Shift goes faster.
    Resolve,
}

impl WheelPreset {
    /// Every preset, in the order a settings page lists them.
    pub const ALL: [Self; 2] = [Self::Eventfull, Self::Resolve];

    /// Its stable id, which a host saves its pick by.
    pub fn id(self) -> &'static str {
        match self {
            Self::Eventfull => "eventfull",
            Self::Resolve => "resolve",
        }
    }

    /// The preset with [Self::id] `id`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    /// What a settings page shows.
    pub fn title(self) -> &'static str {
        match self {
            Self::Eventfull => "eventfull",
            Self::Resolve => "DaVinci Resolve",
        }
    }

    /// Its keys.
    pub fn keys(self) -> WheelKeys {
        match self {
            Self::Eventfull => EVENTFULL_WHEEL,
            Self::Resolve => RESOLVE_WHEEL,
        }
    }
}

const EVENTFULL_WHEEL: WheelKeys = match WheelKeys::new(WheelKey::Command, WheelKey::Shift, WheelKey::Alt) {
    Ok(k) => k,
    // spirit-level: allow(panic-in-library) a const item: a clash fails the build, never a run
    Err(_) => panic!("eventfull's wheel keys differ"),
};

const RESOLVE_WHEEL: WheelKeys = match WheelKeys::new(WheelKey::Alt, WheelKey::Command, WheelKey::Shift) {
    Ok(k) => k,
    // spirit-level: allow(panic-in-library) a const item: a clash fails the build, never a run
    Err(_) => panic!("Resolve's wheel keys differ"),
};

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
    key("transport.play_pause", "Play or pause", TRANSPORT_KEYS, Some("Space")),
    key("transport.reverse", "Play backward", TRANSPORT_KEYS, Some("J")),
    key("transport.pause", "Pause", TRANSPORT_KEYS, Some("K")),
    key("transport.forward", "Play forward", TRANSPORT_KEYS, Some("L")),
    key("lanes.jump_before", "Jump to the data before", LANE_KEYS, Some("OpenBracket")),
    key("lanes.jump_after", "Jump to the data after", LANE_KEYS, Some("CloseBracket")),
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
pub fn widget_key(id: &str) -> Option<&'static WidgetKey> {
    WIDGET_KEYS.iter().find(|k| k.id == id)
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
    /// The wheel's keys.
    pub wheel: WheelKeys,
    /// The keys the widgets take themselves.
    pub keys: KeyBindings,
}

impl InputMap {
    /// The map of `preset`'s wheel and the widgets' default keys.
    pub fn preset(preset: WheelPreset) -> Self {
        Self { wheel: preset.keys(), keys: KeyBindings::default() }
    }
}
