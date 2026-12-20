//! The device's rate against the host's clock: a straight line fitted by least squares to every block's host time and
//! position.

use exact_units::Nanos;

/// The error a rate may have to be worth quoting, in parts per million.
pub const TRUSTED_PPM: f64 = 10.0;

/// How far the fitted rate can be off, as a multiple of the fit's residual (root mean square) over the run's length.
///
/// Host times that step in whole USB frames (1 ms) stray from the line in slow ramps and steps, not as independent
/// noise, so more blocks do not average the error away; only a longer run does. Times off by `e` one way in the first
/// half of a run and the other way in the second, the worst case, turn the line by `3e` over the run and leave a
/// residual of `e / 2`: a factor of 6.
const ERROR_PER_RESIDUAL: f64 = 6.0;

/// The least a rate is taken to be off, in seconds over the run's length: host times may step in whole USB frames of
/// 1 ms, and a run too short to cross a step lies on a perfect line of the wrong slope. Times off by half a step either
/// way turn the line by 1.5 steps over the run.
const ERROR_MIN: f64 = 1.5e-3;

/// Fewest blocks a line is fitted to: two always lie on one.
const BLOCKS_MIN: u64 = 3;

/// Sums of a least squares fit of position over host time, kept around their means so a long run loses no precision.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockFit {
    nominal: f64,
    first: Option<(u64, u64)>,
    blocks: u64,
    time: f64,
    ahead: f64,
    time_time: f64,
    time_ahead: f64,
    ahead_ahead: f64,
    span: u64,
}

/// A device's rate by the host's clock, and how far to trust it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockEstimate {
    /// Frames a second.
    pub rate: f64,
    /// The rate against the nominal one, in parts per million.
    pub ppm: f64,
    /// How far `ppm` can be off either way.
    pub ppm_error: f64,
    /// How far the host times stray from the fitted line (root mean square).
    pub residual: Nanos<u64>,
    /// The run length at which `ppm_error` is [TRUSTED_PPM], the residual staying as it is; 150 s at least.
    pub trusted_after: Nanos<u64>,
}

impl ClockEstimate {
    /// Whether the rate is known to [TRUSTED_PPM].
    pub fn trusted(&self) -> bool {
        self.ppm_error <= TRUSTED_PPM
    }
}

/// A fitted line: the host time of a device position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Line {
    /// The first block's position and host time in nanoseconds, which the line counts from.
    pub first: (u64, u64),
    nominal: f64,
    /// Seconds the device gains a host second.
    slope: f64,
    /// The mean host time in seconds after the first block's.
    time: f64,
    /// The mean of the seconds the device is ahead of its nominal rate.
    ahead: f64,
}

impl Line {
    /// Host seconds from the first block's host time to `frames` frames past its position.
    pub(crate) fn seconds_at(&self, frames: f64) -> f64 {
        (frames / self.nominal - self.ahead + self.slope * self.time) / (1.0 + self.slope)
    }

    /// Host seconds a device second, by its crystal.
    pub(crate) fn host_per_device(&self) -> f64 {
        1.0 / (1.0 + self.slope)
    }
}

impl ClockFit {
    /// A fit for a device of `nominal` frames a second.
    pub fn new(nominal: u32) -> Self {
        Self {
            nominal: f64::from(nominal),
            first: None,
            blocks: 0,
            time: 0.0,
            ahead: 0.0,
            time_time: 0.0,
            time_ahead: 0.0,
            ahead_ahead: 0.0,
            span: 0,
        }
    }

    /// Takes a block at `position` with host time `host` in nanoseconds.
    #[expect(clippy::cast_precision_loss, reason = "offsets from the first block: exact below 104 days")]
    pub fn add(&mut self, position: u64, host: u64) {
        let (position_0, host_0) = *self.first.get_or_insert((position, host));
        let time = (i128::from(host) - i128::from(host_0)) as f64 / 1e9;
        let frames = (i128::from(position) - i128::from(position_0)) as f64;
        // Seconds the device is ahead of its nominal rate: small numbers, so the fit keeps its digits.
        let ahead = frames / self.nominal - time;
        self.blocks += 1;
        let n = self.blocks as f64;
        let (from_time, from_ahead) = (time - self.time, ahead - self.ahead);
        self.time += from_time / n;
        self.ahead += from_ahead / n;
        self.time_time += from_time * (time - self.time);
        self.time_ahead += from_time * (ahead - self.ahead);
        self.ahead_ahead += from_ahead * (ahead - self.ahead);
        self.span = self.span.max(host.saturating_sub(host_0));
    }

