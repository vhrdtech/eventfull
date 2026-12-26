//! Where the pointer puts the cursor (TL-156): on any tick it gives, on the nearest sample or item of a track, or on
//! the nearest multiple of a fixed period.
//!
//! A click, a drag of the cursor and a click on the ruler give a tick; [CursorSnap], saved in the layout
//! ([crate::Layout::cursor_snap]), says where the cursor goes from it. A period counts from tick 0 of the view's clock:
//! on a wall clock every millisecond of the second, on a boot clock every millisecond since the boot. Keys, commands and
//! the playhead put the cursor where they say; only the pointer snaps.

use std::time::Duration;

use eventfull_store::{LayerStretch, StoreError};
use eventfull_time::{Clock, Tick};
use shrink_wrap::prelude::*;

use eventfull_core::TrackId;

use crate::events::EventLayers;

/// Nanoseconds in a second.
const NS_PER_S: u128 = 1_000_000_000;

/// The periods a person picks from in the timeline's settings: 1 µs to 1 s by decades.
pub const SNAP_PERIODS: [Duration; 7] = [
    Duration::from_micros(1),
    Duration::from_micros(10),
    Duration::from_micros(100),
    Duration::from_millis(1),
    Duration::from_millis(10),
    Duration::from_millis(100),
    Duration::from_secs(1),
];

/// Where the pointer puts the cursor (TL-156), saved in the layout ([crate::Layout::cursor_snap]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum CursorSnap {
    /// On the tick the pointer gives.
    #[default]
    Free,
    /// On the nearest sample of a series track, or the nearest item start of an events track, on the view's clock;
    /// where the track has none to snap to, as [CursorSnap::Free].
    Samples {
        /// The track.
        track: TrackId,
    },
    /// On the nearest multiple of a period from tick 0 of the view's clock; a period of 0 as [CursorSnap::Free].
    Period {
        /// The period in nanoseconds: 1 000 000 snaps to every millisecond.
        // spirit-level: allow(C0033) saved data: the layout's wire shape (w5.0) keeps the field
        period_ns: u64,
    },
}

impl CursorSnap {
    /// Its name in a menu: "free", "samples", "period".
    pub fn name(self) -> &'static str {
        match self {
            Self::Free | Self::Unknown(_) => "free",
            Self::Samples { .. } => "samples",
            Self::Period { .. } => "period",
        }
    }
}

/// The multiple of `period` nearest `t` on `clock`, counted from its tick 0.
///
/// It is rounded to a tick; a tie goes to the later one. None for a period of 0, on a clock that counts places, or past what the arithmetic holds:
/// the pointer's tick stays.
pub fn snap_to_period(clock: &Clock, t: Tick, period: Duration) -> Option<Tick> {
    let (num, den) = clock.ticks_per_second()?.parts();
    // t ticks are t·den/num seconds: k = round(t·den·1e9 / (num·period)), back at k·num·period / (den·1e9), period in ns
    let ticks_den = u128::from(den).checked_mul(NS_PER_S)?;
    let period = u128::from(num).checked_mul(period.as_nanos()).filter(|p| *p != 0)?;
    let (ticks_den, period) = (i128::try_from(ticks_den).ok()?, i128::try_from(period).ok()?);
    let k = div_nearest(i128::from(t.0).checked_mul(ticks_den)?, period)?;
    let at = div_nearest(k.checked_mul(period)?, ticks_den)?;
    i64::try_from(at).ok().map(Tick)
}

/// `n / d` rounded to the nearest, a tie up; `d > 0`. None past `i128`.
fn div_nearest(n: i128, d: i128) -> Option<i128> {
    Some(n.checked_mul(2)?.checked_add(d)?.div_euclid(d.checked_mul(2)?))
}

