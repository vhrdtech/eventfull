//! How an XY view draws its path (TL-329): lines or phosphor, and how long the phosphor glows, as the layout saves it.

use exact_units::Nanos;
use shrink_wrap::prelude::*;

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
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct XyDef<'i> {
    /// The view's name, the host's own.
    pub view: &'i str,
    /// Lines or phosphor.
    pub style: XyStyle,
    /// The time in which the phosphor's light falls to a tenth; none keeps it for ever. Kept while the view draws
    /// lines.
    pub persistence: Option<Nanos<u64>>,
}

impl XyDefOwned {
    /// View `view` drawn as `look`.
    pub fn new(view: impl Into<String>, look: XyLook) -> Self {
        Self {
            view: view.into(),
            style: look.style,
            persistence: look.persistence,
        }
    }

    /// How the view draws its path.
    pub fn look(&self) -> XyLook {
        XyLook { style: self.style.known(), persistence: self.persistence }
    }
}

/// How an XY view draws its path: by default lines, and phosphor that keeps its light once it is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct XyLook {
    /// Lines or phosphor.
    pub style: XyStyle,
    /// The time in which the phosphor's light falls to a tenth; none keeps it for ever.
    pub persistence: Option<Nanos<u64>>,
}

/// A persistence as its menu writes it: "10 ms", "For ever".
pub fn persistence_text(p: Option<Nanos<u64>>) -> String {
    p.map_or_else(|| "For ever".to_owned(), |p| duration_of(i128::from(p.get()), 1_000_000_000).to_string())
}
