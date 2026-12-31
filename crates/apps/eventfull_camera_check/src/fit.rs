//! A line through the times of a stream's frames: its rate, and how far each frame lies from it.

use exact_units::Fixed;
use exact_units::prefix::Nano;
use exact_units::units::Second;

/// Nanoseconds with a fraction.
pub type FloatNanos = Fixed<Second, Nano, f64>;

/// A line of times over frame numbers, by least squares.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// From one frame to the next.
    pub interval: FloatNanos,
    /// The root mean square of the frames' distances from the line.
    pub jitter: FloatNanos,
    /// The largest of them.
    pub farthest: FloatNanos,
}

impl Fit {
    /// Fits `points`, each a frame's number and its time in nanoseconds; `None` for fewer than two numbers.
    pub fn of(points: &[(u64, u64)]) -> Option<Self> {
        let (first, start) = *points.first()?;
        // from the first frame on, so that the numbers are small enough to be exact
        let from = |(number, time): (u64, u64)| (number as f64 - first as f64, time.wrapping_sub(start).cast_signed() as f64);
        let count = points.len() as f64;
        let sums = points
            .iter()
            .map(|point| from(*point))
            .fold((0.0, 0.0), |(x, y), (number, time)| (x + number, y + time));
        let (x_mean, y_mean) = (sums.0 / count, sums.1 / count);
        let (mut xx, mut xy) = (0.0, 0.0);
        for (x, y) in points.iter().map(|point| from(*point)) {
            xx += (x - x_mean) * (x - x_mean);
            xy += (x - x_mean) * (y - y_mean);
        }
        if xx <= 0.0 {
            return None;
        }
        let interval = xy / xx;
        let (mut squares, mut farthest) = (0.0, 0.0_f64);
        for (x, y) in points.iter().map(|point| from(*point)) {
            let off = (y - y_mean) - interval * (x - x_mean);
            squares += off * off;
            farthest = farthest.max(off.abs());
        }
        Some(Self {
            interval: FloatNanos::try_new(interval).ok()?,
            jitter: FloatNanos::try_new((squares / count).sqrt()).ok()?,
            farthest: FloatNanos::try_new(farthest).ok()?,
        })
    }

    /// Frames a second.
    pub fn rate(&self) -> f64 {
        1e9 / self.interval.get()
    }
}

#[cfg(test)]
mod tests {
    use super::Fit;

    #[test]
    fn a_gap_does_not_bend_the_line() {
        let points: Vec<_> = (0..100_u64)
            .filter(|i| !(20..60).contains(i))
            .map(|i| (i + 7, 5_000_000_000 + i * 20_000_000))
            .collect();
        let fit = Fit::of(&points).expect("a line");
        assert!((fit.rate() - 50.0).abs() < 1e-6, "{fit:?}");
        assert!(fit.farthest.get() < 1.0, "{fit:?}");
    }

    #[test]
    fn frames_early_and_late_are_jitter() {
        let points: Vec<_> = (0..1000_u64).map(|i| (i, 1_000_000_000 + i * 10_000_000 + (i % 2) * 2_000_000)).collect();
        let fit = Fit::of(&points).expect("a line");
        assert!((fit.jitter.get() - 1e6).abs() < 1e4, "{fit:?}");
        assert!((fit.rate() - 100.0).abs() < 1e-3, "{fit:?}");
    }

    #[test]
    fn one_frame_has_no_rate() {
        assert_eq!(Fit::of(&[]), None);
        assert_eq!(Fit::of(&[(3, 7)]), None);
        assert_eq!(Fit::of(&[(3, 7), (3, 9)]), None);
    }
}
