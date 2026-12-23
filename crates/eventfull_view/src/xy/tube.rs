//! The phosphors an XY view's light can have (TL-355): real tubes by their names in the JEDEC register, each with its
//! colour, its afterglow and how long it glows.
//!
//! Decay times and colour names follow the register's tables and Hewlett-Packard's application note 25; the tables give
//! peak wavelengths and names, not coordinates, so the colours here are chosen by eye to those.

use exact_units::Nanos;
use shrink_wrap::prelude::*;

/// The flash of a two-layer tube fades this many times as fast as its afterglow.
const FLASH_FASTER: u64 = 16;

/// The phosphor of an XY view's screen. Values may join; a build draws one it does not know as [XyTube::Own]
/// ([XyTube::known]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum XyTube {
    /// No tube: the track's own colour on the theme's ground.
    #[default]
    Own,
    /// Yellowish green, medium.
    P1,
    /// Amber, medium.
    P3,
    /// White, medium.
    P4,
    /// A blue flash that leaves a long yellow-green afterglow.
    P7,
    /// Blue, short.
    P11,
    /// Green, bright and short.
    P31,
    /// Green, long.
    P39,
}

/// The colours of a light as sRGB: where it glows and, near white, where it is brightest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TubeLight {
    /// The glow, in the phosphor's hue.
    pub glow: [u8; 3],
    /// The core of bright light.
    pub hot: [u8; 3],
}

/// What a tube is.
struct Facts {
    name: &'static str,
    used_in: &'static str,
    persistence: Option<Nanos<u64>>,
    light: Option<TubeLight>,
    flash: Option<TubeLight>,
    brightness: f32,
}

const fn light(glow: [u8; 3], hot: [u8; 3]) -> TubeLight {
    TubeLight { glow, hot }
}

/// A tube of one layer whose light falls to a tenth in `persistence`.
const fn tube(name: &'static str, used_in: &'static str, persistence: Nanos<u64>, light: TubeLight) -> Facts {
    Facts {
        name,
        used_in,
        persistence: Some(persistence),
        light: Some(light),
        flash: None,
        brightness: 1.0,
    }
}

impl XyTube {
    /// Every choice, in a menu's order.
    pub const ALL: [Self; 8] = [Self::Own, Self::P1, Self::P31, Self::P39, Self::P3, Self::P11, Self::P4, Self::P7];

    /// The tube itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Own,
            t => t,
        }
    }

    fn facts(self) -> Facts {
        match self {
            Self::Own | Self::Unknown(_) => Facts {
                name: "Own colour",
                used_in: "No tube: the path's own colour on the theme's ground",
                persistence: None,
                light: None,
                flash: None,
                brightness: 1.0,
            },
            Self::P1 => tube(
                "P1",
                "Yellowish green, medium: general purpose oscilloscopes and radar",
                Nanos::new(20_000_000),
                light([0x5c, 0xff, 0x3a], [0xe8, 0xff, 0xde]),
            ),
            Self::P3 => tube(
                "P3",
                "Amber, medium: early radar screens",
                Nanos::new(13_000_000),
                light([0xff, 0xb0, 0x00], [0xff, 0xf2, 0xd0]),
            ),
            Self::P4 => tube(
                "P4",
                "White, medium: black and white television",
                Nanos::new(30_000_000),
                light([0xc4, 0xd6, 0xff], [0xff, 0xff, 0xff]),
            ),
            Self::P7 => Facts {
                flash: Some(light([0x6f, 0x8c, 0xff], [0xea, 0xf0, 0xff])),
                ..tube(
                    "P7",
                    "A blue flash, then a long yellow-green afterglow: radar and slow oscilloscope traces",
                    Nanos::new(3_000_000_000),
                    light([0xc8, 0xf0, 0x3c], [0xfb, 0xff, 0xd8]),
                )
            },
            Self::P11 => Facts {
                brightness: 0.6,
                ..tube(
                    "P11",
                    "Blue, short: photographing oscilloscope traces",
                    Nanos::new(2_000_000),
                    light([0x3f, 0x7d, 0xff], [0xe2, 0xec, 0xff]),
                )
            },
            Self::P31 => Facts {
                brightness: 1.6,
                ..tube(
                    "P31",
                    "Green, bright and short: later general purpose oscilloscopes",
                    Nanos::new(1_000_000),
                    light([0x2e, 0xff, 0xb0], [0xe0, 0xff, 0xf4]),
                )
            },
            Self::P39 => tube(
                "P39",
                "Green, very long: display terminals and slow radar",
                Nanos::new(1_000_000_000),
                light([0x3d, 0xf2, 0x5a], [0xe2, 0xff, 0xe6]),
            ),
        }
    }

    /// Its name: "P31".
    pub fn name(self) -> &'static str {
        self.facts().name
    }

    /// Its light and what it was used in, one line.
    pub fn used_in(self) -> &'static str {
        self.facts().used_in
    }

    /// The time in which its light falls to a tenth, or to a level near it where the tables name another; none without
    /// a tube.
    pub fn persistence(self) -> Option<Nanos<u64>> {
        self.facts().persistence
    }

    /// The colours of its light, its afterglow's where it flashes; none without a tube.
    pub fn light(self) -> Option<TubeLight> {
        self.facts().light
    }

    /// The colours of the flash before the afterglow; none for a tube of one layer.
    pub fn flash(self) -> Option<TubeLight> {
        self.facts().flash
    }

    /// How bright it is beside a [XyTube::P1] under the same beam.
    pub fn brightness(self) -> f32 {
        self.facts().brightness
    }

    /// How long its flash glows while its light glows for `persistence`; the tube's own time stands in for a light that
    /// stays for ever, whose colour still ages.
    pub fn flash_persistence(self, persistence: Option<Nanos<u64>>) -> Option<Nanos<u64>> {
        self.flash()?;
        let glow = persistence.or(self.persistence())?;
        Some(Nanos::new((glow.get() / FLASH_FASTER).max(1)))
    }
}
