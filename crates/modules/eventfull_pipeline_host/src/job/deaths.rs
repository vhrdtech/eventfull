//! When a job is started again, and when not.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use eventfull_feed_api::Input;
use eventfull_pipeline_api::{At, PipelineErrorOwned, StatusOwned};
use eventfull_time::Tick;

use crate::Policy;

/// Where a program died: the first item that was not worked off, of each input where the program did not say which one it
/// worked on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    /// At these items.
    Items(Vec<Place>),
    /// In a source, which has no items to count by: two deaths may be at different ones.
    Source,
}

/// An item that was not worked off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    at: At,
    /// Of a bank of digital signals, up to where it was worked off: that goes on without an item too
    known_to: Option<Tick>,
}

impl Spot {
    /// The place that `status` tells of a job over `inputs`.
    pub fn of(inputs: &[Input], status: &StatusOwned) -> Self {
        if let Some(PipelineErrorOwned::Failed { at: Some(at), .. }) = &status.error
            && inputs.iter().any(|input| input.track == at.track)
        {
            let done = status.done.iter().find(|done| done.track == at.track);
            return Self::Items(vec![Place { at: *at, known_to: done.and_then(|done| done.known_to) }]);
        }
        let first = |input: &Input| {
            let done = status.done.iter().find(|done| done.track == input.track && done.run == input.run);
            let item = done.map_or(input.first_item, |done| done.next_item);
            Place {
                at: At { track: input.track, item },
                known_to: done.and_then(|done| done.known_to),
            }
        };
        Self::Items(inputs.iter().map(first).collect())
    }

    /// The item, where there is one only.
    pub fn at(&self) -> Option<At> {
        match self {
            Self::Items(items) if items.len() == 1 => items.first().map(|place| place.at),
            _ => None,
        }
    }
}

impl fmt::Display for Spot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let items = match self {
            Self::Source => return f.write_str("its source"),
            Self::Items(items) if items.is_empty() => return f.write_str("its start"),
            Self::Items(items) => items,
        };
        for (n, Place { at, known_to }) in items.iter().enumerate() {
            let or = if n == 0 { "" } else { " or " };
            write!(f, "{or}item {} of track {}", at.item.get(), at.track.get())?;
            if let Some(Tick(tick)) = known_to {
                write!(f, " at tick {tick}")?;
            }
        }
        Ok(())
    }
}

/// The deaths of the programs of a job.
#[derive(Debug)]
pub struct Deaths {
    max: usize,
    within: Duration,
    /// When, the last ones only: at most one more than `max`
    times: VecDeque<Duration>,
    last: Option<Spot>,
}

impl Deaths {
    pub fn new(policy: &Policy) -> Self {
        Self {
            max: usize::try_from(policy.restarts_max).unwrap_or(usize::MAX),
            within: policy.restarts_within,
            times: VecDeque::new(),
            last: None,
        }
    }

    /// A program died at `spot`, at the time `now`. Why the job is not started again; None when it is.
    pub fn died(&mut self, now: Duration, spot: &Spot) -> Option<String> {
        while self.times.front().is_some_and(|at| now.saturating_sub(*at) >= self.within) {
            self.times.pop_front();
        }
        self.times.push_back(now);
        if self.last.as_ref() == Some(spot) && *spot != Spot::Source {
            return Some(format!("the program died a second time at {spot}"));
        }
        self.last = Some(spot.clone());
        let count = self.times.len();
        (count > self.max).then(|| format!("the program died {count} times within {} s, the last time at {spot}", self.within.as_secs()))
    }
}

#[cfg(test)]
mod tests {
    use ww_tape::{ItemNum, TrackNum};

    use super::*;

    fn spot(item: u64) -> Spot {
        quiet(item, None)
    }

    fn quiet(item: u64, known_to: Option<Tick>) -> Spot {
        let at = At { track: TrackNum::new(11), item: ItemNum::new(item) };
        Spot::Items(vec![Place { at, known_to }])
    }

    #[test]
    fn a_bank_in_which_nothing_changed_still_went_on() {
        let mut deaths = Deaths::new(&Policy::default());
        let hours = |n: u64| Duration::from_secs(n * 3600);
        assert_eq!(deaths.died(hours(0), &quiet(5, Some(Tick(100)))), None);
        assert_eq!(deaths.died(hours(1), &quiet(5, Some(Tick(200)))), None, "a later time");
        let end = deaths.died(hours(2), &quiet(5, Some(Tick(200)))).expect("the same place");
        assert!(end.contains("item 5 of track 11 at tick 200"), "{end}");
    }

    #[test]
    fn deaths_count_within_their_time() {
        let mut deaths = Deaths::new(&Policy::default());
        let minutes = |n: u64| Duration::from_secs(n * 60);
        for (n, item) in [(0, 1), (4, 2), (8, 3), (12, 4), (16, 5)] {
            assert_eq!(deaths.died(minutes(n), &spot(item)), None, "three in ten minutes, at {n}");
        }
        let end = deaths.died(minutes(17), &spot(6)).expect("the fourth");
        assert!(end.contains("4 times") && end.contains("item 6 of track 11"), "{end}");
    }

    #[test]
    fn deaths_of_a_source_count_by_time_alone() {
        let mut deaths = Deaths::new(&Policy::default());
        for _ in 0..3 {
            assert_eq!(deaths.died(Duration::ZERO, &Spot::Source), None);
        }
        assert!(deaths.died(Duration::ZERO, &Spot::Source).is_some(), "the fourth");
    }

    #[test]
    fn a_second_death_at_the_same_item_is_the_last() {
        let mut deaths = Deaths::new(&Policy::default());
        assert_eq!(deaths.died(Duration::ZERO, &spot(640)), None);
        let end = deaths.died(Duration::from_hours(24), &spot(640)).expect("the same item");
        assert!(end.contains("item 640 of track 11"), "{end}");
    }
}
