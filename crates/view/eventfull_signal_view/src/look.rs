//! How a stretch of a signal looks: [Look] and [MarkKind].

use eventfull_signal::{GapCause, Level, LevelSet, Levels};

/// How a stretch of a signal is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Look {
    /// Nothing is there: before the signal began, or not told yet.
    Nothing,
    /// A wire at 0.
    Low,
    /// A wire at L, pulled low.
    WeakLow,
    /// A wire at 1.
    High,
    /// A wire at H, pulled high.
    WeakHigh,
    /// Every wire at Z, not driven.
    Open,
    /// A wire at X, U or `-`.
    Unknown,
    /// A wire at W, and none at X, U or `-`.
    WeakUnknown,
    /// The value of a bus.
    Band,
    /// The value of a bus whose wires are only pulled.
    WeakBand,
    /// Changes too close to tell apart.
    Mixed,
    /// The signal is not known, and why; None where the stretch is too short to ask.
    Gap(Option<GapCause>),
}

impl Look {
    /// Whether it is a level or a value, one that holds over the stretch.
    pub fn is_level(self) -> bool {
        !matches!(self, Self::Nothing | Self::Mixed | Self::Gap(_))
    }

    /// The mark that keeps a narrow stretch of it visible; None where it needs none.
    pub(crate) fn mark(self) -> Option<MarkKind> {
        match self {
            Self::Unknown | Self::WeakUnknown => Some(MarkKind::Unknown),
            Self::Open => Some(MarkKind::Open),
            _ => None,
        }
    }
}

/// What a mark over a row says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MarkKind {
    /// The signal changed and was back within one tick.
    Pulse,
    /// A wire was at Z there.
    Open,
    /// A wire was at X, U, W or `-` there.
    Unknown,
}

/// The levels that say nothing certain: X, U, W and `-`.
const UNKNOWN: [Level; 4] = [Level::X, Level::U, Level::DontCare, Level::W];

/// Whether a wire was at a level that says nothing certain.
pub(crate) fn has_unknown(seen: LevelSet) -> bool {
    UNKNOWN.iter().any(|l| seen.holds(*l))
}

/// The marks that levels `seen` among changes need.
pub(crate) fn marks_of(seen: LevelSet) -> impl Iterator<Item = MarkKind> {
    let open = seen.holds(Level::Z).then_some(MarkKind::Open);
    let unknown = has_unknown(seen).then_some(MarkKind::Unknown);
    open.into_iter().chain(unknown)
}

/// How a signal of `width` wires at `levels` looks.
pub fn look_of(levels: Levels<'_>, width: u32) -> Look {
    let seen = levels.seen(width);
    let holds = |levels: &[Level]| levels.iter().any(|l| seen.holds(*l));
    let is_strong = holds(&[Level::Zero, Level::One]);
    let is_weak = holds(&[Level::L, Level::H]);
    if holds(&[Level::X, Level::U, Level::DontCare]) {
        Look::Unknown
    } else if holds(&[Level::W]) {
        Look::WeakUnknown
    } else if !is_strong && !is_weak {
        Look::Open
    } else if width > 1 {
        if is_strong { Look::Band } else { Look::WeakBand }
    } else if seen.holds(Level::One) {
        Look::High
    } else if seen.holds(Level::Zero) {
        Look::Low
    } else if seen.holds(Level::H) {
        Look::WeakHigh
    } else {
        Look::WeakLow
    }
}
