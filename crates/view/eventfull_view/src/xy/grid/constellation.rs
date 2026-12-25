//! The decision grid of a modulation: where a receiver decides between two symbols, and the symbols' ideal points.

use core::f64::consts::{FRAC_PI_4, TAU};

use shrink_wrap::prelude::*;

use super::{GridInput, GridLayout, GridWeight, polar};
use crate::series::{DisplayUnit, LaneDigits};
use crate::xy::XyPath;

/// Ideal points nearer than this on screen are left out with the lines between them, in points.
const SYMBOLS_PX: f64 = 7.0;
/// The most samples of a path a fit reads.
const FIT_SAMPLES: usize = 4096;
/// The digits of the level written beside the modulation.
const LEVEL_DIGITS: u8 = 3;

/// A modulation whose decision grid an XY view draws. Values may join; a build draws one it does not know as
/// [XyModulation::Qpsk] ([XyModulation::known]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum XyModulation {
    /// Two phases.
    Bpsk,
    /// Four phases, one in each quadrant.
    #[default]
    Qpsk,
    /// Eight phases, the first at zero.
    Psk8,
    /// A square of 4 by 4.
    Qam16,
    /// A square of 8 by 8.
    Qam64,
    /// A square of 16 by 16.
    Qam256,
}

impl XyModulation {
    /// Every modulation, from the fewest symbols.
    pub const ALL: [Self; 6] = [Self::Bpsk, Self::Qpsk, Self::Psk8, Self::Qam16, Self::Qam64, Self::Qam256];

    /// The modulation itself, or the default for one a newer layout saved that this build does not know.
    pub fn known(self) -> Self {
        match self {
            Self::Unknown(_) => Self::Qpsk,
            m => m,
        }
    }

    /// Its name: "16-QAM".
    pub fn name(self) -> &'static str {
        match self {
            Self::Bpsk => "BPSK",
            Self::Qpsk | Self::Unknown(_) => "QPSK",
            Self::Psk8 => "8-PSK",
            Self::Qam16 => "16-QAM",
            Self::Qam64 => "64-QAM",
            Self::Qam256 => "256-QAM",
        }
    }

    /// The symbols along one side of its square; none for one whose symbols stand on a line or a circle.
    fn side(self) -> Option<u32> {
        match self {
            Self::Bpsk | Self::Psk8 => None,
            Self::Qpsk | Self::Unknown(_) => Some(2),
            Self::Qam16 => Some(4),
            Self::Qam64 => Some(8),
            Self::Qam256 => Some(16),
        }
    }

    /// Its symbols' ideal points, the outermost at x = 1.
    pub fn points(self) -> Vec<[f64; 2]> {
        if let Some(n) = self.side() {
            let at = move |i: u32| f64::from(2 * i) / f64::from(n - 1) - 1.0;
            return (0..n * n).map(|k| [at(k % n), at(k / n)]).collect();
        }
        if self == Self::Bpsk {
            return vec![[1.0, 0.0], [-1.0, 0.0]];
        }
        let phase = |k: u32| {
            let (sin, cos) = (f64::from(k) * FRAC_PI_4).sin_cos();
            [cos, sin]
        };
        (0..8).map(phase).collect()
    }

    /// The level at which its ideal points have the power of `path`'s samples about the origin, every symbol sent as
    /// often; of a long path, of samples spread over it. None for a path without power.
    pub fn fitted_level(self, path: &XyPath) -> Option<f64> {
        let stride = path.len().div_ceil(FIT_SAMPLES).max(1);
        let measured = mean_power((0..path.len()).step_by(stride).filter_map(|i| path.point(i)));
        let ideal = mean_power(self.points().into_iter());
        Some((measured / ideal).sqrt()).filter(|l| l.is_finite() && *l > 0.0)
    }
}

/// The mean square of the distance from the origin; not a number for no points.
fn mean_power(points: impl Iterator<Item = [f64; 2]>) -> f64 {
    let (sum, n) = points.fold((0.0, 0.0), |(sum, n), [x, y]| (sum + x * x + y * y, n + 1.0));
    sum / n
}

impl GridLayout {
    /// The lines between the symbols, their ideal points, the level in the corner and the handle that sets it.
    pub(super) fn constellation(&mut self, input: &GridInput<'_>) {
        let (m, level, t) = (input.modulation.known(), input.level, input.transform);
        if !(level.is_finite() && level > 0.0) {
            return;
        }
        let level_px = level * t.px_per_unit();
        let far = 2.0 * level_px;
        let origin = t.to_screen([0.0, 0.0]);
        let mut spacing_px = level_px;
        if let Some(n) = m.side() {
            let apart = 2.0 * level_px / f64::from(n - 1);
            spacing_px = apart;
            let edge = apart * f64::from(n) / 2.0;
            for i in 0..=n {
                let middle = 2 * i == n;
                if apart < SYMBOLS_PX && !middle && i != 0 && i != n {
                    continue;
                }
                let at = f64::from(i) * apart - edge;
                let weight = if middle { GridWeight::Axis } else { GridWeight::Major };
                let line = |a: [f64; 2]| [origin[0] + a[0], origin[1] + a[1]];
                self.cut(input, (line([at, -edge]), line([at, edge])), weight);
                self.cut(input, (line([-edge, at]), line([edge, at])), weight);
            }
        } else if m == XyModulation::Bpsk {
            self.cut(input, ([origin[0], origin[1] - far], [origin[0], origin[1] + far]), GridWeight::Axis);
        } else {
            for k in 0..8 {
                let d = t.direction((f64::from(k) + 0.5) * FRAC_PI_4);
                self.cut(input, (origin, [origin[0] + d[0] * far, origin[1] + d[1] * far]), GridWeight::Major);
            }
            self.rings.push(polar::arc(origin, level_px, (0.0, TAU)));
        }
        if spacing_px >= SYMBOLS_PX {
            let half = input.size_px.map(|s| s / 2.0);
            let shown = |p: &[f64; 2]| p[0].abs() <= half[0] && p[1].abs() <= half[1];
            let on_screen = m.points().into_iter().map(|p| t.to_screen(p.map(|v| v * level))).filter(shown);
            self.points.extend(on_screen.map(|p| p.map(|v| v as f32)));
        }
        let corner = if m.side().is_some() { [level, level] } else { [level, 0.0] };
        self.handle = Some(t.to_screen(corner).map(|v| v as f32));
        let unit = DisplayUnit::from(input.units[0]);
        let digits = LaneDigits::of_span((0.0, level), None, LEVEL_DIGITS, unit);
        self.corner(input, format!("{} ±{}", m.name(), digits.tick_shown(level, unit)));
    }
}
