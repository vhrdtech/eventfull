//! A lane's colour (TL-161): a shade of a colour family, or a colour a person picked.
//!
//! A producer hints a family and a channel key ([ColourHint]); the view maps the key to one of the family's
//! [SHADES], the same shade for the same key in every run and session, whatever the lanes' order. A person's choice in
//! the layout ([LaneDef::colour](crate::LaneDef::colour)) wins over the hint; a lane with neither keeps the theme's
//! category palette. A lane of several channels takes consecutive shades of its family from its own; in a custom
//! colour, steps of lightness. The theme of the painters holds each family's shades in a light and a dark value.

use shrink_wrap::prelude::*;

use eventfull_core::{ColourFamily, ColourHint};

/// How many shades each colour family has.
pub const SHADES: u8 = 4;

/// How far each further channel of a lane in a custom colour moves toward white or black, in percent.
pub const CUSTOM_STEP_PERCENT: u32 = 22;

/// The luma, 0 to 255, from which a custom colour counts as light: its further channels step toward black.
const LIGHT_FROM: u32 = 140;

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
    /// after the last; a custom colour [CUSTOM_STEP_PERCENT] of the way to white per step, or to black for a light
    /// colour, so the channels stay apart; wrapping after [SHADES] steps as a family does. A colour of a newer version
    /// is every channel's.
    ///
    /// # Panics
    ///
    /// Never: a channel modulo [SHADES] fits a `u8`.
    #[must_use]
    pub fn channel(self, channel: usize) -> Self {
        let step = u8::try_from(channel % usize::from(SHADES)).expect("less than SHADES");
        match self {
            Self::Shade { family, shade } => Self::Shade { family, shade: (shade % SHADES + step) % SHADES },
            Self::Custom { rgb } => {
                let [_, r, g, b] = rgb.to_be_bytes();
                // the sRGB weights of luma, in eighths: a light colour steps darker, a dark one lighter
                let light = 2 * u32::from(r) + 5 * u32::from(g) + u32::from(b) > 8 * LIGHT_FROM;
                let to: u32 = if light { 0 } else { 255 };
                let share = u32::from(step) * CUSTOM_STEP_PERCENT;
                let mix = |v: u8| {
                    let v = u32::from(v);
                    let mixed = if to > v {
                        v + (to - v) * share / 100
                    } else {
                        v - (v - to) * share / 100
                    };
                    u8::try_from(mixed).expect("between the value and 0 or 255")
                };
                Self::rgb(mix(r), mix(g), mix(b))
            }
            Self::Unknown(_) => self,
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
