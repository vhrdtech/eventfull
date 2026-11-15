use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use rand::Rng;
use tokio::sync::RwLock;

use crate::Track;
use crate::time::Duration as DurationNs;
use crate::time::Instant;

#[derive(Clone)]
pub struct Settings {
    pub paused: bool,
    pub generator_step: Duration,

    pub start_from: Instant,
    pub event_step: Delay,
    /// If None - events, if Some - spans
    pub event_duration: Option<DurationNs>,
    /// Batch N events together, sleeping N*delay in between
    pub batch: Option<u32>,
}

#[derive(Clone)]
pub enum Delay {
    Constant(DurationNs),
    RandomInRange(DurationNs, DurationNs),
    // RandomFromSet(Vec<NanoSeconds>),
}

pub async fn event_generator(track: Arc<RwLock<Track>>, settings: Arc<RwLock<Settings>>) {
    // let mut event_id = 0;
    // CORE-17: `Settings::start_from` is ignored here, the stream always starts at 0
    let mut event_time = Instant(0);
    loop {
        let settings = settings.read().await.clone();

        if settings.paused {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }

        let events = next_events(&settings, &mut event_time, settings.batch.map(|b| if b == 0 { 1 } else { b }).unwrap_or(1));
        {
            let mut track = track.write().await;
            for r in events {
                track.insert(r, &[], 0);
            }
        }

        tokio::time::sleep(settings.generator_step).await;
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

/// Synchronous counterpart of [`event_generator`] for tests and demos: inserts `count` events into `track`
/// following `settings` (`start_from`, `event_step`, `event_duration`; `paused`, `generator_step` and `batch`
/// only matter to the async loop), each with empty data and `flags`. Returns the time after the last one.
/// With `Delay::Constant` the result is deterministic.
pub fn fill_track(track: &mut Track, settings: &Settings, count: u32, flags: u32) -> Instant {
    let mut event_time = settings.start_from;
    for range in next_events(settings, &mut event_time, count) {
        track.insert(range, &[], flags);
    }
    event_time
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
            paused: false,
            generator_step: Duration::from_millis(1),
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
}
