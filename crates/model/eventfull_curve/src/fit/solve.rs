//! Levenberg-Marquardt with bounds.
#![expect(
    clippy::indexing_slicing,
    reason = "every index is a parameter's place, and all lists have one entry per parameter"
)]

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use super::{Model, Outcome};
use crate::linalg::{Cholesky, dot};
use crate::turns::{Pacer, TURN_WORK};

/// A share of the cost by which a step must lower it to go on.
const COST_TOLERANCE: f64 = 1e-14;

/// A share of the parameters below which a step is none.
const STEP_TOLERANCE: f64 = 1e-11;

/// The slope of the cost along a parameter, as the cosine between its column and the residuals, that is flat.
const FLAT: f64 = 1e-9;

/// The slope that still counts as flat where no step helps any more: the last digits of the cost hide the rest.
const FLAT_TO_THE_DIGITS: f64 = 1e-5;

/// The damping past which no smaller step is tried.
const DAMPING_MAX: f64 = 1e15;

/// The operations that reading the model at a point takes for each parameter, roughly.
const READ_WORK: usize = 8;

/// The points and the model to fit to them.
pub(super) struct Problem<'a> {
    pub model: &'a Model,
    pub x: &'a [f64],
    pub y: &'a [f64],
    /// One over the noise of each point.
    pub weights: &'a [f64],
}

/// Where a fit ended.
pub(super) struct Solved {
    pub outcome: Outcome,
    pub iterations: usize,
    pub parameters: Vec<f64>,
    /// Half the sum of the squared weighted residuals.
    pub cost: f64,
    /// The inverse of the normal equations, 0 for a parameter held or at its bound. None where they have none.
    pub covariance: Option<Vec<f64>>,
}

/// The normal equations at some parameters.
struct Normal {
    cost: f64,
    /// The slope of the cost along each parameter.
    slope: Vec<f64>,
    /// The products of the model's slopes, row by row.
    matrix: Vec<f64>,
}

