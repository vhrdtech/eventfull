//! The device's clock against the host's: a map fitted to every block's host time, put on the run when it finishes.
//!
//! Each stretch of the recording whose device positions run on gets a segment: the least squares line of
//! [ClockFit](crate::ClockFit) through its blocks' host times. Its error bound is the farthest any of those host times
//! lies from the segment as stored, worked out exactly from the hull of the pairs, plus a tick for the source ticks
//! rounded down. Positions that jump back leave the time between unknown, so a new segment starts at the block after
//! the jump; the host times say where it lands.

use core::fmt;

use eventfull_time::{Clock, ClockError, ClockKey, ClockMap, ClockOrigin, MapError, MapSegment, Rate, Tick};
use exact_units::{Magnitude, Ratio64, Rounding};

use eventfull_audio_in::ClockFit;

/// The host clock's key: the one `eventfull_samples` and `eventfull_selfperf` give their 1 GHz host clock.
pub const HOST: ClockKey = ClockKey(0x4057);

/// Vertices on each side of a segment's hull; past it the segment ends and the next one starts.
///
/// Host times stepping around a line leave a few dozen; only a long run on a curving clock nears it.
const HULL_MAX: usize = 1024;

/// Segments a map holds; past it the recording gets no map.
const SEGMENTS_MAX: usize = 65_536;

/// The denominator of a segment's slope: host ticks a device tick to 1e-15.
const SLOPE_DEN: u64 = 1_000_000_000_000_000;

/// The host clock: a tick is a nanosecond of the clock the blocks are stamped by (the performance counter on Windows,
/// `CLOCK_MONOTONIC` on Linux), tick 0 the host's boot.
///
/// # Errors
///
/// None in practice: a 1 GHz clock is valid.
pub fn host_clock() -> Result<Clock, ClockError> {
    Clock::with_tick_resolution(HOST, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".to_owned())
}

/// Why a recording has no map to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoMap {
    /// No stretch of it had three blocks with host times apart.
    TooFewBlocks,
    /// Its positions jumped back more than 65 536 times.
    TooManySegments,
    /// A segment's ticks or error bound leave `i64` or `u64`.
    Range,
    /// The segments make no two-way map: a later one starts below the line of the one before.
    Refused(MapError),
}

impl fmt::Display for NoMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFewBlocks => f.write_str("no stretch of the recording has three blocks with host times apart"),
            Self::TooManySegments => write!(f, "the positions jumped back more than {SEGMENTS_MAX} times"),
            Self::Range => f.write_str("a segment of the map leaves the range of its ticks"),
            Self::Refused(_) => f.write_str("the segments make no map that keeps the order of the host times"),
        }
    }
}

impl core::error::Error for NoMap {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Refused(e) => Some(e),
            _ => None,
        }
    }
}

/// A point: a device tick and the host tick it was seen at.
type Point = (i64, i64);

/// `(p - o) × (q - o)`; none past `i128`.
fn cross(o: Point, p: Point, q: Point) -> Option<i128> {
    let d = |a: i64, b: i64| i128::from(a) - i128::from(b);
    d(p.0, o.0).checked_mul(d(q.1, o.1))?.checked_sub(d(p.1, o.1).checked_mul(d(q.0, o.0))?)
}

/// The upper and lower convex hull of points taken in ascending order of their device tick: the farthest point from
/// any line on either side is one of their vertices.
#[derive(Debug, Clone, Default)]
struct Hull {
    upper: Vec<Point>,
    lower: Vec<Point>,
}

/// Why a hull took no point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HullError {
    /// A side would pass [HULL_MAX] vertices.
    Full,
    /// The arithmetic leaves `i128`.
    Range,
}

