//! How far a job is behind its inputs.

use std::collections::{BTreeMap, BTreeSet};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{News, ReadItems, RunTrack, Runs, RunsError};
use eventfull_pipeline_api::StatusOwned;
use eventfull_time::{Clock, ClockKey, ClockOrigin, Tick};
use ww_tape::{ClockDefOwned, TrackNum};

/// The most pieces of news one call looks at for the first items that are left.
const LOOKS_MAX: usize = 1024;

/// How far the job of `status` is behind what `runs` holds, for [View::behind](crate::View::behind): from the start of the
/// first item it did not work off yet to that of the newest one, of the track where that is longest.
///
/// Zero when nothing is left to work off. None where the runs do not know their newest items, or have no clock that counts
/// time. It reads the runs a little, so it is asked for as often as a person looks, not for each batch.
///
/// # Errors
///
/// The runs cannot be read.
pub fn lag<R: Runs>(runs: &R, status: &StatusOwned) -> Result<Option<Duration>, RunsError> {
    let newest = runs.newest()?;
    if newest.is_empty() {
        return Ok(None);
    }
    let known = newest.iter().map(|(number, _)| *number).collect();
    let (left, is_whole) = first_left(runs.after(&status.done)?.reader()?, &known)?;
    let tracks = runs.tracks()?;
    let behind = newest.into_iter().filter_map(|(number, newest)| {
        let from = match left.get(&number) {
            Some(first) => *first,
            // it has none, unless the look at the runs ended before one came
            None if is_whole => newest,
            None => return None,
        };
        length(clock_of(&tracks, number)?, from, newest)
    });
    Ok(behind.max())
}

/// The start of the next item of each of `tracks` that has one, and whether every item that is there was looked at or none
/// is needed any more. Another track may have got its first item since the newest ones were asked for: it does not count.
fn first_left<R>(mut reader: R, tracks: &BTreeSet<TrackNum>) -> Result<(BTreeMap<TrackNum, Tick>, bool), RunsError>
where
    R: ReadItems<Error: std::error::Error + Send + Sync + 'static>,
{
    let mut first = BTreeMap::new();
    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..LOOKS_MAX {
        if first.len() >= tracks.len() {
            return Ok((first, true));
        }
        // pending: what is there was read, and nobody waits for more
        let Poll::Ready(news) = reader.poll_next(&mut cx) else {
            return Ok((first, true));
        };
        let (track, start) = match news.map_err(|e| RunsError(Box::new(e)))? {
            Some(News::Events(batch)) => (batch.track, batch.items.starts.first().copied()),
            Some(News::Samples(batch)) => (batch.track, Some(batch.first_tick)),
            Some(News::Levels(batch)) => (batch.track, Some(batch.from.0)),
            Some(_) => continue,
            None => return Ok((first, true)),
        };
        if let Some(start) = start.filter(|_| tracks.contains(&track)) {
            first.entry(track).or_insert(Tick(start));
        }
    }
    Ok((first, false))
}

fn clock_of(tracks: &[RunTrack], number: TrackNum) -> Option<&ClockDefOwned> {
    tracks.iter().find(|track| track.def.number == number).map(|track| &track.clock)
}

/// The time from `from` to `to` on `clock`, zero where `to` is not later. None for a clock that counts places and no time.
fn length(clock: &ClockDefOwned, from: Tick, to: Tick) -> Option<Duration> {
    // only a length is worked out, so where tick 0 lies does not matter
    let clock = Clock::new(ClockKey(clock.key.get()), ClockOrigin::Free, clock.rate, clock.resolution, clock.label.clone()).ok()?;
    let (ticks, seconds) = clock.ticks_per_second()?.parts();
    let (ticks, seconds) = (u128::from(ticks), u128::from(seconds));
    let length = if to > from { u128::from(to.0.abs_diff(from.0)) } else { 0 };
    // both factors have 64 bits, so no product here passes 128
    let scaled = length.checked_mul(seconds)?;
    let whole = u64::try_from(scaled.checked_div(ticks)?).ok()?;
    let nanos = scaled.checked_rem(ticks)?.checked_mul(1_000_000_000)?.checked_div(ticks)?;
    Some(Duration::new(whole, u32::try_from(nanos).ok()?))
}

#[cfg(test)]
mod tests {
    use exact_units::MagnitudeOf;
    use ww_tape::{ClockNum, Magnitude};

    use super::*;

    fn clock(exponent: i8) -> ClockDefOwned {
        ClockDefOwned {
            number: ClockNum::new(1),
            key: ww_tape::ClockKey::new(1),
            rate: eventfull_time::Rate::new(Magnitude::pow10(exponent)),
            resolution: MagnitudeOf::new(Magnitude::pow10(-exponent)),
            origin: ww_tape::ClockOrigin::Boot,
            label: "host".into(),
            owner: [0; 32],
        }
    }

    #[test]
    fn ticks_are_a_time_by_the_rate_of_their_clock() {
        assert_eq!(length(&clock(9), Tick(5), Tick(1_500_000_005)), Some(Duration::from_millis(1500)));
        assert_eq!(length(&clock(3), Tick(-500), Tick(1000)), Some(Duration::from_millis(1500)));
        assert_eq!(length(&clock(3), Tick(1000), Tick(5)), Some(Duration::ZERO), "nothing is left");
        let all = length(&clock(9), Tick(i64::MIN), Tick(i64::MAX));
        assert_eq!(all, Some(Duration::from_nanos(u64::MAX)), "the longest there is");
    }
}
