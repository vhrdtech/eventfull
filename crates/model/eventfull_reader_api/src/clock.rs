//! The clocks of a recording as its feed defines them.

use eventfull_time::{Clock, ClockKey, ClockOrigin};
use ww_tape::ClockDefOwned;

use crate::FoundClockOwned;

impl FoundClockOwned {
    /// The clock as the feed defines it.
    pub fn definition(&self) -> ClockDefOwned {
        let clock = &self.clock;
        ClockDefOwned {
            number: self.number,
            key: ww_tape::ClockKey::new(clock.key.0),
            rate: clock.rate,
            resolution: clock.resolution,
            origin: match clock.origin {
                ClockOrigin::Free => ww_tape::ClockOrigin::Free,
                ClockOrigin::Boot => ww_tape::ClockOrigin::Boot,
                ClockOrigin::UnixEpoch => ww_tape::ClockOrigin::UnixEpoch,
                ClockOrigin::MediaStart => ww_tape::ClockOrigin::MediaStart,
                ClockOrigin::RunStart => ww_tape::ClockOrigin::SessionStart,
                ClockOrigin::Epoch => ww_tape::ClockOrigin::Epoch,
            },
            label: clock.label.clone(),
            owner: [0; 32],
        }
    }
}

/// The clock that a feed defines by `def`, for [`JobCheck::clock_defined`](crate::JobCheck::clock_defined). None for one
/// that no recording can have: it keeps no time, or its origin is of a later version.
pub fn defined_clock(def: &ClockDefOwned) -> Option<Clock> {
    let origin = match def.origin {
        ww_tape::ClockOrigin::Free => ClockOrigin::Free,
        ww_tape::ClockOrigin::Boot => ClockOrigin::Boot,
        ww_tape::ClockOrigin::UnixEpoch => ClockOrigin::UnixEpoch,
        ww_tape::ClockOrigin::MediaStart => ClockOrigin::MediaStart,
        ww_tape::ClockOrigin::SessionStart => ClockOrigin::RunStart,
        ww_tape::ClockOrigin::Epoch => ClockOrigin::Epoch,
        ww_tape::ClockOrigin::Order | ww_tape::ClockOrigin::Unknown(_) => return None,
    };
    Clock::new(ClockKey(def.key.get()), origin, def.rate, def.resolution, def.label.clone()).ok()
}

#[cfg(test)]
mod tests {
    use eventfull_time::{Clock, ClockDefOwned, ClockKey, ClockOrigin, Rate};
    use exact_units::{Magnitude, MagnitudeOf};
    use ww_tape::ClockNum;

    use super::defined_clock;
    use crate::FoundClockOwned;

    #[test]
    fn a_clock_is_the_same_on_both_sides_of_the_feed() {
        let origins = [
            ClockOrigin::Free,
            ClockOrigin::Boot,
            ClockOrigin::UnixEpoch,
            ClockOrigin::MediaStart,
            ClockOrigin::RunStart,
            ClockOrigin::Epoch,
        ];
        for origin in origins {
            let clock = ClockDefOwned {
                key: ClockKey(7),
                origin,
                rate: Rate::new(Magnitude::pow10(9)),
                resolution: MagnitudeOf::new(Magnitude::pow10(-6)),
                label: "file".to_owned(),
            };
            let said = Clock::try_from(&clock).expect("a clock");
            let found = FoundClockOwned { number: ClockNum::new(3), clock };
            assert_eq!(found.definition().number, found.number);
            assert_eq!(defined_clock(&found.definition()), Some(said));
        }
    }
}
