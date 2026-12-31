//! Random numbers from a seed, and random models.

use eventfull_signal::{Alphabet, GapCause, Level};

use crate::Model;

/// Numbers from a seed: the same everywhere.
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    /// Numbers of seed `seed`.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next 64 bits (splitmix64).
    pub fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number below `n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.bits() % n as u64) as usize
    }

    /// True once in `n`.
    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    /// A level of `alphabet`, mostly 0 or 1.
    pub fn level(&mut self, alphabet: Alphabet) -> Level {
        let of = if self.one_in(3) { alphabet } else { Alphabet::Two };
        let levels: Vec<Level> = Level::ALL.into_iter().filter(|l| of.holds(*l)).collect();
        levels[self.below(levels.len())]
    }
}

/// What random models are like.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    /// Their wires.
    pub width: usize,
    /// Their levels.
    pub alphabet: Alphabet,
    /// Their ticks.
    pub ticks: i64,
    /// The most levels at one tick.
    pub several: usize,
    /// Changes and starts lie at multiples of it, gaps begin a tick behind one: samples lie so.
    pub step: i64,
    /// A gap about once in so many steps; none for 0.
    pub gap_every: usize,
}

impl Shape {
    /// A model of this shape.
    pub fn model(&self, random: &mut Random) -> Model {
        let mut model = Model { step: self.step, ..Model::new(self.width, self.alphabet) };
        let value = |random: &mut Random| (0..self.width).map(|_| random.level(self.alphabet)).collect::<Vec<_>>();
        let first = random.below(3) as i64 * self.step;
        model.start(first, value(random));
        let causes = [GapCause::NotRecorded, GapCause::Lost, GapCause::Damaged, GapCause::Dropped];
        let mut at = first + self.step;
        while at < self.ticks {
            if self.gap_every > 0 && random.one_in(self.gap_every) {
                let from = at - self.step + 1;
                model.lose(from, causes[random.below(causes.len())]);
                // one tick at least, and what follows at a step again
                at = (from + self.step + random.below(6) as i64 + self.step - 1).div_euclid(self.step) * self.step;
                if at >= self.ticks {
                    break;
                }
                model.start(at, value(random));
            } else if random.one_in(2) {
                for _ in 0..=random.below(self.several) {
                    let mut next = model.level_now();
                    let wire = random.below(self.width);
                    next[wire] = random.level(self.alphabet);
                    model.change(at, next);
                }
            }
            at += self.step;
        }
        // samples are known up to the tick behind the last one
        let last = (self.ticks - 1) / self.step * self.step + 1;
        if random.one_in(2) {
            model.end(model.known_to().max(last));
        } else {
            model.hold_to(model.known_to().max(last));
        }
        model
    }
}
