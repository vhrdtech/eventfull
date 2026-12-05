//! The input mapping a host picks (IX-23, the first piece of IX-11's table): one for every view of the host.
//!
//! A key may mean different things in different contexts. Over time (a timeline) the wheel's keys scroll, hurry or
//! zoom as [WheelKeys] says. Over a picture or a plane every wheel zooms, and only [WheelKeys::fast] changes it.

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

/// Which key does what to the wheel over time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WheelKeys {
    /// Zooms time about the pointer.
    pub zoom: WheelKey,
    /// Scrolls time, whichever way the wheel turned.
    pub along: WheelKey,
    /// Moves [FAST_WHEEL](crate::arrange::FAST_WHEEL) times as far.
    pub fast: WheelKey,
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
            Self::Eventfull => WheelKeys {
                zoom: WheelKey::Command,
                along: WheelKey::Shift,
                fast: WheelKey::Alt,
            },
            Self::Resolve => WheelKeys {
                zoom: WheelKey::Alt,
                along: WheelKey::Command,
                fast: WheelKey::Shift,
            },
        }
    }
}

/// How a host's input maps to what its views do. A host keeps one and gives it to every view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct InputMap {
    /// The wheel's preset.
    pub wheel: WheelPreset,
}