impl Hull {
    /// Takes `p`, its device tick after every point's before; a refused point changes nothing.
    fn push(&mut self, p: Point) -> Result<(), HullError> {
        debug_assert!(self.upper.last().is_none_or(|l| l.0 < p.0), "points come in ascending order of their device tick");
        let keep = |side: &[Point], upper: bool| -> Result<usize, HullError> {
            let mut n = side.len();
            while let Some([.., o, q]) = side.get(..n) {
                let turn = cross(*o, *q, p).ok_or(HullError::Range)?;
                if (upper && turn < 0) || (!upper && turn > 0) {
                    break;
                }
                n -= 1;
            }
            if n >= HULL_MAX { Err(HullError::Full) } else { Ok(n) }
        };
        let (upper, lower) = (keep(&self.upper, true)?, keep(&self.lower, false)?);
        self.upper.truncate(upper);
        self.upper.push(p);
        self.lower.truncate(lower);
        self.lower.push(p);
        Ok(())
    }

    /// The farthest any point lies from `segment`'s line, in host ticks, rounded up; none past `u64`.
    fn error(&self, segment: &MapSegment) -> Option<u64> {
        let mut most = 0_i128;
        for &(a, b) in self.upper.iter().chain(&self.lower) {
            let low = segment.map_line(Tick(a), Rounding::Floor)?;
            let high = segment.map_line(Tick(a), Rounding::Ceil)?;
            let b = i128::from(b);
            most = most.max(b - i128::from(low.0)).max(i128::from(high.0) - b);
        }
        u64::try_from(most).ok()
    }
}

/// A stretch of the recording on one line: from device tick `a0` on.
#[derive(Debug, Clone)]
struct Piece {
    a0: Tick,
    fit: ClockFit,
    hull: Hull,
}

impl Piece {
    fn new(a0: Tick, rate: u32) -> Self {
        Self { a0, fit: ClockFit::new(rate), hull: Hull::default() }
    }

    /// Its segment up to device tick `a1`, or to the end; none before it has a line.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the line is an estimate; the error bound is worked out exactly against the segment as stored"
    )]
    fn segment(&self, a1: Option<Tick>, rate: u32) -> Result<Option<MapSegment>, NoMap> {
        let Some(line) = self.fit.line() else { return Ok(None) };
        let (position_0, host_0) = line.first;
        let slope = (line.host_per_device() * SLOPE_DEN as f64).round();
        let slope = Ratio64::new(slope as u64, SLOPE_DEN).filter(|_| slope >= 1.0 && slope < u64::MAX as f64);
        // frames from the first block's position to tick a0, as the device counts them
        let frames = self.a0.0 as f64 * f64::from(rate) / 1e9 - position_0 as f64;
        let b0 = i128::from(host_0) + (line.seconds_at(frames) * 1e9).round() as i128;
        let b0 = i64::try_from(b0).map(Tick).map_err(|_range| NoMap::Range)?;
        let line_only = MapSegment::new(self.a0, a1, b0, slope.ok_or(NoMap::Range)?, 0).ok_or(NoMap::Range)?;
        let error = self.hull.error(&line_only).and_then(|e| e.checked_add(1)).ok_or(NoMap::Range)?;
        Ok(MapSegment::new(self.a0, a1, b0, line_only.slope(), error))
    }
}

/// The map so far: the segments closed and the stretch going on.
#[derive(Debug, Clone)]
pub(crate) struct HostFit {
    rate: u32,
    closed: Vec<MapSegment>,
    open: Piece,
    /// Why there will be no map, once that is known.
    failed: Option<NoMap>,
}

impl HostFit {
    /// A fit for a device of `rate` frames a second, from device tick 0 on.
    pub(crate) fn new(rate: u32) -> Self {
        Self {
            rate,
            closed: Vec::new(),
            open: Piece::new(Tick(0), rate),
            failed: None,
        }
    }

