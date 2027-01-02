//! What is left of data a keep rule let go of, drawn pale in its lane (CORE-277, TL-395).
//!
//! The data is gone: its hole stays, with its look, its word and its card. Under the hole's pattern the lane draws the thin
//! overview the store kept of it ([Store::overview]): for a series what its samples lay between, for events how many there were.
//! Nothing here is a sample or an item. No cursor, statistic, export or jump reads it, and it has types of its own.
//!
//! [GoneReads] holds what a lane read, a part of the axis wider than the window, so a pan reads nothing anew. [GoneOverview] is it
//! laid out, at most a mark for each point and hole.

use std::num::NonZeroU32;
use std::sync::Arc;

use eventfull_core::{OverviewRange, RunId, TrackId};
use eventfull_store::{Hole, HoleWhy, OverviewRead, Store};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};

use crate::axis::TimeAxis;
use crate::axis_move::AxisMove;
use crate::digits::group_digits;
use crate::dropped::DroppedMark;
use crate::holes::HoleMark;
use crate::lane_map::{LaneMap, Place};
use crate::series::{LaneDigits, LaneUnit, Wrap};

/// Columns of a tile: a read starts and ends at a tile of the axis, so a lane that pans within one reads nothing.
const TILE_COLUMNS: i128 = 256;
/// Columns one read asks for at most.
const COLUMNS_MAX: i128 = 1 << 14;

/// A stretch of what went, as a lane draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GoneMark {
    /// Where it starts and ends along the axis, held to the axis.
    pub along: (f64, f64),
    /// Its ticks on the track's clock.
    pub span: TickSpan,
    /// Items or samples that were there. They are gone.
    pub count: u64,
    /// Its height as a share of an event lane's band; 0 for samples, which have ranges.
    pub level: f64,
    /// Its ranges in the overview's.
    ranges: usize,
}

/// What is left of the data that went, laid out over a lane.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GoneOverview {
    /// In order along the axis.
    pub marks: Vec<GoneMark>,
    numbers: usize,
    ranges: Vec<Option<OverviewRange>>,
    /// More of it is there than was read so far: a later layout draws it.
    pub is_pending: bool,
    /// A part of it does not read, or is on another PC and not here yet.
    pub lacks_some: bool,
    /// Its means are no value of angles that wrap: the lane draws none.
    pub without_means: bool,
    /// How the lane writes its numbers, for the card of a place; none for items.
    pub(crate) written: Option<(LaneDigits, LaneUnit)>,
}

impl GoneOverview {
    pub(crate) fn clear(&mut self) {
        self.marks.clear();
        self.ranges.clear();
        (self.numbers, self.written) = (0, None);
        (self.is_pending, self.lacks_some, self.without_means) = (false, false, false);
    }

    /// Whether nothing is left: no rule let go of anything here, or it keeps no overview.
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// Numbers a sample had; 0 for items.
    pub fn numbers(&self) -> usize {
        self.numbers
    }

    /// What number `number` of the samples of `mark` lay between; none for a number without a value there.
    pub fn range(&self, mark: &GoneMark, number: usize) -> Option<OverviewRange> {
        if number >= self.numbers {
            return None;
        }
        *self.ranges.get(mark.ranges + number)?
    }

    /// The lowest and highest value of number `number` over all marks.
    pub fn bounds(&self, number: usize) -> Option<(f64, f64)> {
        self.marks
            .iter()
            .filter_map(|m| self.range(m, number))
            .filter(|r| r.min.is_finite() && r.max.is_finite())
            .map(|r| (r.min, r.max))
            .reduce(hull)
    }

    /// The mark at `along`, within `reach` points.
    pub fn at(&self, along: f64, reach: f64) -> Option<&GoneMark> {
        let from = self.marks.partition_point(|m| m.along.1 + reach < along);
        self.marks.get(from).filter(|m| m.along.0 - reach <= along)
    }

    /// What the samples of `m` lay between, over all channels, as the lane writes its numbers.
    fn between(&self, m: &GoneMark) -> Option<String> {
        let (digits, unit) = self.written.as_ref()?;
        let (lo, hi) = (0..self.numbers).filter_map(|n| self.range(m, n)).map(|r| (r.min, r.max)).reduce(hull)?;
        let text = |v: f64| digits.value_text(v, unit.display()).trim().to_owned();
        let of = if self.numbers > 1 { " over all channels" } else { "" };
        Some(format!("from {} to {}{of}", text(lo), text(hi)))
    }

