//! Runs of an older build whose clocks another definition took the place of.
//!
//! Before core's wire w4.18 all runs of a project file shared one clock per key and one map per pair of clocks, so
//! a later definition also changed what earlier runs read. Such a file reads as it always did; the scan of its
//! definitions in file order tells which runs that may have hit.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::RunId;
use ww_tape::{ClockDefOwned, ClockMapOwned, DescribeOwned, OwnerId};

use crate::describe::is_entry_key;

/// What a file's definitions, taken in order, say of the clocks its runs share.
#[derive(Debug, Default)]
pub(crate) struct SharedDefinitions {
    clocks: BTreeMap<u32, ClockDefOwned>,
    maps: BTreeMap<(u32, u32), ClockMapOwned>,
    users: BTreeMap<u32, Users>,
    redefined: BTreeSet<RunId>,
}

/// The runs with a track on one shared clock.
#[derive(Debug, Default)]
struct Users {
    runs: Vec<RunId>,
    /// Whether the clock or a map from it was replaced while one run alone used it: its own correction, unless another
    /// run comes to the clock after it
    replaced: bool,
}

impl SharedDefinitions {
    /// Take the next definition of the file.
    pub fn take(&mut self, d: DescribeOwned) {
        match d {
            // one with an owner is that run's alone
            DescribeOwned::Clock(c) if c.owner == [0; 32] => {
                let number = c.number.get();
                let new = c.clone();
                if self.clocks.insert(number, c).is_some_and(|was| was != new) {
                    self.replaced(number);
                }
            }
            DescribeOwned::Map(m) => {
                let pair = (m.from.get(), m.to.get());
                let new = m.clone();
                if self.maps.insert(pair, m).is_some_and(|was| was != new) {
                    self.replaced(pair.0);
                }
            }
            DescribeOwned::Track(t) if !is_entry_key(&t.key) => {
                let clock = t.clock.get();
                if let Some(run) = RunId::from_tape(&OwnerId(t.owner)).filter(|_| self.clocks.contains_key(&clock)) {
                    self.used(clock, run);
                }
            }
            _ => {}
        }
    }

    /// The runs whose shared clock, or a map from it, was defined differently again while or after they used it.
    pub fn redefined(&self) -> Vec<RunId> {
        self.redefined.iter().copied().collect()
    }

    fn replaced(&mut self, clock: u32) {
        let Some(users) = self.users.get_mut(&clock) else { return };
        if users.runs.len() > 1 {
            // which of them defined it again is not in the file
            self.redefined.extend(users.runs.iter().copied());
        } else {
            users.replaced = true;
        }
    }

    fn used(&mut self, clock: u32, run: RunId) {
        let users = self.users.entry(clock).or_default();
        if users.runs.contains(&run) {
            return;
        }
        if core::mem::take(&mut users.replaced) {
            self.redefined.extend(users.runs.iter().copied());
        }
        users.runs.push(run);
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Ratio64};
    use ww_tape::{ClockNum, Magnitude, MapSegment};

    use super::*;
    use crate::describe::{clock_to_tape, store_track};

    fn run(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: 1 }
    }

    fn clock(number: u32, exponent: i8) -> DescribeOwned {
        let rate = Rate::new(Magnitude::pow10(exponent));
        let clock = Clock::with_tick_resolution(ClockKey(u64::from(number)), ClockOrigin::Boot, rate, "dev".to_owned());
        DescribeOwned::Clock(clock_to_tape(number, &clock.expect("a clock")))
    }

    fn map(at: i64) -> DescribeOwned {
        let segment = MapSegment::new(0, None, at, Ratio64::ONE, 0).expect("a segment");
        DescribeOwned::Map(ClockMapOwned {
            from: ClockNum::new(1),
            to: ClockNum::new(2),
            segments: vec![segment],
        })
    }

    /// A track of run `n` on clock 1.
    fn track(n: u8) -> DescribeOwned {
        let mut def = store_track(u32::from(n), 1, "adc", "Marker");
        def.owner = run(n).to_tape().0;
        DescribeOwned::Track(def)
    }

    fn redefined(all: Vec<DescribeOwned>) -> Vec<RunId> {
        let mut shared = SharedDefinitions::default();
        for d in all {
            shared.take(d);
        }
        shared.redefined()
    }

    #[test]
    fn a_later_runs_clock_or_map_names_the_run_before_it() {
        assert_eq!(redefined(vec![clock(1, 9), track(1), clock(1, 6), track(2)]), [run(1)]);
        assert_eq!(redefined(vec![clock(1, 9), map(0), track(1), map(5), track(2)]), [run(1)]);
    }

    #[test]
    fn a_change_while_runs_share_a_clock_names_them_all() {
        let all = vec![clock(1, 9), map(0), track(1), track(2), map(5)];
        assert_eq!(redefined(all), [run(1), run(2)], "either may have made it");
    }

    #[test]
    fn a_run_that_corrects_its_own_map_and_equal_definitions_name_no_run() {
        assert_eq!(redefined(vec![clock(1, 9), map(0), track(1), map(5), map(6)]), []);
        assert_eq!(redefined(vec![clock(1, 9), map(0), track(1), clock(1, 9), map(0), track(2)]), []);
    }

    #[test]
    fn a_clock_with_an_owner_names_no_run() {
        let owned = |n: u8, exponent| {
            let DescribeOwned::Clock(mut c) = clock(1, exponent) else {
                unreachable!("a clock")
            };
            c.owner = run(n).to_tape().0;
            DescribeOwned::Clock(c)
        };
        assert_eq!(redefined(vec![owned(1, 9), track(1), owned(2, 6), track(2)]), []);
    }
}
