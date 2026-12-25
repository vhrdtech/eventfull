//! The solvers of the steps: a banded one, a QR and a Cholesky factorisation.
#![expect(
    clippy::indexing_slicing,
    reason = "every index runs over the dimensions of the matrix it was made with"
)]

use alloc::vec;
use alloc::vec::Vec;

/// A column whose part independent of the columns before it is smaller than this share is taken as dependent.
const DEPENDENT_SHARE: f64 = 1e-11;

/// The least pivot of a scaled symmetric matrix whose inverse still means something.
const PIVOT_LEAST: f64 = 1e-13;

/// The sum of the products of two rows.
pub(crate) fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The curvature penalty of a smooth curve: the squared second differences of neighbours, times a stiffness.
///
/// Even points have the differences 1, -2, 1 of the usual formula. Uneven ones have the divided differences, scaled by
/// the mean spacing, so that a straight line costs nothing on them either.
pub(crate) struct Curvature {
    rows: Vec<[f64; 3]>,
    stiffness: f64,
}

impl Curvature {
    /// The penalty of curves over `x`, times `stiffness`.
    pub fn new(x: &[f64], stiffness: f64) -> Self {
        let spacing = match x {
            [first, .., last] => (last - first) / (x.len() - 1) as f64,
            _ => 1.0,
        };
        let rows = x
            .windows(3)
            .map(|x| {
                let (before, after) = ((x[1] - x[0]) / spacing, (x[2] - x[1]) / spacing);
                let scale = 2.0 / (before + after);
                [scale / before, -scale * (1.0 / before + 1.0 / after), scale / after]
            })
            .collect();
        Self { rows, stiffness }
    }

    /// The smooth curve nearest to `y`: the least of the weighted squares plus the penalty.
    ///
    /// None where the weights hold it at fewer than two points. The rows of both parts are rotated one by one into a
    /// triangle with two bands (QR by Givens rotations). The normal equations would square the ratio of stiffness to
    /// weight and run out of digits at the stiffness that many points need.
    pub fn smooth(&self, y: &[f64], weights: &[f64]) -> Option<Vec<f64>> {
        let mut triangle = Triangle { rows: vec![[0.0; 4]; y.len()] };
        let stiff = libm::sqrt(self.stiffness);
        for (i, (y, weight)) in y.iter().zip(weights).enumerate() {
            if let Some([a, b, c]) = i.checked_sub(2).map(|before| self.rows[before]) {
                triangle.add(i - 2, [stiff * a, stiff * b, stiff * c, 0.0]);
            }
            if *weight > 0.0 {
                let weight = libm::sqrt(*weight);
                triangle.add(i, [weight, 0.0, 0.0, weight * y]);
            }
        }
        triangle.solve()
    }
}

/// An upper triangle with two bands beside its diagonal, each row with its right side at the end.
struct Triangle {
    rows: Vec<[f64; 4]>,
}

impl Triangle {
    /// Adds an equation whose first unknown is `first`. Rows come in the order of their last unknown, so that the rest
    /// of a row never reaches past the unknowns seen so far.
    fn add(&mut self, first: usize, mut row: [f64; 4]) {
        for i in first..self.rows.len().min(first + 3) {
            let own = self.rows[i];
            let size = libm::hypot(own[0], row[0]);
            if size > 0.0 {
                let (c, s) = (own[0] / size, row[0] / size);
                for (k, (own, row)) in self.rows[i].iter_mut().zip(&mut row).enumerate() {
                    (*own, *row) = if k == 0 {
                        (size, 0.0)
                    } else {
                        (c * *own + s * *row, c * *row - s * *own)
                    };
                }
            }
            row = [row[1], row[2], 0.0, row[3]];
        }
    }

    fn solve(&self) -> Option<Vec<f64>> {
        let n = self.rows.len();
        let mut z = vec![0.0; n];
        for (i, [own, first, second, right]) in self.rows.iter().enumerate().rev() {
            let known = first * z.get(i + 1).copied().unwrap_or(0.0) + second * z.get(i + 2).copied().unwrap_or(0.0);
            z[i] = (right - known) / own;
        }
        z.iter().all(|z| z.is_finite()).then_some(z)
    }
}

/// Columns made orthonormal (Gram-Schmidt, each column twice), and the triangle that leads back to them.
pub(crate) struct Qr {
    columns: Vec<Vec<f64>>,
    triangle: Vec<Vec<f64>>,
}