    /// What a card says of the place at `along` in hole `of`: that only this is left, what it tells there, and of how many.
    pub fn said(&self, of: &HoleMark, along: f64) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let Some(m) = self.at(along, 1.0) else {
            return Some("The data is gone. Only its overview is left.".to_owned());
        };
        let (one, many) = if self.numbers == 0 {
            ("item", "items")
        } else {
            ("sample", "samples")
        };
        let what = if m.count == 1 { one } else { many };
        let mut count = group_digits(m.count);
        // a mark of several holes names the first alone
        if let (HoleWhy::Dropped(h), 0) = (of.hole.why, of.joined) {
            let all = h.items.1.saturating_sub(h.items.0);
            if all > m.count {
                count = format!("{count} of {}", group_digits(all));
            }
        }
        Some(match self.between(m) {
            Some(text) => format!("The data is gone. Only its overview is left: {count} {what} here, {text}."),
            None => format!("The data is gone. Only its overview is left: {count} {what} here."),
        })
    }

    /// Tells each of `holes` that has a mark under it.
    pub(crate) fn tell(&self, holes: &mut [HoleMark]) {
        for h in holes.iter_mut().filter(|h| matches!(h.hole.why, HoleWhy::Dropped(_))) {
            let from = self.marks.partition_point(|m| m.along.1 <= h.along.0);
            h.has_overview = self.marks.get(from).is_some_and(|m| m.along.0 < h.along.1);
        }
    }

    /// Takes its values as angles of `w`. Those further apart than half a turn may lie on either side of the wrap, or have gone all
    /// round: they take the whole lane, as the arc between them is not known.
    pub(crate) fn wrap(&mut self, w: Wrap) {
        self.without_means = true;
        for r in self.ranges.iter_mut().flatten() {
            let turns = ((r.min - w.lo()) / w.period()).floor() * w.period();
            let (min, max) = (r.min - turns, r.max - turns);
            let is_known = max - min <= w.span_max() && max <= w.hi();
            (r.min, r.max) = if is_known { (min, max) } else { (w.lo(), w.hi()) };
        }
    }

    /// Moves it with its lane.
    pub(crate) fn move_along(&mut self, by: &AxisMove<'_>) {
        for m in &mut self.marks {
            by.stretch(&mut m.along);
        }
    }

    /// Lay out `read`, that of `run`, where `gone` says that its data went.
    fn add(&mut self, read: &OverviewRead, gone: &[TickSpan], axis: &TimeAxis, place: &Place<'_>) {
        if self.marks.is_empty() {
            self.numbers = read.numbers();
        } else if self.numbers != read.numbers() {
            return;
        }
        let (start, end) = (axis.start().get(), axis.end().get());
        let along = |t: Tick| Some(place.x(t)).filter(|s| !s.is_nan());
        for (i, s) in read.spans().iter().enumerate() {
            let from = gone.partition_point(|g| g.end() <= s.span.start());
            for span in gone.iter().skip(from).take_while(|g| g.start() <= s.span.end()).filter_map(|g| g.intersect(s.span)) {
                if span.is_instant() && !s.span.is_instant() {
                    continue;
                }
                let Some((a, b)) = along(span.start()).zip(along(span.end())) else {
                    continue;
                };
                if b < start || a > end {
                    continue;
                }
                let ranges = self.ranges.len();
                self.ranges.extend((0..self.numbers).map(|n| read.range(i, n)));
                let along = (axis.along_clamped(FloatSecs::of(a)), axis.along_clamped(FloatSecs::of(b)));
                self.marks.push(GoneMark { along, span, count: s.count, level: 0.0, ranges });
            }
        }
    }
}

/// Whether `holes` say of all of `dropped` from where the first of them starts, one of them with what is left: the mark, which knows
/// neither its start nor why, would only hide that.
pub(crate) fn says_dropped(holes: &[HoleMark], dropped: DroppedMark) -> bool {
    let mut to: Option<f64> = None;
    for h in holes {
        match to {
            Some(t) if h.along.0 > t => break,
            Some(t) => to = Some(t.max(h.along.1)),
            None => to = Some(h.along.1),
        }
    }
    to.is_some_and(|t| t >= dropped.along.1) && holes.iter().any(|h| h.has_overview && h.along.0 < dropped.along.1)
}

pub(crate) fn hull(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0.min(b.0), a.1.max(b.1))
}

