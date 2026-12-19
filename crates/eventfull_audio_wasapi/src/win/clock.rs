//! The performance counter, in the units a block's host time comes in.

use exact_units::Nanos;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// The performance counter as a time; the clock WASAPI stamps blocks with.
#[derive(Clone, Copy)]
pub(crate) struct HostClock {
    frequency: u64,
}

impl HostClock {
    /// The counter with its frequency, fixed at boot.
    pub(crate) fn new() -> Self {
        let mut frequency = 0i64;
        // SAFETY: a valid out pointer; the call cannot fail since Windows XP.
        unsafe { QueryPerformanceFrequency(&raw mut frequency) }.expect("every Windows since XP has a performance counter");
        Self { frequency: u64::try_from(frequency).unwrap_or(0).max(1) }
    }

    /// The time now.
    pub(crate) fn now(self) -> Nanos<u64> {
        let mut ticks = 0i64;
        // SAFETY: a valid out pointer; the call cannot fail since Windows XP.
        unsafe { QueryPerformanceCounter(&raw mut ticks) }.expect("every Windows since XP has a performance counter");
        let nanos = u128::try_from(ticks).unwrap_or(0) * 1_000_000_000 / u128::from(self.frequency);
        Nanos::new(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
}
