//! The samples of a series, counted.

use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_follow::InputError;
use eventfull_store::{ChainReader, NodeView, NumberBufs, PieceSources, zero_of};
use exact_units::{Magnitude, Ratio64};
use ww_tape::samples::Scalar;
use ww_tape::series::SeriesGrid;
use ww_tape::{ElementDesc, ItemNum, ItemsOwned, SampleShape, TrackDefOwned, TrackKindOwned};

use crate::columns::Stat;
use crate::counter::{Error, Lanes, Tally, factor, lanes_of, ticks_of};
use crate::detail::{self, AROUND, Largest};

/// Values of one piece at most, unless one sample holds more.
const VALUES_MAX: usize = 1 << 18;
/// Summary nodes a piece looks at, at least, where the levels allow: fewer say less about where samples change.
const NODES: u64 = 16;

/// Samples of one scale.
#[derive(Debug, Clone)]
struct Stretch {
    items: Range<u64>,
    /// What brings a number to the scale of the definition
    factor: f64,
    grid: SeriesGrid,
}

impl Stretch {
    /// The tick of sample `item`.
    fn tick(&self, period: Ratio64, item: u64) -> i64 {
        self.grid.tick(period, ItemNum::new(item)).unwrap_or(i64::MAX)
    }

    /// The samples of `items` before tick `past`, up to the first that is not.
    fn before(&self, period: Ratio64, items: &Range<u64>, past: i64) -> u64 {
        let (mut from, mut to) = (items.start, items.end);
        while from < to {
            let mid = from.midpoint(to);
            if self.tick(period, mid) < past {
                from = mid + 1;
            } else {
                to = mid;
            }
        }
        from
    }
}

/// A series being counted.
#[derive(Debug)]
pub(crate) struct Samples {
    track: TrackId,
    element: ElementDesc,
    /// The definition's scale
    scale: Magnitude,
    period: Ratio64,
    /// The number that stands for zero
    zero: f64,
    /// The least and the most a whole number of the element can be, as stored
    limits: Option<(f64, f64)>,
    /// Values a sample holds, and those counted
    width: usize,
    lanes: Range<usize>,
    /// Whether the summaries tell a node of one number from others
    summed: bool,
    /// The scales of the samples before `known`
    stretches: Vec<Stretch>,
    known: u64,
    bufs: NumberBufs,
    detail: detail::Samples,
}

/// The least and the most number `element` can store; None for a float and a bool.
fn limits_of(element: &ElementDesc) -> Option<(f64, f64)> {
    if matches!(element.scalar(), Scalar::F32 | Scalar::F64 | Scalar::Bool) {
        return None;
    }
    let bits = i32::from(element.bits);
    Some(if element.signed {
        let half = libm::exp2(f64::from(bits - 1));
        (-half, half - 1.0)
    } else {
        (0.0, libm::exp2(f64::from(bits)) - 1.0)
    })
}

/// Whether the number `stored` is one of `limits`.
fn at_end(limits: Option<(f64, f64)>, stored: f64) -> bool {
    limits.is_some_and(|(least, most)| stored <= least || stored >= most)
}

/// Keep `x` of sample `item` where it is larger than the largest so far, or as large and earlier.
fn larger(largest: &mut Option<Largest>, item: u64, x: f64) {
    let is_larger = largest
        .as_ref()
        .is_none_or(|l| x.abs() > l.value.abs() || (x.abs() >= l.value.abs() && item < l.item));
    if is_larger {
        *largest = Some(Largest { item, value: x, tick: 0, around: Vec::new(), read: 0..0 });
    }
}

/// The values one sample or cell of `def` holds.
fn width_of(element: ElementDesc, channels: u32) -> Result<usize, Error> {
    let lanes = SampleShape::new(element, channels).lanes();
    lanes
        .and_then(|l| usize::try_from(l).ok())
        .filter(|l| *l > 0)
        .ok_or(Error::Input(InputError::Parts))
}

/// Samples that are all one number in each value counted.
struct Constant {
    items: Range<u64>,
    values: Vec<f64>,
}

impl Samples {
    pub fn new(def: &TrackDefOwned, lanes: Lanes) -> Result<Self, Error> {
        let (TrackKindOwned::Series(series), ItemsOwned::Numbers { element, .. }) = (&def.kind, &def.items) else {
            return Err(InputError::NotNumbers.into());
        };
        let width = width_of(*element, series.channels.0)?;
        // NaN is left out of a node's least and greatest, but its sum keeps it
        let float = matches!(element.scalar(), Scalar::F32 | Scalar::F64);
        // the summaries of an element with a zero of its own hold other numbers than its samples
        let summed = element.zero.is_none() && series.summaries.is_some_and(|s| s.stats.min && s.stats.max && (s.stats.sum || !float));
        let (zero, limits) = (zero_of(element), limits_of(element));
        let lanes = lanes_of(lanes, width)?;
        let shown = limits.map(|(least, most)| (least - zero, most - zero));
        Ok(Self {
            detail: detail::Samples::new(lanes.len(), ticks_of(series.period), shown),
            period: series.period,
            zero,
            limits,
            track: eventfull_store::describe::track_def_id(def),
            element: *element,
            scale: series.scale,
            width,
            lanes,
            summed,
            stretches: Vec::new(),
            known: 0,
            bufs: NumberBufs::default(),
        })
    }