/// `shown` out to whole tiles of columns of a power of two of ticks, at most a point wide on `axis`, and how many columns that is.
fn tiles(shown: TickSpan, len_px: f64) -> Option<(TickSpan, NonZeroU32)> {
    let (lo, hi) = (i128::from(shown.start().0), i128::from(shown.end().0));
    #[expect(clippy::cast_possible_truncation, reason = "a lane's length in points, held to a bound")]
    let px = (len_px.clamp(1.0, COLUMNS_MAX as f64 / 4.0)) as i128;
    let column = 1_i128 << ((hi - lo) / px).max(1).ilog2();
    let tile = column * TILE_COLUMNS;
    let (from, to) = (lo.div_euclid(tile) * tile, (hi.div_euclid(tile) + 1) * tile);
    let held = |t: i128| i64::try_from(t.clamp(i128::from(i64::MIN), i128::from(i64::MAX))).ok();
    let span = TickSpan::new(Tick(held(from)?), Tick(held(to)?))?;
    let columns = u32::try_from((to - from) / column).ok().and_then(NonZeroU32::new)?;
    Some((span, columns))
}

/// The ticks that went of `run` by a keep rule, of `holes`, in order and apart.
fn gone_of(holes: &[Hole], run: RunId) -> Vec<TickSpan> {
    let mut gone: Vec<TickSpan> = Vec::new();
    for h in holes.iter().filter(|h| h.run == run && matches!(h.why, HoleWhy::Dropped(_))) {
        match gone.last_mut() {
            Some(last) if h.span.start() <= last.end() => *last = last.hull(h.span),
            _ => gone.push(h.span),
        }
    }
    gone
}

/// What was read of one run, and what it was asked for.
#[derive(Debug, Clone)]
struct Kept {
    run: RunId,
    asked: (TickSpan, NonZeroU32),
    /// The ticks that went as it was read: more of them, and it is read anew.
    gone: Vec<TickSpan>,
    read: Arc<OverviewRead>,
    /// The lowest and highest value of each number over all that went.
    whole: Vec<(f64, f64)>,
    is_whole: bool,
}

impl Kept {
    fn is_all(&self) -> bool {
        !self.read.has_more && !self.read.lacks_some && self.is_whole
    }
}

/// What a lane read of the overviews of its track, kept from frame to frame.
#[derive(Debug, Clone, Default)]
pub struct GoneReads {
    kept: Vec<Kept>,
}

impl GoneReads {
    /// Read what `store` has of `track` where `holes` say that a keep rule let data go, for a lane on `axis`, and lay it out.
    ///
    /// A call reads a bounded number of bytes ([Store::overview]); [GoneOverview::is_pending] says that a later one goes on. Ticks
    /// that don't place on the axis give nothing.
    pub fn lay(
        &mut self,
        store: &Store,
        (track, holes): (TrackId, &[Hole]),
        (axis, clock, map): (&TimeAxis, &Clock, Option<LaneMap<'_>>),
        out: &mut GoneOverview,
    ) {
        out.clear();
        let is_gone = |h: &Hole| matches!(h.why, HoleWhy::Dropped(_));
        if !holes.iter().any(is_gone) {
            self.kept.clear();
            return;
        }
        let Ok(place) = Place::new(axis, clock, map) else { return };
        let shown = place.shown(axis, clock).and_then(|s| TickSpan::new(s.lo, s.hi));
        let Some(asked) = shown.and_then(|s| tiles(s, axis.len_px())) else {
            return;
        };
        let mut runs: Vec<RunId> = holes.iter().filter(|h| is_gone(h)).map(|h| h.run).collect();
        runs.sort_unstable();
        runs.dedup();
        self.kept.retain(|k| runs.contains(&k.run));
        for run in runs {
            let gone = gone_of(holes, run);
            let at = self.kept.iter().position(|k| k.run == run);
            let is_read = at.and_then(|i| self.kept.get(i)).is_some_and(|k| k.asked == asked && k.gone == gone && k.is_all());
            if !is_read {
                let had = at.map(|i| self.kept.swap_remove(i));
                self.kept.push(read(store, (run, track), (asked, gone), had));
            }
            let Some(k) = self.kept.iter().find(|k| k.run == run) else {
                continue;
            };
            out.is_pending |= k.read.has_more || !k.is_whole;
            out.lacks_some |= k.read.lacks_some;
            out.add(&k.read, &k.gone, axis, &place);
        }
        out.marks.sort_by(|a, b| a.along.0.total_cmp(&b.along.0));
    }

    /// The lowest and highest value of number `number` over all that went, wherever the lane looks.
    pub fn bounds(&self, number: usize) -> Option<(f64, f64)> {
        self.kept
            .iter()
            .filter_map(|k| k.whole.get(number))
            .filter(|(lo, hi)| lo <= hi)
            .copied()
            .reduce(hull)
    }

    /// The most numbers a sample of it had.
    pub fn numbers(&self) -> usize {
        self.kept.iter().map(|k| k.whole.len()).max().unwrap_or(0)
    }
}

/// Read the overview of `key`; the bounds of all of it stay those of `had` where no more went since.
fn read(store: &Store, key: (RunId, TrackId), (asked, gone): ((TickSpan, NonZeroU32), Vec<TickSpan>), had: Option<Kept>) -> Kept {
    let read = Arc::new(store.overview(key, asked.0, asked.1));
    let had = had.filter(|k| k.gone == gone && k.is_whole);
    let (whole, is_whole) = had.map_or_else(
        || {
            let all = gone.iter().copied().reduce(TickSpan::hull).unwrap_or(asked.0);
            let all = store.overview(key, all, NonZeroU32::MIN);
            let mut whole = vec![(f64::INFINITY, f64::NEG_INFINITY); all.numbers()];
            for (n, of) in whole.iter_mut().enumerate() {
                for r in (0..all.spans().len())
                    .filter_map(|i| all.range(i, n))
                    .filter(|r| r.min.is_finite() && r.max.is_finite())
                {
                    *of = hull(*of, (r.min, r.max));
                }
            }
            (whole, !all.has_more)
        },
        |k| (k.whole, true),
    );
    Kept { run: key.0, asked, gone, read, whole, is_whole }
}

#[cfg(test)]
mod tests {
    use eventfull_store::HoleWhy;

