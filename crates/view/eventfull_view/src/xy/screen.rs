//! The screens an XY view's path can be drawn on (TL-361), apart from the light it is drawn in: the theme's ground, black,
//! and real tubes' faces as they look with the beam off.
//!
//! A phosphor is a pale powder, so a tube's face is not black: it is as light as the room makes it, and the filter before
//! it decides how dark. Which filters were fitted follows Hewlett-Packard's application note 25 and the lists of
//! Tektronix's parts; neither gives colours, so the ones here are chosen by eye.

use shrink_wrap::prelude::*;

/// The ground an XY view draws on. Values may join; a build draws one it does not know as [XyScreen::AsTube]
/// ([XyScreen::known]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum XyScreen {
    /// What the light needs: a dark screen under a tube, otherwise the theme's ground.
    #[default]
    AsTube,
    /// The theme's ground, whatever the tube.
    Theme,
    /// Black.
    Black,
    /// A green phosphor behind clear glass.
    Clear,
    /// A green phosphor behind a green filter.
    Green,
    /// A green phosphor behind a blue filter.
    Blue,
    /// A long-glowing phosphor behind an amber filter.
    Amber,
    /// The blue phosphor P11 behind clear glass.
    P11,
    /// The white phosphor P4 without a filter.
    P4,
    /// The yellow layer of P7 without a filter.
    P7,
}

/// What a screen is.
struct Facts {
    name: &'static str,
    used_in: &'static str,
    ground: Option<[u8; 3]>,
}

const fn face(name: &'static str, used_in: &'static str, ground: [u8; 3]) -> Facts {
    Facts { name, used_in, ground: Some(ground) }
}

impl XyScreen {
    /// Every choice, in a menu's order.
    pub const ALL: [Self; 10] = [
        Self::AsTube,
        Self::Theme,
        Self::Black,
        Self::Clear,
        Self::Green,
        Self::Blue,
        Self::Amber,
        Self::P11,
        Self::P4,
        Self::P7,
    ];

    /// The screen itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::AsTube,
            s => s,
        }
    }

    fn facts(self) -> Facts {
        match self {
            Self::AsTube | Self::Unknown(_) => Facts {
                name: "As the tube",
                used_in: "A dark screen under a tube's light, the theme's ground under the path's own colour",
                ground: None,
            },
            Self::Theme => Facts {
                name: "Theme",
                used_in: "The theme's ground under every tube; on the light theme a tube draws in a darker shade of its colour",
                ground: None,
            },
            Self::Black => face("Black", "Plain black: no real screen, the most contrast", [0, 0, 0]),
            Self::Clear => face(
                "P31 clear",
                "Grey green, P31 or P1 behind clear glass: HP oscilloscopes with the graticule inside the tube",
                [0x2b, 0x36, 0x30],
            ),
            Self::Green => face(
                "Green filter",
                "Deep green, a green filter that passes the trace and holds back the room: HP and Tektronix oscilloscopes",
                [0x06, 0x22, 0x12],
            ),
            Self::Blue => face(
                "Blue filter",
                "Deep blue green, P31 behind a blue filter: Tektronix 7603, 7854 and 2236",
                [0x08, 0x1f, 0x2b],
            ),
            Self::Amber => face(
                "Amber filter",
                "Dark amber, a filter that passes a slow afterglow alone: HP oscilloscopes with P2 or P7",
                [0x2a, 0x17, 0x04],
            ),
            Self::P11 => face(
                "P11 clear",
                "Blue grey, P11 behind clear glass: oscilloscopes with a camera on the screen",
                [0x28, 0x2f, 0x3d],
            ),
            Self::P4 => face(
                "P4 bare",
                "Grey white, P4 without a filter: early television tubes in a lit room",
                [0xd3, 0xd6, 0xd2],
            ),
            Self::P7 => face("P7 bare", "Pale yellow, P7 without a filter: radar tubes in a lit room", [0xe6, 0xe2, 0xb6]),
        }
    }

    /// Its name: "Blue filter".
    pub fn name(self) -> &'static str {
        self.facts().name
    }

    /// Its colour and where it was used, one line.
    pub fn used_in(self) -> &'static str {
        self.facts().used_in
    }

    /// The colour of its middle as sRGB with the beam off; none where the theme or the tube decides.
    pub fn ground(self) -> Option<[u8; 3]> {
        self.facts().ground
    }
}
