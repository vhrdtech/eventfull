//! Synthetic event streams for tests and demos: [`Generator`] appends batches to a track as its owner calls
//! [`Generator::step`], [`fill_track`] inserts a fixed number of events at once.

use std::ops::RangeInclusive;

use rand::Rng;

use crate::Track;
use crate::time::Duration as DurationNs;
use crate::time::Instant;

/// The shape of a generated stream.
#[derive(Clone)]
pub struct Settings {
    /// Start of the first event.
    pub start_from: Instant,
    /// Time from one event start to the next.
    pub event_step: Delay,
    /// If None - events, if Some - spans
    pub event_duration: Option<DurationNs>,
    /// Events [`Generator::step`] inserts per call; `None` and 0 mean 1.
    pub batch: Option<u32>,
}

/// Time between event starts.
#[derive(Clone)]
pub enum Delay {
    Constant(DurationNs),
    RandomInRange(DurationNs, DurationNs),
    // RandomFromSet(Vec<NanoSeconds>),
}

/// A stream of synthetic events that continues where the last call left off.
///
/// The owner decides when to call [`step`](Self::step) (a timer, each frame, a worker thread) and may change
/// [`settings`](Self::settings) between calls.
pub struct Generator {
    /// Read on every call.
    pub settings: Settings,
    next: Instant,
}

impl Generator {
    /// A stream whose first event starts at `settings.start_from`.
    pub fn new(settings: Settings) -> Self {
        let next = settings.start_from;
        Generator { settings, next }
    }

    /// Start of the next event to be generated.
    pub fn next_start(&self) -> Instant {
        self.next
    }

    /// Inserts one batch (`settings.batch` events) into `track`, each with empty data and `flags`.
    /// Returns the start of the next event.
    pub fn step(&mut self, track: &mut Track, flags: u32) -> Instant {
        let count = self.settings.batch.map(|b| b.max(1)).unwrap_or(1);
        self.fill(track, count, flags)
    }

    /// Inserts `count` events into `track`, each with empty data and `flags`. Returns the start of the next event.
    pub fn fill(&mut self, track: &mut Track, count: u32, flags: u32) -> Instant {
        for range in next_events(&self.settings, &mut self.next, count) {
            track.insert(range, &[], flags);
        }
        self.next
    }
}

/// The next `count` ranges of the generated stream, advancing `event_time` past them.
fn next_events(settings: &Settings, event_time: &mut Instant, count: u32) -> Vec<RangeInclusive<Instant>> {
    let mut events = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let event_end = settings
            .event_duration
            .map(|d| Instant(event_time.0 + d.0 as i64))
            .unwrap_or(Instant(event_time.0 + 1));
        events.push(*event_time..=event_end);
        match settings.event_step {
            Delay::Constant(delay) => {
                *event_time = Instant(event_time.0 + delay.0 as i64);
            }
            Delay::RandomInRange(smallest, biggest) => {
                let delay = rand::rng().random_range(smallest.0..biggest.0);
                *event_time = Instant(event_time.0 + delay as i64);
            }
        }
    }
    events
}

/// Inserts `count` events into `track` from `settings.start_from`, each with empty data and `flags`; a one-shot
/// [`Generator`]. Returns the time after the last one. With `Delay::Constant` the result is deterministic.
pub fn fill_track(track: &mut Track, settings: &Settings, count: u32, flags: u32) -> Instant {
    Generator::new(settings.clone()).fill(track, count, flags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TrackId, Ty};

    fn track() -> Track {
        Track::new(TrackId("t".into()), Ty::Unit, 0, 0)
    }

    fn settings(step: Delay, duration: Option<DurationNs>) -> Settings {
        Settings {
            start_from: Instant(1_000),
            event_step: step,
            event_duration: duration,
            batch: None,
        }
    }

    #[test]
    fn constant_step_spans_are_deterministic() {
        let mut t = track();
        let end = fill_track(&mut t, &settings(Delay::Constant(DurationNs(100)), Some(DurationNs(40))), 5, 0b1);
        assert_eq!(end, Instant(1_500));
        assert_eq!(t.len(), 5);
        let ranges: Vec<_> = t.iter(..).map(|(r, _, _, flags)| (r.start().0, r.end().0, flags)).collect();
        assert_eq!(
            ranges,
            vec![
                (1_000, 1_040, 1),
                (1_100, 1_140, 1),
                (1_200, 1_240, 1),
                (1_300, 1_340, 1),
                (1_400, 1_440, 1)
            ]
        );
    }

    #[test]
    fn instant_events_are_one_ns_long() {
        let mut t = track();
        fill_track(&mut t, &settings(Delay::Constant(DurationNs(10)), None), 3, 0);
        let ranges: Vec<_> = t.iter(..).map(|(r, ..)| r.end().0 - r.start().0).collect();
        assert_eq!(ranges, vec![1, 1, 1]);
    }

    #[test]
    fn random_step_stays_in_range() {
        let mut t = track();
        let end = fill_track(&mut t, &settings(Delay::RandomInRange(DurationNs(10), DurationNs(20)), None), 100, 0);
        assert!((1_000 + 100 * 10..1_000 + 100 * 20).contains(&end.0));
    }

    #[test]
    fn generator_continues_from_the_last_step_in_batches() {
        let mut t = track();
        let mut g = Generator::new(Settings {
            batch: Some(3),
            ..settings(Delay::Constant(DurationNs(10)), None)
        });
        assert_eq!(g.step(&mut t, 0), Instant(1_030));
        assert_eq!(g.step(&mut t, 0), Instant(1_060));
        g.settings.batch = Some(0);
        assert_eq!(g.step(&mut t, 0), Instant(1_070));
        let starts: Vec<_> = t.iter(..).map(|(r, ..)| r.start().0).collect();
        assert_eq!(starts, vec![1_000, 1_010, 1_020, 1_030, 1_040, 1_050, 1_060]);
        assert_eq!(g.next_start(), Instant(1_070));
    }
}