    use super::*;

    fn ticks(from: i64, to: i64) -> TickSpan {
        TickSpan::new(Tick(from), Tick(to)).expect("in order")
    }

    fn of(ranges: &[(f64, f64)]) -> GoneOverview {
        let marks = ranges.iter().zip(0_i32..).enumerate().map(|(i, (_, at))| GoneMark {
            along: (f64::from(at), f64::from(at + 1)),
            span: ticks(i64::from(at), i64::from(at + 1)),
            count: 1,
            level: 0.0,
            ranges: i,
        });
        GoneOverview {
            marks: marks.collect(),
            numbers: 1,
            ranges: ranges.iter().map(|(min, max)| Some(OverviewRange { min: *min, max: *max, mean: *min })).collect(),
            ..GoneOverview::default()
        }
    }

    /// An arc that is known is drawn where it lies; one that may have crossed the wrap takes the whole lane.
    #[test]
    fn angles_keep_a_known_arc_alone() {
        let mut gone = of(&[(10.0, 20.0), (370.0, 380.0), (350.0, 365.0), (5.0, 355.0)]);
        gone.wrap(Wrap::ZeroTo360Deg);
        let got: Vec<_> = gone.marks.iter().map(|m| gone.range(m, 0).map(|r| (r.min, r.max)).expect("a range")).collect();
        assert_eq!(got, [(10.0, 20.0), (10.0, 20.0), (0.0, 360.0), (0.0, 360.0)]);
        assert!(gone.without_means, "a mean of angles is none");
    }

    /// A window moved within a tile asks for the same, and never for more columns than it may.
    #[test]
    fn a_small_move_asks_for_the_same_ticks() {
        let at = |from: i64| tiles(ticks(from, from + 1_000_000), 1000.0).expect("ticks");
        let (span, columns) = at(10_000_000);
        assert_eq!(at(10_000_100), (span, columns));
        assert!(span.start() <= Tick(10_000_000) && span.end() >= Tick(11_000_000), "{span:?}");
        assert!((1000..=2048 + 512).contains(&columns.get()), "{columns}");
        let (_, most) = tiles(ticks(i64::MIN, i64::MAX), f64::MAX).expect("ticks");
        assert!(i128::from(most.get()) <= COLUMNS_MAX, "{most}");
    }

    /// The older mark goes only where the holes say of all of it, with what is left.
    #[test]
    fn the_older_mark_goes_where_holes_say_more() {
        let run = RunId { record: [1; 16], nonce: 0 };
        let hole = |from: f64, to: f64, has_overview: bool| HoleMark {
            along: (from, to),
            span: ticks(0, 1),
            hole: Hole { layer: run, run, span: ticks(0, 1), why: HoleWhy::Gap },
            joined: 0,
            has_overview,
        };
        let dropped = DroppedMark { along: (0.0, 50.0), items: 3 };
        assert!(says_dropped(&[hole(5.0, 60.0, true)], dropped));
        assert!(says_dropped(&[hole(5.0, 20.0, false), hole(20.0, 50.0, true)], dropped));
        assert!(!says_dropped(&[hole(5.0, 60.0, false)], dropped), "nothing is left");
        assert!(!says_dropped(&[hole(5.0, 20.0, true), hole(30.0, 60.0, true)], dropped), "some of it is not said");
        assert!(!says_dropped(&[], dropped));
    }
}