/// The tick of the sample of `stretches` nearest `t`, the earlier on a tie; None without samples.
pub fn series_nearest(stretches: &[LayerStretch], t: i64) -> Option<Tick> {
    // the stretches are in time order: the one starting at or before t and the next hold the two nearest samples
    let k = stretches.partition_point(|s| s.first_tick().is_none_or(|f| f <= t));
    let mut best: Option<i64> = None;
    let mut take = |c: i64| {
        if best.is_none_or(|b| c.abs_diff(t) < b.abs_diff(t) || (c.abs_diff(t) == b.abs_diff(t) && c < b)) {
            best = Some(c);
        }
    };
    for s in k.checked_sub(1).and_then(|i| stretches.get(i)).into_iter().chain(stretches.get(k)) {
        let samples = s.samples();
        let (Some(first), Some(last)) = (s.first_tick(), s.last_tick()) else {
            continue;
        };
        if t <= first {
            take(first);
            continue;
        }
        if t >= last {
            take(last);
            continue;
        }
        // the sample at or before t by the stretch's period, checked against its neighbours' own ticks
        let mut i = samples.start;
        let (mut lo, mut hi) = (samples.start, samples.end);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if s.tick(mid).is_some_and(|m| m <= t) {
                i = mid;
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        for j in [i, i + 1] {
            if let Some(c) = s.tick(j).filter(|_| samples.contains(&j)) {
                take(c);
            }
        }
    }
    best.map(Tick)
}

/// The start of the item of `layers` nearest `t`, the earlier on a tie; None without items.
///
/// # Errors
///
/// The store failed a read.
pub fn event_nearest(layers: EventLayers<'_, '_>, t: i64) -> Result<Option<Tick>, StoreError> {
    let Some(first) = layers.first_ordinal() else { return Ok(None) };
    let end = layers.end_ordinal();
    let at = layers.lower_bound(t)?;
    let before = match at.checked_sub(1).filter(|o| *o >= first) {
        Some(o) => layers.start(o)?,
        None => None,
    };
    let after = if at < end { layers.start(at)? } else { None };
    Ok(match (before, after) {
        (Some(b), Some(a)) => Some(if a.abs_diff(t) < b.abs_diff(t) { a } else { b }),
        (b, a) => b.or(a),
    }
    .map(Tick))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use eventfull_time::{Clock, Tick};

    use super::{div_nearest, snap_to_period};

    fn clock(per_s: u64) -> Clock {
        let rate = eventfull_time::Rate::new(exact_units::Magnitude::ratio(per_s, 1));
        Clock::with_tick_resolution(eventfull_time::ClockKey(1), eventfull_time::ClockOrigin::Free, rate, "test".to_owned())
            .expect("a clock")
    }

    /// TL-156: a period snaps to its nearest multiple from tick 0, on clocks finer and coarser than it.
    #[test]
    fn a_period_snaps_to_its_nearest_multiple() {
        let ns = clock(1_000_000_000);
        assert_eq!(snap_to_period(&ns, Tick(1_499_999), Duration::from_millis(1)), Some(Tick(1_000_000)));
        assert_eq!(
            snap_to_period(&ns, Tick(1_500_000), Duration::from_millis(1)),
            Some(Tick(2_000_000)),
            "a tie goes later"
        );
        assert_eq!(snap_to_period(&ns, Tick(-1_400_000), Duration::from_millis(1)), Some(Tick(-1_000_000)));
        assert_eq!(snap_to_period(&ns, Tick(-1_600_000), Duration::from_millis(1)), Some(Tick(-2_000_000)));
        assert_eq!(snap_to_period(&ns, Tick(7), Duration::from_nanos(0)), None, "no period");
        // a 48 kHz clock: 10 ms is 480 ticks
        let audio = clock(48_000);
        assert_eq!(snap_to_period(&audio, Tick(1000), Duration::from_millis(10)), Some(Tick(960)));
        // a 3 Hz clock: 1 s is 3 ticks; 10 ms rounds to the nearest tick
        let slow = clock(3);
        assert_eq!(snap_to_period(&slow, Tick(4), Duration::from_secs(1)), Some(Tick(3)));
        assert_eq!(snap_to_period(&slow, Tick(4), Duration::from_millis(10)), Some(Tick(4)));
        assert_eq!(snap_to_period(&ns, Tick(i64::MAX), Duration::from_secs(2_000_000_000)), None, "past i64");
        assert_eq!((div_nearest(5, 2), div_nearest(-5, 2), div_nearest(-7, 2)), (Some(3), Some(-2), Some(-3)));
    }
}
