//! Polynomials as sums of Chebyshev polynomials over a span scaled to -1..1.

use alloc::vec::Vec;

use crate::linalg::{Qr, dot};

/// The span a polynomial lies over, scaled to -1..1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span {
    middle: f64,
    half: f64,
}

impl Span {
    /// The span of the rising `x`; one of no width is taken as 2 wide.
    pub fn of(x: &[f64]) -> Self {
        let (first, last) = (x.first().copied().unwrap_or(-1.0), x.last().copied().unwrap_or(1.0));
        let half = (last - first) / 2.0;
        Self { middle: first + half, half: if half > 0.0 { half } else { 1.0 } }
    }

    /// Fills `out` with the Chebyshev polynomials of degree 0, 1, 2 and on, at `x`.
    pub fn basis(&self, x: f64, out: &mut [f64]) {
        let t = (x - self.middle) / self.half;
        let (mut now, mut next) = (1.0, t);
        for out in out {
            *out = now;
            (now, next) = (next, 2.0 * t * next - now);
        }
    }

    /// The basis at each `x`, a column per degree up to `degree`.
    pub fn columns(&self, x: &[f64], degree: usize) -> Vec<Vec<f64>> {
        let mut columns: Vec<Vec<f64>> = (0..=degree).map(|_| Vec::with_capacity(x.len())).collect();
        let mut row = alloc::vec![0.0; degree + 1];
        for x in x {
            self.basis(*x, &mut row);
            columns.iter_mut().zip(&row).for_each(|(column, cell)| column.push(*cell));
        }
        columns
    }

    /// The polynomial with `factors` at each `x`.
    pub fn at(&self, x: &[f64], factors: &[f64]) -> Vec<f64> {
        let mut row = alloc::vec![0.0; factors.len()];
        x.iter()
            .map(|x| {
                self.basis(*x, &mut row);
                dot(&row, factors)
            })
            .collect()
    }

    /// The factorised basis at `x`; None where the points do not determine a polynomial of `degree`.
    pub fn factor(&self, x: &[f64], degree: usize) -> Option<Qr> {
        Qr::new(self.columns(x, degree))
    }
}