    /// The line so far; `None` before three blocks with host times apart.
    pub(crate) fn line(&self) -> Option<Line> {
        if self.blocks < BLOCKS_MIN || self.span == 0 || self.time_time <= 0.0 {
            return None;
        }
        Some(Line {
            first: self.first?,
            nominal: self.nominal,
            slope: self.time_ahead / self.time_time,
            time: self.time,
            ahead: self.ahead,
        })
    }

    /// The rate so far; `None` before three blocks with host times apart.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a measurement printed to a few digits; both durations are not negative"
    )]
    pub fn estimate(&self) -> Option<ClockEstimate> {
        let slope = self.line()?.slope;
        let residual = ((self.ahead_ahead - slope * self.time_ahead).max(0.0) / self.blocks as f64).sqrt();
        let error = (ERROR_PER_RESIDUAL * residual).max(ERROR_MIN);
        Some(ClockEstimate {
            rate: self.nominal * (1.0 + slope),
            ppm: slope * 1e6,
            ppm_error: error / (self.span as f64 / 1e9) * 1e6,
            residual: Nanos::new((residual * 1e9).round() as u64),
            trusted_after: Nanos::new((error / (TRUSTED_PPM / 1e6) * 1e9).round() as u64),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device running `ppm` off 96 kHz for `seconds`, its blocks stamped in whole steps of `step` nanoseconds, the
    /// steps `phase` nanoseconds apart from the stream's start.
    fn run(ppm: f64, seconds: u64, step: u64, phase: u64) -> (ClockEstimate, f64) {
        let mut fit = ClockFit::new(96_000);
        let (mut first, mut last) = (None, (0, 0));
        for block in 0..seconds * 100 {
            let position = block * 960;
            let exact = position as f64 / (96_000.0 * (1.0 + ppm / 1e6)) * 1e9;
            let host = (exact.round() as u64 + phase) / step * step + 7_000_000_000;
            fit.add(position, host);
            first.get_or_insert((position, host));
            last = (position, host);
        }
        let (p0, t0) = first.expect("blocks");
        let ends = ((last.0 - p0) as f64 / ((last.1 - t0) as f64 / 1e9) / 96_000.0 - 1.0) * 1e6;
        (fit.estimate().expect("a line"), ends)
    }

    #[test]
    fn exact_times_give_the_exact_rate() {
        let (clock, _) = run(-120.0, 10, 1, 0);
        assert!((clock.ppm + 120.0).abs() < 0.01, "{clock:?}");
        assert!((clock.rate - 95_988.48).abs() < 0.01, "{clock:?}");
        assert!(!clock.trusted(), "10 s are too short to rule out steps: {clock:?}");
    }

    #[test]
    fn stepped_times_stay_within_the_stated_error_at_every_length() {
        for ppm in [-300.0, -120.0, -35.0, 0.0, 60.0] {
            for seconds in [3, 10, 60, 300] {
                for phase in (0..1_000_000).step_by(90_000) {
                    let (clock, _) = run(ppm, seconds, 1_000_000, phase);
                    let off = (clock.ppm - ppm).abs();
                    assert!(off <= clock.ppm_error + 0.1, "{ppm} ppm, {seconds} s, phase {phase}: off {off}, {clock:?}");
                }
            }
        }
    }

    #[test]
    fn the_fit_beats_the_first_and_last_block() {
        let worst = |pick: fn((ClockEstimate, f64)) -> f64| {
            (0..1_000_000)
                .step_by(10_000)
                .map(|phase| (pick(run(-120.0, 10, 1_000_000, phase)) + 120.0).abs())
                .fold(0.0, f64::max)
        };
        let (fitted, ends) = (worst(|(clock, _)| clock.ppm), worst(|(_, ends)| ends));
        assert!(fitted < ends, "fitted off by up to {fitted}, first to last by {ends}");
    }

    #[test]
    fn the_stated_length_is_enough() {
        let (short, _) = run(-120.0, 10, 1_000_000, 400_000);
        assert!(!short.trusted(), "{short:?}");
        let seconds = run(-120.0, 60, 1_000_000, 400_000).0.trusted_after.get().div_ceil(1_000_000_000) + 1;
        let (long, _) = run(-120.0, seconds.max(200), 1_000_000, 400_000);
        assert!(long.trusted(), "{long:?}");
        assert!((long.ppm + 120.0).abs() < TRUSTED_PPM, "{long:?}");
    }

    #[test]
    fn two_blocks_are_no_measurement() {
        let mut fit = ClockFit::new(48_000);
        fit.add(0, 0);
        fit.add(480, 10_000_000);
        assert_eq!(fit.estimate(), None);
    }
}
