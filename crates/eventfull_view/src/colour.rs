//! A lane's colour (TL-161): a shade of a colour family, or a colour a person picked.
//!
//! A producer hints a family and a channel key ([ColourHint]); the view maps the key to one of the family's
//! [SHADES], the same shade for the same key in every run and session, whatever the lanes' order. A person's choice in
//! the layout ([LaneDef::colour](crate::LaneDef::colour)) wins over the hint; a lane with neither keeps the theme's
//! category palette. A lane of several channels takes consecutive shades of its family from its own. The theme of the
//! painters holds each family's shades in a light and a dark value.

use shrink_wrap::prelude::*;

use eventfull_core::{ColourFamily, ColourHint};

/// How many shades each colour family has.
pub const SHADES: u8 = 4;

/// A lane's colour: a family's shade, or a colour a person picked.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum LaneColour {
    /// Shade `shade` of `family`, counted modulo [SHADES]: 0 stands out most against the lane's background.
    Shade {
        /// The family.
        family: ColourFamily,
        /// The shade in it.
        shade: u8,
    },
    /// A colour of its own, `0xRRGGBB` in sRGB, the same in the light and the dark theme.
    Custom {
        /// The colour, `0xRRGGBB`.
        rgb: u32,
    },
}

impl LaneColour {
    /// The shade the view gives a producer's `hint`: its key modulo [SHADES], so a key keeps its shade everywhere.
    ///
    /// # Panics
    ///
    /// Never: a key modulo [SHADES] fits a `u8`.
    pub fn of_hint(hint: ColourHint) -> Self {
        let shade = u8::try_from(hint.key % u32::from(SHADES)).expect("less than SHADES");
        Self::Shade { family: hint.family, shade }
    }

    /// The colour of a lane: the person's `chosen` one, else the one of the producer's `hint`; none for neither, where
    /// the lane keeps the theme's category palette. A choice of a newer version, unknown here, is passed over.
    pub fn of_lane(hint: Option<ColourHint>, chosen: Option<Self>) -> Option<Self> {
        chosen.filter(|c| !matches!(c, Self::Unknown(_))).or_else(|| hint.map(Self::of_hint))
    }

    /// The colour of channel `channel` of a lane in this colour: a shade `channel` steps on in its family, wrapping
    /// after the last; any other colour is every channel's.
    ///
    /// # Panics
    ///
    /// Never: a channel modulo [SHADES] fits a `u8`.
    #[must_use]
    pub fn channel(self, channel: usize) -> Self {
        match self {
            Self::Shade { family, shade } => {
                let step = u8::try_from(channel % usize::from(SHADES)).expect("less than SHADES");
                Self::Shade { family, shade: (shade % SHADES + step) % SHADES }
            }
            Self::Custom { .. } | Self::Unknown(_) => self,
        }
    }

    /// The shade's place in its family, `0..SHADES`; none for any other colour.
    pub fn shade(self) -> Option<usize> {
        match self {
            Self::Shade { shade, .. } => Some(usize::from(shade % SHADES)),
            Self::Custom { .. } | Self::Unknown(_) => None,
        }
    }

    /// A custom colour from its sRGB channels.
    pub fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::Custom { rgb: u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b) }
    }

    /// A custom colour's sRGB channels; none for any other colour.
    pub fn custom_rgb(self) -> Option<[u8; 3]> {
        match self {
            Self::Custom { rgb } => {
                let [_, r, g, b] = rgb.to_be_bytes();
                Some([r, g, b])
            }
            Self::Shade { .. } | Self::Unknown(_) => None,
        }
    }

    /// Its name for people: "sensors 2", "custom #3a7bd5"; "unknown" for a colour of a newer version.
    pub fn name(self) -> String {
        match self {
            Self::Shade { family, shade } => format!("{} {}", family.name(), shade % SHADES + 1),
            Self::Custom { rgb } => format!("custom #{:06x}", rgb & 0x00ff_ffff),
            Self::Unknown(_) => "unknown".to_owned(),
        }
    }
}