    pub fn detail(&self) -> &detail::Samples {
        &self.detail
    }

    pub fn lanes(&self) -> Range<usize> {
        self.lanes.clone()
    }

    pub fn worth(&self) -> Magnitude {
        self.scale
    }

    /// Count the next samples; the end of those held.
    pub fn read_piece<P: PieceSources>(&mut self, reader: &ChainReader<P>, tally: &mut Tally<'_>) -> Result<u64, Error> {
        let held = reader.sealed_end(self.track)?.items;
        if let Some(dropped) = reader.dropped(self.track)? {
            tally.skip_dropped(dropped.items.end.min(held));
        }
        let to_hole = tally.skip_holes(&reader.dropped_between(self.track), held);
        // a power of two on its own multiples: summary nodes fill it
        let samples = (VALUES_MAX / self.width).max(1);
        let batch = 1u64 << samples.ilog2();
        let end = to_hole.min((*tally.at / batch + 1).saturating_mul(batch));
        if *tally.at >= end {
            return Ok(held);
        }
        self.know(reader, end)?;
        let piece = *tally.at..end;
        let mut found = 0;
        for i in self.stretches.partition_point(|s| s.items.end <= piece.start)..self.stretches.len() {
            let Some(s) = self.stretches.get(i).filter(|s| s.items.start < piece.end).cloned() else {
                break;
            };
            let part = s.items.start.max(piece.start)..s.items.end.min(piece.end);
            found += self.read_part(reader, part, &s, tally)?;
        }
        self.read_around(reader)?;
        tally.unread((piece.end - piece.start).saturating_sub(found));
        *tally.at = end;
        Ok(held)
    }

    /// Take the scales of the samples up to `end`, once for as many as the reader holds.
    fn know<P: PieceSources>(&mut self, reader: &ChainReader<P>, end: u64) -> Result<(), Error> {
        if end <= self.known {
            return Ok(());
        }
        let (timeline, _) = reader.series_timeline(self.track)?;
        self.stretches.clear();
        self.stretches.extend(timeline.stretches().iter().map(|s| Stretch {
            items: s.first_item.get()..s.end_item.get(),
            factor: factor(s.grid.scale, self.scale),
            grid: s.grid,
        }));
        self.known = self.stretches.last().map_or(end, |s| s.items.end.max(end));
        Ok(())
    }

    /// Count samples `part`, all of scale `of`; how many were found.
    fn read_part<P: PieceSources>(
        &mut self,
        reader: &ChainReader<P>,
        part: Range<u64>,
        of: &Stretch,
        tally: &mut Tally<'_>,
    ) -> Result<u64, Error> {
        let width = self.width;
        let mut at = part.start;
        let mut found = 0;
        let constant = self.constant(reader, &part, of.grid.scale)?;
        let nodes = constant.iter().map(|n| n.items.clone()).chain(std::iter::once(part.end..part.end));
        for items in nodes {
            while at < items.start {
                let mut next = at;
                let mut bufs = core::mem::take(&mut self.bufs);
                let read = reader.visit_numbers(self.track, at..items.start, &mut bufs, &mut |first, values| {
                    let samples = (values.len() / width) as u64;
                    next = first.saturating_add(samples);
                    found += samples;
                    self.take(first..next, values, of, tally);
                });
                self.bufs = bufs;
                read?;
                at = if next < items.start {
                    self.past_damage(reader, next)?
                } else {
                    next
                };
            }
            at = items.end;
        }
        for Constant { items, values } in &constant {
            self.take_constant(items, values, of, tally);
            found += items.end - items.start;
        }
        Ok(found)
    }

    /// The next samples of `items` that share a column, and its rows.
    fn column(&mut self, items: &Range<u64>, of: &Stretch) -> (u64, &mut [Stat]) {
        let tick = of.tick(self.period, items.start);
        let columns = &mut self.detail.columns;
        columns.cover(tick, of.tick(self.period, items.end - 1));
        let to = of.before(self.period, items, columns.past(tick)).max(items.start + 1);
        (to, columns.at(tick))
    }

    /// Count samples `items`, whose numbers `values` are.
    fn take(&mut self, items: Range<u64>, values: &[f64], of: &Stretch, tally: &mut Tally<'_>) {
        let (zero, limits, first) = (self.zero, self.limits, self.lanes.start);
        let mut samples = (items.start..).zip(values.chunks_exact(self.width));
        let mut from = items.start;
        while from < items.end {
            let (to, _) = self.column(&(from..items.end), of);
            let detail = &mut self.detail;
            let column = detail.columns.at(of.tick(self.period, from));
            for (item, sample) in samples.by_ref().take(usize::try_from(to - from).unwrap_or(usize::MAX)) {
                let kept = column.iter_mut().zip(&mut detail.largest).zip(&mut detail.at_limit);
                for ((stored, spread), ((stat, largest), at_limit)) in sample.iter().skip(first).zip(&mut *tally.spreads).zip(kept) {
                    let x = (stored - zero) * of.factor;
                    spread.add(x);
                    if x.is_finite() {
                        stat.add(x, 1);
                        *at_limit += u64::from(at_end(limits, *stored));
                        larger(largest, item, x);
                    }
                }
            }
            from = to;
        }
    }