impl Problem<'_> {
    /// The parameters with the least cost, from the model's start on, in at most `rounds` rounds.
    pub async fn solve(&self, rounds: usize, pacer: &mut Pacer) -> Solved {
        let floor = self.rounding_floor();
        let mut parameters = self.model.start.clone();
        let mut normal = self.normal(&parameters, pacer).await;
        let (mut damping, mut growth) = (1e-3, 2.0);
        let (mut outcome, mut iterations) = (Outcome::RoundsRanOut, 0);
        while iterations < rounds {
            pacer.reach(iterations as f64 / rounds as f64);
            iterations += 1;
            let free = self.free(&parameters, &normal);
            let steepest = normal.steepest(&free);
            if normal.cost <= floor || steepest <= FLAT {
                outcome = Outcome::Converged;
                break;
            }
            let Some(step) = self.step(&parameters, &normal, &free, damping, pacer).await else {
                damping *= growth;
                growth *= 2.0;
                if damping > DAMPING_MAX {
                    outcome = Outcome::Stalled;
                    break;
                }
                continue;
            };
            let next: Vec<f64> = parameters.iter().zip(&step).map(|(p, s)| p + s).collect();
            let cost = self.cost(&next, pacer).await;
            // Below 0 where bounds cut the step off so that it leads uphill: a shorter one still helps.
            let promised = normal.promised(&step);
            let gained = normal.cost - cost;
            let small = small_step(&parameters, &step);
            if gained > 0.0 && gained.is_finite() {
                let done = small || (gained <= COST_TOLERANCE * normal.cost && promised <= COST_TOLERANCE * normal.cost);
                parameters = next;
                normal = self.normal(&parameters, pacer).await;
                let fit = 2.0 * gained / promised.max(f64::MIN_POSITIVE) - 1.0;
                damping = (damping * (1.0 - fit * fit * fit).max(1.0 / 3.0)).max(1e-15);
                growth = 2.0;
                if done {
                    outcome = Outcome::Converged;
                    break;
                }
            } else if small || (0.0..=COST_TOLERANCE * normal.cost).contains(&promised) || damping > DAMPING_MAX {
                outcome = if steepest <= FLAT_TO_THE_DIGITS {
                    Outcome::Converged
                } else {
                    Outcome::Stalled
                };
                break;
            } else {
                damping *= growth;
                growth *= 2.0;
            }
        }
        let free = self.inner(&parameters, &normal);
        Solved {
            outcome,
            iterations,
            covariance: normal.covariance(&free),
            cost: normal.cost,
            parameters,
        }
    }

    /// The cost that rounding alone leaves of a perfect fit.
    fn rounding_floor(&self) -> f64 {
        let size: f64 = self.y.iter().zip(self.weights).map(|(y, w)| (y * w) * (y * w)).sum();
        size * f64::EPSILON * f64::EPSILON
    }

    /// The rows in parts of a turn at most, where each row takes about `work` operations.
    fn parts(&self, work: usize) -> impl Iterator<Item = Range<usize>> + Send + use<> {
        let (rows, part) = (self.x.len(), (TURN_WORK / work).max(1));
        (0..rows).step_by(part).map(move |from| from..rows.min(from + part))
    }

    /// The points of `rows` with their weights.
    fn points(&self, rows: Range<usize>) -> impl Iterator<Item = [f64; 3]> {
        let points = self.x[rows.clone()].iter().zip(&self.y[rows.clone()]).zip(&self.weights[rows]);
        points.map(|((x, y), w)| [*x, *y, *w])
    }

    async fn cost(&self, parameters: &[f64], pacer: &mut Pacer) -> f64 {
        let ready = self.model.at(parameters);
        let mut slopes = vec![0.0; parameters.len()];
        let work = READ_WORK * (parameters.len() + 1);
        let mut cost = 0.0;
        for rows in self.parts(work) {
            pacer.spend(work * rows.len()).await;
            for [x, y, w] in self.points(rows) {
                let rest = w * (y - ready.read(x, &mut slopes));
                cost += rest * rest / 2.0;
            }
        }
        cost
    }

    async fn normal(&self, parameters: &[f64], pacer: &mut Pacer) -> Normal {
        let n = parameters.len();
        let ready = self.model.at(parameters);
        let mut slopes = vec![0.0; n];
        let mut normal = Normal { cost: 0.0, slope: vec![0.0; n], matrix: vec![0.0; n * n] };
        let work = READ_WORK * (n + 1) + n * n / 2;
        for rows in self.parts(work) {
            pacer.spend(work * rows.len()).await;
            for [x, y, w] in self.points(rows) {
                let rest = w * (y - ready.read(x, &mut slopes));
                normal.cost += rest * rest / 2.0;
                for slope in &mut slopes {
                    *slope *= w;
                }
                for i in 0..n {
                    normal.slope[i] -= slopes[i] * rest;
                    let own = slopes[i];
                    let row = &mut normal.matrix[i * n..=i * n + i];
                    row.iter_mut().zip(&slopes).for_each(|(cell, other)| *cell += own * other);
                }
            }
        }
        for i in 0..n {
            for j in 0..i {
                normal.matrix[j * n + i] = normal.matrix[i * n + j];
            }
        }
        normal
    }

    /// The parameters that may move: not held, not at a bound that the cost falls past, and with a part in the model.
    fn free(&self, parameters: &[f64], normal: &Normal) -> Vec<usize> {
        (0..parameters.len())
            .filter(|&i| {
                let at_least = parameters[i] <= self.model.least[i] && normal.slope[i] >= 0.0;
                let at_most = parameters[i] >= self.model.most[i] && normal.slope[i] <= 0.0;
                !self.model.held[i] && !at_least && !at_most && normal.has_part(i)
            })
            .collect()
    }

    /// The parameters that are neither held nor at a bound, and have a part in the model.
    fn inner(&self, parameters: &[f64], normal: &Normal) -> Vec<usize> {
        (0..parameters.len())
            .filter(|&i| !self.model.held[i] && parameters[i] > self.model.least[i] && parameters[i] < self.model.most[i])
            .filter(|&i| normal.has_part(i))
            .collect()
    }

    /// The damped step of the free parameters, cut off at the bounds.
    ///
    /// Where the step takes parameters to their bounds, the others are solved for again with these standing there, so
    /// that one bound does not spoil the step of all.
    async fn step(&self, parameters: &[f64], normal: &Normal, free: &[usize], damping: f64, pacer: &mut Pacer) -> Option<Vec<f64>> {
        let n = parameters.len();
        let mut step = vec![0.0; n];
        let mut free = free.to_vec();
        while !free.is_empty() {
            pacer.spend(free.len() * free.len() * free.len() / 6).await;
            let right: Vec<f64> = free.iter().map(|&i| -normal.slope[i] - dot(&normal.matrix[i * n..(i + 1) * n], &step)).collect();
            let solved = Cholesky::new(&normal.part(&free), free.len(), damping)?.solve(&right);
            let mut inside = Vec::with_capacity(free.len());
            let mut moves = vec![0.0; n];
            for (&i, by) in free.iter().zip(&solved) {
                let to = parameters[i] + by;
                if to.is_nan() {
                    return None;
                }
                if to <= self.model.least[i] || to >= self.model.most[i] {
                    step[i] = to.clamp(self.model.least[i], self.model.most[i]) - parameters[i];
                } else {
                    moves[i] = *by;
                    inside.push(i);
                }
            }
            if inside.len() == free.len() {
                for i in inside {
                    step[i] = moves[i];
                }
                break;
            }
            free = inside;
        }
        Some(step)
    }
}

