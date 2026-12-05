//! How finely a quantity field of a record is known, and so how it is written (TL-173).
//!
//! An integer-stored quantity (a `Fixed` or `Coded` of integers, a `Quantity` holding one) has a step, its scale or
//! prefix: no digit is finer than the step.
//!
//! A float declares no step: an API bundle holds none for it. It is known to its type's decimal digits
//! (`f32::DIGITS`, `f64::DIGITS`) of the largest magnitude among the quantities of its dimension beside it, in the
//! same struct, variant, tuple or sequence. A float with no larger neighbour is written as it is.
//!
//! A value under half its resolution is written as about 0, "≈0 mm", in the prefix of the step or of that neighbour,
//! never in one chosen from the value itself; only a value that is 0 is written "0 mm".

use ww_quantity::DynQuantity;
use ww_self::{ApiBundleOwned, NumericBaseType, TypeOwned, ValueOwned};

use crate::series::{DisplayUnit, LaneDigits};

/// Neighbours of a field looked at for the largest of their dimension.
const PEERS_MAX: usize = 256;

/// How finely a quantity's number is known.
#[derive(Debug, Clone)]
pub(super) enum Resolution {
    /// Stored as an integer: its step, in the unit.
    Step(f64),
    /// Stored as a float of this many decimal digits, in a unit `factor` SI units large.
    Float {
        digits: u32,
        dim: exact_units::DimOwned,
        factor: f64,
    },
    /// Nothing to go by: a float point on a scale, or of a unit without a dimension or factor.
    Unknown,
}

impl Resolution {
    /// That of `q`.
    pub(super) fn of(q: &DynQuantity) -> Self {
        let float_digits = match q.value.ty() {
            NumericBaseType::F32 => Some(f32::DIGITS),
            NumericBaseType::F64 => Some(f64::DIGITS),
            _ => None,
        };
        match (float_digits, &q.origin) {
            (None, None) => Self::Step(q.prefix.scale_f64(1.0)),
            (None, Some(origin)) => origin.step.checked_to_f64().map_or(Self::Unknown, |s| Self::Step(q.prefix.scale_f64(1.0) / s)),
            (Some(digits), None) => match (q.unit.dim(), q.unit.factor()) {
                (Some(dim), Some(factor)) => Self::Float { digits, dim, factor },
                _ => Self::Unknown,
            },
            (Some(_), Some(_)) => Self::Unknown,
        }
    }

    /// The format of `x` of `unit` with `digits` significant digits, none finer than this resolution, among `peers`:
    /// a zero for a value under half of it, said to be about zero unless it is zero.
    pub(super) fn digits(&self, x: f64, digits: u8, unit: DisplayUnit<'_>, peers: &Peers) -> Written {
        let (step, usual) = match self {
            Self::Step(step) => (*step, *step),
            Self::Float { digits: held, dim, factor } => match peers.largest(dim) {
                Some(si) if si / factor > x.abs() || x == 0.0 => {
                    let largest = si / factor;
                    (largest * 10f64.powi(-i32::try_from(*held).unwrap_or(i32::MAX)), largest)
                }
                _ => return Written::exact(LaneDigits::of_value(x, digits, unit)),
            },
            Self::Unknown => return Written::exact(LaneDigits::of_value(x, digits, unit)),
        };
        if x.abs() < step / 2.0 {
            Written {
                digits: LaneDigits::zero_near(usual, digits, unit),
                about_zero: x != 0.0,
            }
        } else {
            Written::exact(LaneDigits::of_value(x, digits, unit).no_finer(step, unit))
        }
    }
}

/// How a quantity's number is written: its digits, and whether a value too small for them reads as about zero.
#[derive(Debug, Clone, Copy)]
pub(super) struct Written {
    /// The lane's digits for it.
    pub(super) digits: LaneDigits,
    /// Not zero, but under half its resolution: written "≈0".
    pub(super) about_zero: bool,
}

impl Written {
    /// The mark written before the number: "≈" for about zero, else nothing.
    pub(super) const fn mark(self) -> &'static str {
        if self.about_zero { "\u{2248}" } else { "" }
    }

    fn exact(digits: LaneDigits) -> Self {
        Self { digits, about_zero: false }
    }
}

/// The largest magnitude, in SI units, of each dimension among neighbouring quantities.
#[derive(Debug, Default)]
pub(super) struct Peers(Vec<(exact_units::DimOwned, f64)>);

impl Peers {
    /// No neighbours.
    pub(super) const NONE: &Self = &Self(Vec::new());

    /// Those of `values` of types of `bundle`; a value that is not a quantity, or not finite, counts for nothing.
    pub(super) fn of<'v>(values: impl Iterator<Item = (&'v ValueOwned, Option<&'v TypeOwned>)>, bundle: &ApiBundleOwned) -> Self {
        let mut peers = Self::default();
        for (v, ty) in values.take(PEERS_MAX) {
            let Some(q) = super::fields::dyn_quantity(v, ty, bundle) else {
                continue;
            };
            let (None, Some(dim), Some(si)) = (&q.origin, q.unit.dim(), q.to_si_f64().map(f64::abs)) else {
                continue;
            };
            if !si.is_finite() || si == 0.0 {
                continue;
            }
            match peers.0.iter_mut().find(|(d, _)| *d == dim) {
                Some((_, largest)) => *largest = largest.max(si),
                None => peers.0.push((dim, si)),
            }
        }
        peers
    }

    fn largest(&self, dim: &exact_units::DimOwned) -> Option<f64> {
        self.0.iter().find(|(d, _)| d == dim).map(|(_, largest)| *largest)
    }
}