impl Qr {
    /// The factors of `columns`; None where one depends on those before it.
    pub fn new(columns: Vec<Vec<f64>>) -> Option<Self> {
        let mut qr = Self {
            columns: Vec::with_capacity(columns.len()),
            triangle: Vec::with_capacity(columns.len()),
        };
        for mut column in columns {
            let before = libm::sqrt(dot(&column, &column));
            let mut factors = qr.project_out(&mut column);
            let after = libm::sqrt(dot(&column, &column));
            if after.is_nan() || after <= before * DEPENDENT_SHARE {
                return None;
            }
            for c in &mut column {
                *c /= after;
            }
            factors.push(after);
            qr.triangle.push(factors);
            qr.columns.push(column);
        }
        Some(qr)
    }

    /// Takes from `column` what the columns hold of it, and gives how much of each that was.
    pub fn project_out(&self, column: &mut [f64]) -> Vec<f64> {
        let mut factors = vec![0.0; self.columns.len()];
        for _ in 0..2 {
            for (q, factor) in self.columns.iter().zip(&mut factors) {
                let part = dot(q, column);
                column.iter_mut().zip(q).for_each(|(c, q)| *c -= part * q);
                *factor += part;
            }
        }
        factors
    }

    /// The factors of the original columns whose sum is nearest to `y`.
    pub fn solve(&self, y: &[f64]) -> Vec<f64> {
        let mut rest = y.to_vec();
        let mut factors = self.project_out(&mut rest);
        for i in (0..factors.len()).rev() {
            factors[i] /= self.triangle[i][i];
            let known = factors[i];
            for (row, factor) in factors[..i].iter_mut().enumerate() {
                *factor -= self.triangle[i][row] * known;
            }
        }
        factors
    }
}

/// The Cholesky factor of a symmetric positive matrix, scaled to a diagonal of ones first.
pub(crate) struct Cholesky {
    order: usize,
    /// The lower triangle, row by row, `order` numbers each.
    lower: Vec<f64>,
    /// What each row and column was multiplied by.
    scale: Vec<f64>,
}

impl Cholesky {
    /// The factor of `matrix` (row by row, `order` numbers each), its diagonal raised by the share `damping` first.
    /// None where the matrix is not positive, to the last few digits.
    pub fn new(matrix: &[f64], order: usize, damping: f64) -> Option<Self> {
        let mut scale = Vec::with_capacity(order);
        for i in 0..order {
            let diagonal = matrix[i * order + i];
            if diagonal.is_nan() || diagonal <= 0.0 || diagonal.is_infinite() {
                return None;
            }
            scale.push(1.0 / libm::sqrt(diagonal));
        }
        let mut lower = vec![0.0; order * order];
        for i in 0..order {
            for j in 0..=i {
                let known = dot(&lower[i * order..i * order + j], &lower[j * order..j * order + j]);
                let rest = matrix[i * order + j] * scale[i] * scale[j] - known;
                if i == j {
                    let pivot = rest + damping;
                    if pivot.is_nan() || pivot < PIVOT_LEAST {
                        return None;
                    }
                    lower[i * order + i] = libm::sqrt(pivot);
                } else {
                    lower[i * order + j] = rest / lower[j * order + j];
                }
            }
        }
        Some(Self { order, lower, scale })
    }

    /// The answer of the equations with `right` at their right side.
    pub fn solve(&self, right: &[f64]) -> Vec<f64> {
        let n = self.order;
        let mut z: Vec<f64> = right.iter().zip(&self.scale).map(|(r, s)| r * s).collect();
        for i in 0..n {
            z[i] = (z[i] - dot(&self.lower[i * n..i * n + i], &z[..i])) / self.lower[i * n + i];
        }
        for i in (0..n).rev() {
            let known: f64 = (i + 1..n).map(|j| self.lower[j * n + i] * z[j]).sum();
            z[i] = (z[i] - known) / self.lower[i * n + i];
        }
        z.iter().zip(&self.scale).map(|(z, s)| z * s).collect()
    }

    /// The inverse of the matrix, row by row.
    pub fn inverse(&self) -> Vec<f64> {
        let mut inverse = Vec::with_capacity(self.order * self.order);
        for i in 0..self.order {
            let mut unit = vec![0.0; self.order];
            unit[i] = 1.0;
            inverse.extend(self.solve(&unit));
        }
        inverse
    }
}
