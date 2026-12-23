//! How an XY view draws its path (TL-329): lines or phosphor, and how long the phosphor glows, with its tube and the
//! grid under it (TL-355), and the screen it is drawn on (TL-361), as the layout saves them.

use exact_units::Nanos;
use shrink_wrap::prelude::*;

use super::{XyGrid, XyModulation, XyScreen, XyTube};
use crate::time_text::duration_of;

/// The persistences a view offers, in which light falls to a tenth; the last, none, keeps it for ever.
pub const PERSISTENCE_CHOICES: [Option<Nanos<u64>>; 8] = [
    Some(Nanos::new(100_000)),
    Some(Nanos::new(1_000_000)),
    Some(Nanos::new(10_000_000)),
    Some(Nanos::new(100_000_000)),
    Some(Nanos::new(1_000_000_000)),
    Some(Nanos::new(10_000_000_000)),
    Some(Nanos::new(60_000_000_000)),
    None,
];

/// How an XY view draws its path. Values may join; a build draws one it does not know as [XyStyle::Lines]
/// ([XyStyle::known]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum XyStyle {
    /// A line through the samples, as wide and bright everywhere.
    #[default]
    Lines,
    /// The light a beam leaves on a CRT's phosphor: slow stretches and crossings bright, fast strokes faint.
    Phosphor,
}

impl XyStyle {
    /// The style itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Lines,
            s => s,
        }
    }
}

/// How one XY view draws its path, by the view's name in the layout.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct XyDef<'i> {
    /// The view's name, the host's own.
    pub view: &'i str,
    /// Lines or phosphor.
    pub style: XyStyle,
    /// The time in which the phosphor's light falls to a tenth; none keeps it for ever. Kept while the view draws
    /// lines.
    pub persistence: Option<Nanos<u64>>,
    /// The phosphor's tube (TL-355). Kept while the view draws lines.
    #[default = XyTube::Own]
    #[since = "w5.32"]
    pub tube: XyTube,
    /// The grid under the path (TL-355).
    #[default = XyGrid::None]
    #[since = "w5.32"]
    pub grid: XyGrid,
    /// The grid's strength in percent (TL-355), 0 for a grid that does not show. More than 100 reads as 100.
    #[default = 50]
    #[since = "w5.32"]
    pub grid_strength: u8,
    /// Whose decision grid [XyGrid::Constellation] draws (TL-355).
    #[default = XyModulation::Qpsk]
    #[since = "w5.32"]
    pub modulation: XyModulation,
    /// The world x of the constellation's outermost points (TL-355); none fits them to the path.
    #[default = None]
    #[since = "w5.32"]
    pub constellation_level: Option<f64>,
    /// The ground the path is drawn on (TL-361).
    #[default = XyScreen::AsTube]
    #[since = "w5.33"]
    pub screen: XyScreen,
    /// How much the screen looks like glass in percent (TL-361), 0 for a flat one. More than 100 reads as 100.
    #[default = 0]
    #[since = "w5.33"]
    pub glass: u8,
    /// Whether the stretch selected on the timeline is outlined on the path (TL-361).
    #[default = true]
    #[since = "w5.33"]
    pub selection: bool,
}

impl XyDefOwned {
    /// View `view` drawn as `look`.
    pub fn new(view: impl Into<String>, look: XyLook) -> Self {
        Self {
            view: view.into(),
            style: look.style,
            persistence: look.persistence,
            tube: look.tube,
            grid: look.grid.kind,
            grid_strength: look.grid.strength,
            modulation: look.grid.modulation,
            constellation_level: look.grid.level,
            screen: look.screen,
            glass: look.glass,
            selection: look.selection,
        }
    }

    /// How the view draws its path.
    pub fn look(&self) -> XyLook {
        XyLook {
            style: self.style.known(),
            persistence: self.persistence,
            tube: self.tube.known(),
            grid: XyGridLook {
                kind: self.grid.known(),
                strength: self.grid_strength.min(100),
                modulation: self.modulation.known(),
                level: self.constellation_level.filter(|l| l.is_finite() && *l > 0.0),
            },
            screen: self.screen.known(),
            glass: self.glass.min(100),
            selection: self.selection,
        }
    }
}

/// How an XY view draws its path.
///
/// By default lines without a grid, and phosphor in the path's own colour that keeps its light once it is chosen, on a
/// flat screen that suits it, the selected stretch outlined.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XyLook {
    /// Lines or phosphor.
    pub style: XyStyle,
    /// The time in which the phosphor's light falls to a tenth; none keeps it for ever.
    pub persistence: Option<Nanos<u64>>,
    /// The phosphor's tube.
    pub tube: XyTube,
    /// The grid under the path.
    pub grid: XyGridLook,
    /// The ground the path is drawn on, lines too.
    pub screen: XyScreen,
    /// How much the screen looks like a tube's glass, 0 to 100 percent: darker towards rounded corners, with the beam's
    /// light spread faintly around bright parts.
    pub glass: u8,
    /// Whether the stretch selected on the timeline is outlined on the path.
    pub selection: bool,
}

impl Default for XyLook {
    fn default() -> Self {
        Self {
            style: XyStyle::default(),
            persistence: None,
            tube: XyTube::default(),
            grid: XyGridLook::default(),
            screen: XyScreen::default(),
            glass: 0,
            selection: true,
        }
    }
}

impl XyLook {
    /// The look with `tube` chosen: phosphor, glowing as long as the tube does. The path's own colour leaves the
    /// persistence as it is.
    pub fn with_tube(self, tube: XyTube) -> Self {
        Self {
            style: XyStyle::Phosphor,
            persistence: tube.persistence().or(self.persistence),
            tube,
            ..self
        }
    }

    /// The look with grid `kind` chosen; a strength of nothing goes back to the usual one, so the choice shows.
    pub fn with_grid(self, kind: XyGrid) -> Self {
        let strength = if self.grid.strength == 0 {
            GRID_STRENGTH
        } else {
            self.grid.strength
        };
        Self { grid: XyGridLook { kind, strength, ..self.grid }, ..self }
    }
}

/// The strength of a grid nobody set, in percent.
pub const GRID_STRENGTH: u8 = 50;

/// The grid under an XY view's path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XyGridLook {
    /// Which grid.
    pub kind: XyGrid,
    /// How strong it is drawn, 0 to 100 percent.
    pub strength: u8,
    /// Whose decision grid [XyGrid::Constellation] draws.
    pub modulation: XyModulation,
    /// The world x of the constellation's outermost points; none fits them to the path.
    pub level: Option<f64>,
}

impl Default for XyGridLook {
    fn default() -> Self {
        Self {
            kind: XyGrid::None,
            strength: GRID_STRENGTH,
            modulation: XyModulation::Qpsk,
            level: None,
        }
    }
}

/// A persistence as its menu writes it: "10 ms", "For ever".
pub fn persistence_text(p: Option<Nanos<u64>>) -> String {
    p.map_or_else(|| "For ever".to_owned(), |p| duration_of(i128::from(p.get()), 1_000_000_000).to_string())
}
