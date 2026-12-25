//! A bursts track's items (AX-21) whose energies follow a power law: what a histogram of crackling noise shows (AX-2).
//!
//! The bursts come as a Poisson process; each one's energy is drawn from the law, its duration and peak follow from
//! it, so a histogram of either is heavy-tailed too.

use eventfull_core::Burst;
use eventfull_datagen::Rng;
use eventfull_time::Tick;
use exact_units::Fixed;
use shrink_wrap::SerializeShrinkWrapOwned as _;

use crate::{Item, SampleError};

/// The least energy a burst has, in FS²·s.
pub const ENERGY_LO: f64 = 1e-6;
/// The mean time from one burst to the next, in ticks of a nanosecond clock.
const GAP_MEAN: exact_units::Nanos<f64> = exact_units::Nanos::<f64>::bounded(20e6);
/// The shortest and longest burst.
const SPAN: (exact_units::Nanos<f64>, exact_units::Nanos<f64>) =
    (exact_units::Nanos::<f64>::bounded(0.2e6), exact_units::Nanos::<f64>::bounded(15e6));

/// `n` bursts on a nanosecond clock, energies of density exponent `alpha` above [ENERGY_LO], drawn from `seed`.
///
/// # Errors
///
/// When a burst does not encode.
pub fn burst_items(n: usize, alpha: f64, seed: u64) -> Result<Vec<Item>, SampleError> {
    let mut r = Rng::new(seed);
    let mut start = 0i64;
    (0..n)
        .map(|_| {
            start += r.exponential(GAP_MEAN.get()).max(1);
            let energy = r.power_law(ENERGY_LO, alpha);
            let span = (SPAN.0.get() * (energy / ENERGY_LO).powf(0.25)).min(SPAN.1.get());
            let peak = (energy / (span * 1e-9)).sqrt().min(1.0);
            let b = Burst {
                peak: fixed(peak),
                rise: fixed(span * 1e-9 * r.unit() / 2.0),
                energy: fixed(energy),
                centroid: fixed(400.0 + 4000.0 * r.unit()),
                ratio: fixed(4.0 + 20.0 * r.unit()),
                cut: span >= SPAN.1.get(),
            };
            let payload = b.to_ww_bytes_owned().map_err(SampleError::Bytes)?;
            Ok(Item {
                start: Tick(start),
                end: Tick(start + span as i64),
                flags: 0,
                payload,
            })
        })
        .collect()
}

/// `x` as a burst's number.
fn fixed<U>(x: f64) -> Fixed<U, exact_units::prefix::One, f32> {
    Fixed::try_new(x as f32).unwrap_or_else(|_| Fixed::try_new(f32::MAX).expect("the largest f32 fits"))
}
