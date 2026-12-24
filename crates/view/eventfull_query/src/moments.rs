//! Mean, RMS and deviation of numbers as they come.

/// `n` as a number to reckon with.
#[expect(clippy::cast_precision_loss, reason = "counts and lengths to reckon with; a count is under 2^53")]
pub(crate) fn real(n: u64) -> f64 {
    n as f64
}

/// The figures of the finite numbers added.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Moments {
    pub count: u64,
    least: f64,
    most: f64,
    mean: f64,
    /// The sum of the squares of the differences to the mean
    squares: f64,
}

impl Moments {
    pub(crate) fn add(&mut self, x: f64) {
        if !x.is_finite() {
            return;
        }
        (self.least, self.most) = if self.count == 0 {
            (x, x)
        } else {
            (self.least.min(x), self.most.max(x))
        };
        self.count += 1;
        let before = x - self.mean;
        self.mean += before / real(self.count);
        self.squares += before * (x - self.mean);
    }

    fn some(&self, x: f64) -> Option<f64> {
        (self.count > 0 && x.is_finite()).then_some(x)
    }

    pub(crate) fn least(&self) -> Option<f64> {
        self.some(self.least)
    }

    pub(crate) fn most(&self) -> Option<f64> {
        self.some(self.most)
    }

    pub(crate) fn mean(&self) -> Option<f64> {
        self.some(self.mean)
    }

    /// The square root of the mean square.
    pub(crate) fn rms(&self) -> Option<f64> {
        self.some((self.mean * self.mean + self.squares / real(self.count)).sqrt())
    }

    /// The RMS of the differences to the mean.
    pub(crate) fn deviation(&self) -> Option<f64> {
        self.some((self.squares / real(self.count)).sqrt())
    }
}

/// Two numbers that come together: how one goes with the other.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Joint {
    count: u64,
    means: (f64, f64),
    squares: (f64, f64),
    product: f64,
}

impl Joint {
    pub(crate) fn add(&mut self, a: f64, b: f64) {
        self.count += 1;
        let n = real(self.count);
        let (da, db) = (a - self.means.0, b - self.means.1);
        self.means.0 += da / n;
        self.means.1 += db / n;
        self.squares.0 += da * (a - self.means.0);
        self.squares.1 += db * (b - self.means.1);
        self.product += da * (b - self.means.1);
    }

    /// Their correlation, -1 to 1; none where one of them does not change.
    pub(crate) fn correlation(&self) -> Option<f64> {
        let size = (self.squares.0 * self.squares.1).sqrt();
        (size > 0.0 && size.is_finite()).then(|| (self.product / size).clamp(-1.0, 1.0))
    }

    /// How much the second changes when the first changes by 1, by least squares.
    pub(crate) fn gain(&self) -> Option<f64> {
        let gain = self.product / self.squares.0;
        (self.squares.0 > 0.0 && gain.is_finite()).then_some(gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_are_those_of_the_numbers() {
        let mut m = Moments::default();
        for x in [f64::NAN, 1.0, 3.0, -1.0, 5.0, f64::INFINITY] {
            m.add(x);
        }
        assert_eq!((m.count, m.least(), m.most(), m.mean()), (4, Some(-1.0), Some(5.0), Some(2.0)));
        assert_eq!(m.rms(), Some(3.0));
        assert_eq!(m.deviation(), Some(5.0_f64.sqrt()));
        assert_eq!(Moments::default().rms(), None);
    }

    #[test]
    fn a_scaled_copy_goes_with_its_original() {
        let mut j = Joint::default();
        for x in [1.0, 4.0, 2.0, 8.0] {
            j.add(x, 3.0 - 2.0 * x);
        }
        assert!(j.correlation().is_some_and(|c| (c + 1.0).abs() < 1e-12));
        assert!(j.gain().is_some_and(|g| (g + 2.0).abs() < 1e-12));
        assert_eq!(Joint::default().correlation(), None);
    }
}
