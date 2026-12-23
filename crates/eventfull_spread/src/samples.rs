//! The samples of a series, counted.

use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_follow::InputError;
use eventfull_store::{ChainReader, NodeView, NumberBufs, PieceSources, zero_of};
use exact_units::Magnitude;
use ww_tape::samples::Scalar;
use ww_tape::{ElementDesc, ItemsOwned, SampleShape, TrackDefOwned, TrackKindOwned};

use crate::counter::{Error, Lanes, Tally, factor, lanes_of};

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
    scale: Magnitude,
}

/// A series being counted.
#[derive(Debug)]
pub(crate) struct Samples {
    track: TrackId,
    element: ElementDesc,
    /// The definition's scale
    scale: Magnitude,
    /// Values a sample holds, and those counted
    width: usize,
    lanes: Range<usize>,
    /// Whether the summaries tell a node of one number from others
    summed: bool,
    /// The scales of the samples before `known`
    stretches: Vec<Stretch>,
    known: u64,
    bufs: NumberBufs,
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
        Ok(Self {
            track: eventfull_store::describe::track_def_id(def),
            element: *element,
            scale: series.scale,
            width,
            lanes: lanes_of(lanes, width)?,
            summed,
            stretches: Vec::new(),
            known: 0,
            bufs: NumberBufs::default(),
        })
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
        // a power of two on its own multiples: summary nodes fill it
        let samples = (VALUES_MAX / self.width).max(1);
        let batch = 1u64 << samples.ilog2();
        let end = held.min((*tally.at / batch + 1).saturating_mul(batch));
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
            scale: s.grid.scale,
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
        let (zero, width, lanes) = (zero_of(&self.element), self.width, self.lanes.clone());
        let mut at = part.start;
        let mut found = 0;
        let constant = self.constant(reader, &part, of.scale)?;
        let nodes = constant.iter().map(|n| n.items.clone()).chain(std::iter::once(part.end..part.end));
        for items in nodes {
            while at < items.start {
                let mut next = at;
                reader.visit_numbers(self.track, at..items.start, &mut self.bufs, &mut |first, values| {
                    for sample in values.chunks_exact(width) {
                        for (x, spread) in sample.iter().skip(lanes.start).zip(&mut *tally.spreads) {
                            spread.add((x - zero) * of.factor);
                        }
                    }
                    let samples = (values.len() / width) as u64;
                    next = first.saturating_add(samples);
                    found += samples;
                })?;
                at = if next < items.start {
                    self.past_damage(reader, next)?
                } else {
                    next
                };
            }
            at = items.end;
        }
        for Constant { items, values } in &constant {
            for (x, spread) in values.iter().zip(&mut *tally.spreads) {
                spread.add_many((x - zero) * of.factor, items.end - items.start);
            }
            found += items.end - items.start;
        }
        Ok(found)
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