    /// Ends the stretch going on before device tick `at`, where the next one starts.
    pub(crate) fn split(&mut self, at: Tick) {
        if self.failed.is_some() || at <= self.open.a0 {
            return;
        }
        match self.open.segment(Some(at), self.rate) {
            Ok(None) => {}
            Ok(Some(_)) if self.closed.len() >= SEGMENTS_MAX => self.failed = Some(NoMap::TooManySegments),
            Ok(Some(segment)) => self.closed.push(segment),
            Err(e) => self.failed = Some(e),
        }
        self.open = Piece::new(at, self.rate);
    }

    /// Takes a block whose first frame is at device tick `from` and whose host time `host` belongs to frame `frame`,
    /// at device tick `at`.
    pub(crate) fn add(&mut self, from: Tick, (frame, at): (u64, Tick), host: u64) {
        let Ok(host) = i64::try_from(host) else {
            self.failed = Some(NoMap::Range);
            return;
        };
        if self.failed.is_some() || self.open.hull.upper.last().is_some_and(|l| l.0 >= at.0) {
            return;
        }
        match self.open.hull.push((at.0, host)) {
            Ok(()) => {}
            Err(HullError::Full) => {
                self.split(from);
                if self.open.hull.push((at.0, host)).is_err() {
                    self.failed = Some(NoMap::Range);
                    return;
                }
            }
            Err(HullError::Range) => {
                self.failed = Some(NoMap::Range);
                return;
            }
        }
        self.open.fit.add(frame, host.unsigned_abs());
    }

    /// The map from device clock `from` to host clock `to` so far.
    pub(crate) fn map(&self, from: ClockKey, to: ClockKey) -> Result<ClockMap, NoMap> {
        if let Some(failed) = self.failed {
            return Err(failed);
        }
        let mut segments = self.closed.clone();
        segments.extend(self.open.segment(None, self.rate)?);
        if segments.is_empty() {
            return Err(NoMap::TooFewBlocks);
        }
        ClockMap::new(from, to, segments).map_err(NoMap::Refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hull_keeps_the_extreme_points_on_each_side() {
        let mut hull = Hull::default();
        for p in [(0, 0), (1, 5), (2, 1), (3, 4), (4, -2), (5, 0)] {
            hull.push(p).expect("room");
        }
        assert_eq!(hull.upper, [(0, 0), (1, 5), (3, 4), (5, 0)]);
        assert_eq!(hull.lower, [(0, 0), (4, -2), (5, 0)]);
        let flat = MapSegment::new(Tick(0), None, Tick(0), Ratio64::ONE, 0).expect("a segment");
        // (4, -2) is 6 below the line b = a
        assert_eq!(hull.error(&flat), Some(6));
    }

    #[test]
    fn points_on_a_curve_fill_the_hull_and_split_the_segment() {
        let mut fit = HostFit::new(1_000_000_000);
        let points = i64::try_from(HULL_MAX).expect("small") * 3;
        for k in 0..points {
            // a clock gaining ever faster: every point is on the lower hull
            let (a, b) = (k * 1_000_000, k * 1_000_000 + k * k);
            fit.add(Tick(a), (a.unsigned_abs(), Tick(a)), b.unsigned_abs());
        }
        let map = fit.map(ClockKey(1), HOST).expect("a map");
        assert!(map.segments().len() >= 3, "{:?}", map.segments());
        for k in 0..points {
            let (a, b) = (k * 1_000_000, k * 1_000_000 + k * k);
            let s = map.segment_at(Tick(a)).expect("covered");
            let on = s.map(Tick(a), Rounding::NearestEven).expect("maps");
            assert!(on.0.abs_diff(b) <= s.error(), "point {k}: {} against {b}, bound {}", on.0, s.error());
        }
    }

    #[test]
    fn two_blocks_make_no_map() {
        let mut fit = HostFit::new(48_000);
        fit.add(Tick(0), (480, Tick(10_000_000)), 5_000_000);
        fit.add(Tick(10_000_000), (960, Tick(20_000_000)), 15_000_000);
        assert_eq!(fit.map(ClockKey(1), HOST), Err(NoMap::TooFewBlocks));
    }
}
