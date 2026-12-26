//! The edge detector over one channel's values, without a store: values in, crossings out.

use crate::settings::Direction;

/// An edge found: where it lies between the input's samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossing {
    /// The input sample at or before the edge.
    pub sample: u64,
    /// The part of the way from that sample to the next, from 0 to 1.
    pub part: f64,
    /// Whether the signal rises there.
    pub rising: bool,
}

/// What an edge is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rule {
    /// The level crossed, and the values the signal reaches under and over it before the edge counts.
    Level { at: f64, low: f64, high: f64 },
    /// A bit differs from the one before.
    Bits,
}

/// Edges of one channel's values, in input order.
///
/// Values go in by [Self::push] and a break in them by [Self::restart]; [Self::found] takes the edges known. After a
/// restart the first value that lies outside the hysteresis band only tells which side the signal is on.
#[derive(Debug, Clone)]
pub struct Detector {
    rule: Rule,
    direction: Direction,
    /// The input sample of the next value
    next: u64,
    /// The value before the next
    last: Option<f64>,
    /// The side of the band the signal was last on
    high: Option<bool>,
    /// The last crossing of the level away from that side
    crossed: Option<Crossing>,
    found: Vec<Crossing>,
}

impl Detector {
    /// A detector of a signal's crossings of `at`, counted once it is `hysteresis` past it, both at the scale of the
    /// values pushed.
    pub fn at_level(at: f64, hysteresis: f64, direction: Direction) -> Self {
        Self::new(Rule::Level { at, low: at - hysteresis, high: at + hysteresis }, direction)
    }

    /// A detector of the changes of a bit, pushed as 0 or 1.
    pub fn of_bits(direction: Direction) -> Self {
        Self::new(Rule::Bits, direction)
    }

    fn new(rule: Rule, direction: Direction) -> Self {
        Self {
            rule,
            direction,
            next: 0,
            last: None,
            high: None,
            crossed: None,
            found: Vec::new(),
        }
    }

    /// The next value is input sample `first` and does not continue those before.
    pub fn restart(&mut self, first: u64) {
        self.next = first;
        self.forget();
    }

    /// The level from here on, its values at another scale: before a [Self::restart]. Nothing on bits.
    pub(crate) fn set_level(&mut self, at: f64, hysteresis: f64) {
        if self.rule != Rule::Bits {
            self.rule = Rule::Level { at, low: at - hysteresis, high: at + hysteresis };
        }
    }

    fn forget(&mut self) {
        self.last = None;
        self.high = None;
        self.crossed = None;
    }

    /// The values that follow those given before. One that is no number breaks the signal off.
    pub fn push(&mut self, values: impl Iterator<Item = f32>) {
        for value in values {
            let value = f64::from(value);
            if value.is_nan() {
                self.forget();
            } else {
                match self.rule {
                    Rule::Bits => self.bit(value > 0.5),
                    Rule::Level { at, low, high } => self.value(value, at, (low, high)),
                }
            }
            self.next += 1;
        }
    }

    fn bit(&mut self, high: bool) {
        if self.high.is_some_and(|before| before != high) {
            self.take(Crossing { sample: self.next, part: 0.0, rising: high });
        }
        self.high = Some(high);
    }

    fn value(&mut self, value: f64, at: f64, (low, high): (f64, f64)) {
        if let (Some(last), Some(before)) = (self.last, self.next.checked_sub(1)) {
            let (was_over, is_over) = (last >= at, value >= at);
            if was_over != is_over && self.high == Some(was_over) {
                // the two lie on either side of the level, so they differ
                let part = ((at - last) / (value - last)).clamp(0.0, 1.0);
                self.crossed = Some(Crossing { sample: before, part, rising: is_over });
            }
        }
        self.last = Some(value);
        // with no band a value at the level is over it, as above
        let side = if value >= high {
            Some(true)
        } else if value <= low && value < at {
            Some(false)
        } else {
            None
        };
        if let Some(side) = side {
            if self.high.is_some_and(|before| before != side)
                && let Some(crossed) = self.crossed
            {
                self.take(crossed);
            }
            self.high = Some(side);
            self.crossed = None;
        }
    }

    fn take(&mut self, crossing: Crossing) {
        if self.direction.takes(crossing.rising) {
            self.found.push(crossing);
        }
    }

    /// The edges found since the last call, in input order.
    pub fn found(&mut self) -> std::vec::Drain<'_, Crossing> {
        self.found.drain(..)
    }
}
