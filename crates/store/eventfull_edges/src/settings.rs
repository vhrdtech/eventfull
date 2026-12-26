//! What edges are found with: the level and its hysteresis, the direction, the channel and the span.

use eventfull_time::TickSpan;
use shrink_wrap::prelude::*;

/// The level a signal crosses at an edge, in the unit of the track: volts on a lane of volts.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Level {
    /// The value an edge crosses.
    pub at: f64,
    /// How far past the level the signal goes on either side before an edge counts, so that noise on a slope makes one
    /// edge; 0: any crossing counts.
    pub hysteresis: f64,
}

/// Which edges are written.
#[derive_shrink_wrap(borrowed, owned, ww_repr = u8, derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub enum Direction {
    /// Those where the signal rises.
    Rising,
    /// Those where the signal falls.
    Falling,
    /// All.
    Both,
}

impl Direction {
    /// Whether it takes an edge that rises, or else falls.
    pub fn takes(self, rising: bool) -> bool {
        match self {
            Self::Rising => rising,
            Self::Falling => !rising,
            Self::Both => true,
            // of a newer version: refused by [Settings::check]
            Self::Unknown(_) => false,
        }
    }
}

/// The settings of one edges result: a rerun with other settings is another run.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Settings {
    /// The input's channel read, from 0.
    pub channel: u32,
    /// The level crossed. None: the input is a series of bits, whose edges are where a bit differs from the one before.
    pub level: Option<Level>,
    /// Which edges are written.
    pub direction: Direction,
    /// Which of several edges results of one input this is: 0 the first, any other number an events track of its own
    /// beside it ([derived_dimensions](eventfull_store::describe::derived_dimensions)).
    pub instance: u32,
    /// The stretch of the input read, on its clock: only samples whose ticks lie in it. None: all of it.
    pub span: Option<TickSpan>,
}

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// The level or its hysteresis is not a finite number, or the hysteresis is under 0.
    Level,
    /// The input's samples are numbers and no level is set.
    NoLevel,
    /// The input's samples are bits, which have no level.
    BitsLevel,
    /// The direction is one of a newer version.
    Direction,
    /// The span is empty.
    Span,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Level => "the level or its hysteresis is no finite number, or the hysteresis is under 0",
            Self::NoLevel => "the input's samples are numbers, so an edge needs the level it crosses",
            Self::BitsLevel => "the input's samples are bits, which cross no level",
            Self::Direction => "the direction is one a newer version knows",
            Self::Span => "the span is empty",
        })
    }
}

impl std::error::Error for SettingsError {}

impl Default for Settings {
    /// Every edge of the bits of channel 0.
    fn default() -> Self {
        Self {
            channel: 0,
            level: None,
            direction: Direction::Both,
            instance: 0,
            span: None,
        }
    }
}

impl Settings {
    /// Every edge of channel 0 at the level `at`, with `hysteresis` on either side, both in the unit of the track.
    pub fn at(at: f64, hysteresis: f64) -> Self {
        Self { level: Some(Level { at, hysteresis }), ..Self::default() }
    }

    /// Refused when a field is out of its range.
    pub fn check(&self) -> Result<(), SettingsError> {
        if let Some(Level { at, hysteresis }) = self.level
            && !(at.is_finite() && hysteresis.is_finite() && hysteresis >= 0.0)
        {
            return Err(SettingsError::Level);
        }
        if matches!(self.direction, Direction::Unknown(_)) {
            return Err(SettingsError::Direction);
        }
        if self.span.is_some_and(|s| s.start() >= s.end()) {
            return Err(SettingsError::Span);
        }
        Ok(())
    }
}