    /// Count samples `items` that each hold `values` in the values counted.
    fn take_constant(&mut self, items: &Range<u64>, values: &[f64], of: &Stretch, tally: &mut Tally<'_>) {
        let times = items.end - items.start;
        for (lane, (stored, spread)) in values.iter().zip(&mut *tally.spreads).enumerate() {
            let x = (stored - self.zero) * of.factor;
            spread.add_many(x, times);
            if !x.is_finite() {
                continue;
            }
            if let (Some(largest), Some(at_limit)) = (self.detail.largest.get_mut(lane), self.detail.at_limit.get_mut(lane)) {
                larger(largest, items.start, x);
                *at_limit += if at_end(self.limits, *stored) { times } else { 0 };
            }
        }
        let zero = self.zero;
        let mut from = items.start;
        while from < items.end {
            let (to, column) = self.column(&(from..items.end), of);
            for (stored, stat) in values.iter().zip(column) {
                let x = (stored - zero) * of.factor;
                if x.is_finite() {
                    stat.add(x, to - from);
                }
            }
            from = to;
        }
    }

    /// Read the samples around each largest one that is new, or that had fewer after it than the track holds now.
    fn read_around<P: PieceSources>(&mut self, reader: &ChainReader<P>) -> Result<(), Error> {
        let half = (AROUND / 2) as u64;
        for (lane, largest) in self.detail.largest.iter_mut().enumerate() {
            let Some(largest) = largest else { continue };
            let Some(of) = self.stretches.iter().find(|s| s.items.contains(&largest.item)) else {
                continue;
            };
            let asked = largest.item.saturating_sub(half).max(of.items.start)..(largest.item + half + 1).min(of.items.end);
            if asked == largest.read {
                continue;
            }
            largest.around.clear();
            largest.tick = of.tick(self.period, largest.item);
            reader.visit_numbers(self.track, asked.clone(), &mut self.bufs, &mut |first, values| {
                let samples = (first..).zip(values.iter().skip(self.lanes.start + lane).step_by(self.width));
                largest
                    .around
                    .extend(samples.map(|(item, x)| (of.tick(self.period, item), (x - self.zero) * of.factor)));
            })?;
            largest.read = asked;
        }
        Ok(())
    }

    /// The end of the chunk that holds sample `item`, or the next chunk's start: where a read that stopped at `item`
    /// goes on.
    fn past_damage<P: PieceSources>(&self, reader: &ChainReader<P>, item: u64) -> Result<u64, Error> {
        let chunks = reader.chunks(self.track)?;
        let past = chunks.iter().filter_map(|c| {
            let end = c.first_item.saturating_add(c.count);
            (end > item).then_some(if c.first_item > item { c.first_item } else { end })
        });
        Ok(past.min().unwrap_or(u64::MAX))
    }

    /// The summary nodes inside `part` whose samples are all one number in each value counted.
    fn constant<P: PieceSources>(&self, reader: &ChainReader<P>, part: &Range<u64>, scale: Magnitude) -> Result<Vec<Constant>, Error> {
        let mut nodes = Vec::new();
        if !self.summed {
            return Ok(nodes);
        }
        let size_max = ((part.end - part.start) / NODES).max(1);
        let levels = reader.series_levels(self.track)?;
        let Some((level, _)) = levels.into_iter().filter(|(_, size)| *size <= size_max).max_by_key(|(_, size)| *size) else {
            return Ok(nodes);
        };
        reader.series_reads(self.track)?.visit(level, part.clone(), |n| {
            let items = n.first_item..n.first_item.saturating_add(n.items);
            if n.scale == scale && part.start <= items.start && items.end <= part.end {
                nodes.extend(self.same(n).map(|values| Constant { items, values }));
            }
        })?;
        nodes.sort_by_key(|n| n.items.start);
        Ok(nodes)
    }

    /// The numbers of node `n`, where each value counted is one number all through it.
    fn same(&self, n: &NodeView<'_>) -> Option<Vec<f64>> {
        let parts = usize::try_from(self.element.parts.0).ok().filter(|p| *p > 0)?;
        let float = matches!(self.element.scalar(), Scalar::F32 | Scalar::F64);
        let of = |lane: usize| {
            let c = n.channels.get(lane / parts)?;
            let (least, most) = (c.min.get(lane % parts)?.as_f64(), c.max.get(lane % parts)?.as_f64());
            let numbers = !float || c.sum.get(lane % parts)?.is_finite();
            (least == most && numbers).then_some(least)
        };
        self.lanes.clone().map(of).collect()
    }
}