impl Normal {
    /// Whether the model changes with parameter `i` at all. The place and the width of a band of height 0 do nothing, and
    /// with them the equations have no solution.
    fn has_part(&self, i: usize) -> bool {
        self.matrix[i * self.slope.len() + i] > 0.0
    }

    /// The rows and columns of `places` alone.
    fn part(&self, places: &[usize]) -> Vec<f64> {
        let n = self.slope.len();
        places.iter().flat_map(|&i| places.iter().map(move |&j| self.matrix[i * n + j])).collect()
    }

    /// The steepest slope along a free parameter, as a cosine.
    fn steepest(&self, free: &[usize]) -> f64 {
        let n = self.slope.len();
        let rest = libm::sqrt(2.0 * self.cost);
        free.iter()
            .map(|&i| {
                let size = libm::sqrt(self.matrix[i * n + i]) * rest;
                if size > 0.0 { self.slope[i].abs() / size } else { 0.0 }
            })
            .fold(0.0, f64::max)
    }

    /// By how much the cost falls with `step` where the model is straight.
    fn promised(&self, step: &[f64]) -> f64 {
        let n = self.slope.len();
        let bend: f64 = step.iter().enumerate().map(|(i, s)| s * dot(&self.matrix[i * n..(i + 1) * n], step)).sum();
        -dot(&self.slope, step) - bend / 2.0
    }

    /// The inverse over the `free` parameters, put back in the place of all; None where the points do not tell them.
    fn covariance(&self, free: &[usize]) -> Option<Vec<f64>> {
        let n = self.slope.len();
        let inverse = Cholesky::new(&self.part(free), free.len(), 0.0)?.inverse();
        let mut covariance = vec![0.0; n * n];
        for (a, &i) in free.iter().enumerate() {
            for (b, &j) in free.iter().enumerate() {
                covariance[i * n + j] = inverse[a * free.len() + b];
            }
        }
        Some(covariance)
    }
}

/// Whether no parameter moves by more than its last digits.
fn small_step(parameters: &[f64], step: &[f64]) -> bool {
    parameters.iter().zip(step).all(|(p, s)| s.abs() <= STEP_TOLERANCE * p.abs())
}
