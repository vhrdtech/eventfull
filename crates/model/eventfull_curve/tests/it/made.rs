//! Made curves: bands, a baseline and noise from fixed seeds, the same as the reference values were made over.

/// Uniform noise in -1..1 from a fixed linear congruential generator; its standard deviation is 1/√3.
pub fn noise(n: usize, seed: u64) -> Vec<f64> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (x >> 40) as f64 / f64::from(1 << 24) * 2.0 - 1.0
        })
        .collect()
}

/// Nearly normal noise of standard deviation 1: the sum of 12 uniform ones.
pub fn normal(n: usize, seed: u64) -> Vec<f64> {
    noise(12 * n, seed)
        .as_chunks::<12>()
        .0
        .iter()
        .map(|twelve| twelve.iter().sum::<f64>() / 2.0)
        .collect()
}

/// `n` places of x, `step` apart from `first`.
pub fn even(first: f64, step: f64, n: usize) -> Vec<f64> {
    (0..n).map(|i| first + step * i as f64).collect()
}

/// A Lorentz band at `x`.
pub fn lorentz(x: f64, height: f64, centre: f64, width: f64) -> f64 {
    let u = (x - centre) / width;
    height / (1.0 + 4.0 * u * u)
}

/// A Gauss band at `x`.
pub fn gauss(x: f64, height: f64, centre: f64, width: f64) -> f64 {
    let u = (x - centre) / width;
    height * libm::exp(-4.0 * std::f64::consts::LN_2 * u * u)
}

/// The curve of the baselines and of smoothing: two bands on a bent baseline, x, y and the true baseline.
pub fn two_bands() -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let x = even(100.0, 2.0, 300);
    let base: Vec<f64> = x.iter().map(|x| 50.0 + 0.05 * x + 20.0 * libm::exp(-((x - 300.0) / 200.0).powi(2))).collect();
    let y = x
        .iter()
        .zip(&base)
        .zip(noise(300, 7))
        .map(|((x, base), noise)| base + lorentz(*x, 100.0, 300.0, 20.0) + gauss(*x, 60.0, 420.0, 30.0) + noise)
        .collect();
    (x, y, base)
}

/// Asserts that two numbers differ by at most `by`.
#[track_caller]
pub fn near(a: f64, b: f64, by: f64) {
    assert!((a - b).abs() <= by, "{a} is not within {by} of {b}");
}
