//! The overview left of what a track's keep rules let go of, read for a lane (CORE-277): how many items or samples there were, and
//! what the samples lay between.
//!
//! It is no data: nothing here is an item or a sample, no read of a track gives it, and a read of these ticks still answers the
//! hole. So it has a type of its own, which no decoder, statistic or export takes.
//!
//! An answer is a bounded number of spans however long the overview is. Coarse nodes, [COARSE_NODES] to one, are kept of each
//! value read; the finer ones are read where a lane is zoomed in. One call reads at most [READ_BYTES_MAX] and says when more is to
//! come, so a frame never waits for an hour's overview.

use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::Arc;

use eventfull_core::{
    HeadRef, OVERVIEW_VALUE_BYTES_MAX, OverviewHeldOwned, OverviewNodesOwned, OverviewPartOwned, OverviewRange, RunId, TrackId,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use shrink_wrap::prelude::*;

use crate::error::StoreError;
use crate::project::ProjectInner;
use crate::project::blob_parts::ValueReader;
use crate::project::overview_make::held_bytes;
use crate::store::{Inner, Store};

/// Nodes that one coarse node is made of.
const COARSE_NODES: usize = 16;
/// Bytes of values one call reads.
const READ_BYTES_MAX: u64 = 4 << 20;
/// Bytes of fine nodes kept, all tracks together, and the most one answer reads them for.
const FINE_KEPT_BYTES_MAX: usize = 16 << 20;
const FINE_BYTES_MAX: u64 = 8 << 20;
/// Bytes of coarse nodes kept: those of 2 GiB of overviews.
const COARSE_KEPT_BYTES_MAX: usize = 128 << 20;
/// Values found unreadable that are not read again.
const LOST_MAX: usize = 1024;

/// Ticks of an overview and how many items or samples there were in them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverviewSpan {
    /// On the track's clock.
    pub span: TickSpan,
    /// Items or samples that were there. They are gone.
    pub count: u64,
}

/// What an overview says of a stretch of ticks ([Store::overview]): spans in order, each with a range for every number of a sample.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OverviewRead {
    numbers: usize,
    spans: Vec<OverviewSpan>,
    ranges: Vec<Option<OverviewRange>>,
    /// More of it is there than was read by this call: the next one goes on. Nothing wakes the caller for it.
    pub has_more: bool,
    /// A part of it does not read, or is still on its way from another PC: its ticks have no span.
    pub lacks_some: bool,
}

impl OverviewRead {
    /// Numbers of a sample, its channels with the components of each; 0 for items, which are only counted.
    pub fn numbers(&self) -> usize {
        self.numbers
    }

    /// The spans, in order of tick, none overlapping.
    pub fn spans(&self) -> &[OverviewSpan] {
        &self.spans
    }

    /// What number `number` of the samples of span `span` lay between, in their unit; none where no sample had a value.
    pub fn range(&self, span: usize, number: usize) -> Option<OverviewRange> {
        if number >= self.numbers {
            return None;
        }
        *self.ranges.get(span * self.numbers + number)?
    }

    /// Whether it says nothing.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Take the nodes of `part` in `ticks`, those that start in one column of 2^`shift` ticks as one span.
    fn take(&mut self, nodes: &OverviewNodesOwned, part: TickSpan, ticks: TickSpan, shift: u32) {
        let from = nodes.starts.partition_point(|s| *s <= ticks.start().0).saturating_sub(1);
        for i in from..nodes.len() {
            let Some((&start, &count)) = nodes.starts.get(i).zip(nodes.counts.get(i)) else {
                return;
            };
            if start > ticks.end().0 {
                return;
            }
            let end = nodes.starts.get(i + 1).map_or(part.end().0, |e| *e).min(part.end().0);
            if count == 0 || end < ticks.start().0 {
                continue;
            }
            self.add(start, end, u64::from(count), shift, |n| nodes.range(i, n));
        }
    }

    fn add(&mut self, start: i64, end: i64, count: u64, shift: u32, range: impl Fn(usize) -> Option<OverviewRange>) {
        let numbers = self.numbers;
        if let Some(last) = self.spans.last_mut() {
            let start = start.max(last.span.end().0);
            if last.span.start().0 >> shift == start >> shift {
                let weights = (last.count as f64, count as f64);
                last.span = TickSpan::new(last.span.start(), Tick(end.max(last.span.end().0))).unwrap_or(last.span);
                last.count = last.count.saturating_add(count);
                let at = self.ranges.len() - numbers;
                for (n, mine) in self.ranges.iter_mut().skip(at).enumerate() {
                    *mine = joined(*mine, range(n), weights);
                }
                return;
            }
            if start >= end && end < last.span.end().0 {
                return;
            }
        }
        let start = self.spans.last().map_or(start, |l| start.max(l.span.end().0));
        let Some(span) = TickSpan::new(Tick(start), Tick(end.max(start))) else {
            return;
        };
        self.spans.push(OverviewSpan { span, count });
        self.ranges.extend((0..numbers).map(range));
    }
}

/// Two ranges as one, their means weighed by how many samples each has.
fn joined(a: Option<OverviewRange>, b: Option<OverviewRange>, (of_a, of_b): (f64, f64)) -> Option<OverviewRange> {
    let (Some(x), Some(y)) = (a, b) else { return a.or(b) };
    Some(OverviewRange {
        min: x.min.min(y.min),
        max: x.max.max(y.max),
        mean: (x.mean * of_a + y.mean * of_b) / (of_a + of_b),
    })
}

/// `nodes` with [COARSE_NODES] of them as one, none across a stretch that one of them says nothing of.
fn coarse(nodes: &OverviewNodesOwned) -> OverviewNodesOwned {
    let numbers = usize::from(nodes.numbers);
    let mut out = OverviewNodesOwned { numbers: nodes.numbers, ..OverviewNodesOwned::default() };
    let of = |i: usize| (0..numbers).map(|n| nodes.range(i, n)).collect::<Vec<_>>();
    let mut open: Option<(i64, u32, Vec<Option<OverviewRange>>, usize)> = None;
    for (i, (&start, &count)) in nodes.starts.iter().zip(&nodes.counts).enumerate() {
        if let Some((_, total, ranges, joins)) = open.as_mut().filter(|o| count > 0 && o.3 < COARSE_NODES) {
            let weights = (f64::from(*total), f64::from(count));
            for (n, mine) in ranges.iter_mut().enumerate() {
                *mine = joined(*mine, nodes.range(i, n), weights);
            }
            *total = total.saturating_add(count);
            *joins += 1;
            continue;
        }
        if let Some((start, count, ranges, _)) = open.take() {
            out.push(Tick(start), count, &ranges);
        }
        if count == 0 {
            out.push(Tick(start), 0, &vec![None; numbers]);
        } else {
            open = Some((start, count, of(i), 1));
        }
    }
    if let Some((start, count, ranges, _)) = open {
        out.push(Tick(start), count, &ranges);
    }
    out
}

/// Nodes kept of values, the one used last at the end, by the hash of their value.
#[derive(Debug, Default)]
struct KeptNodes {
    nodes: VecDeque<([u8; 32], Arc<OverviewNodesOwned>)>,
    bytes: usize,
}

impl KeptNodes {
    fn get(&mut self, hash: &[u8; 32]) -> Option<Arc<OverviewNodesOwned>> {
        let at = self.nodes.iter().rposition(|(h, _)| h == hash)?;
        let kept = self.nodes.remove(at)?;
        let nodes = Arc::clone(&kept.1);
        self.nodes.push_back(kept);
        Some(nodes)
    }

    fn put(&mut self, hash: [u8; 32], nodes: Arc<OverviewNodesOwned>, bytes_max: usize) {
        if self.nodes.iter().any(|(h, _)| *h == hash) {
            return;
        }
        self.bytes += nodes.bytes();
        self.nodes.push_back((hash, nodes));
        while self.bytes > bytes_max && self.nodes.len() > 1 {
            let Some((_, gone)) = self.nodes.pop_front() else { return };
            self.bytes -= gone.bytes();
        }
    }
}

/// The overviews a store read, kept for the next frames.
#[derive(Debug, Default)]
pub(crate) struct OverviewsKept {
    fine: KeptNodes,
    coarse: KeptNodes,
    /// Values that do not read
    lost: VecDeque<[u8; 32]>,
}

/// One answer being read.
struct Reading<'s> {
    store: &'s Inner,
    left: u64,
    has_more: bool,
    lacks_some: bool,
}

impl Reading<'_> {
    /// The nodes of value `at`, all of them or the coarse ones.
    fn nodes(&mut self, at: HeadRef, is_fine: bool) -> Option<Arc<OverviewNodesOwned>> {
        {
            let mut kept = self.store.overviews_kept();
            let of = if is_fine { &mut kept.fine } else { &mut kept.coarse };
            if let Some(nodes) = of.get(&at.hash) {
                return Some(nodes);
            }
            if kept.lost.contains(&at.hash) {
                self.lacks_some = true;
                return None;
            }
        }
        if self.left == 0 {
            self.has_more = true;
            return None;
        }
        self.left = self.left.saturating_sub(at.len);
        match self.store.read_overview(at) {
            Ok(fine) => {
                let coarse = Arc::new(coarse(&fine));
                let fine = Arc::new(fine);
                let mut kept = self.store.overviews_kept();
                kept.coarse.put(at.hash, Arc::clone(&coarse), COARSE_KEPT_BYTES_MAX);
                if is_fine {
                    kept.fine.put(at.hash, Arc::clone(&fine), FINE_KEPT_BYTES_MAX);
                }
                Some(if is_fine { fine } else { coarse })
            }
            Err(e) => {
                self.lacks_some = true;
                if !e.is_away() {
                    let mut kept = self.store.overviews_kept();
                    kept.lost.push_back(at.hash);
                    if kept.lost.len() > LOST_MAX {
                        kept.lost.pop_front();
                    }
                }
                None
            }
        }
    }
}

impl ProjectInner {
    /// The nodes of value `at` of an overview, as its entry names it: its length, hash and shape checked.
    pub(crate) fn overview_nodes(&self, at: HeadRef) -> Result<OverviewNodesOwned, StoreError> {
        let changed = || StoreError::Read(Box::new(crate::head::HeadError::Changed));
        if at.len > 2 * OVERVIEW_VALUE_BYTES_MAX as u64 {
            return Err(StoreError::Read(Box::new(crate::head::HeadError::AboveMax)));
        }
        let mut bytes = Vec::new();
        ValueReader::of_head(self.pieces()?, at).read_all(|part| bytes.extend_from_slice(part))?;
        let nodes = OverviewNodesOwned::from_ww_bytes_owned(&bytes).map_err(StoreError::Encode)?;
        if nodes.is_empty() || !nodes.is_whole() {
            Err(changed())
        } else {
            Ok(nodes)
        }
    }
}

impl Inner {
    fn overviews_kept(&self) -> std::sync::MutexGuard<'_, OverviewsKept> {
        self.overviews.held("no panic holds the overviews kept")
    }

    /// Value `at`, from this project or one it rests on or references: a value is known by its hash.
    fn read_overview(&self, at: HeadRef) -> Result<OverviewNodesOwned, StoreError> {
        let own = self.project.inner().overview_nodes(at);
        let Err(mut e) = own else { return own };
        for store in self.references.stores().values() {
            if e.is_away() {
                break;
            }
            match store.inner.project.inner().overview_nodes(at) {
                Ok(nodes) => return Ok(nodes),
                // it may be there once its bytes came
                Err(other) if other.is_away() => e = other,
                Err(_) => {}
            }
        }
        Err(e)
    }

    /// What `f` makes of the state of run `run`, as the first of this project and those it references says it that knows of an
    /// overview of `track`.
    fn with_overview<R>(&self, (run, track): (RunId, TrackId), f: impl Fn(&eventfull_core::KeepState) -> R) -> Option<R> {
        let has = |r: &eventfull_core::RunState| r.keep.overviews.get(&track).is_some_and(|p| !p.is_empty()).then(|| f(&r.keep));
        if let Some(own) = self.with_run_state(run, has) {
            return own;
        }
        self.references.stores().values().find_map(|s| s.inner.with_run_state(run, has).flatten())
    }
}

impl Store {
    /// What the overview left of track `track` of run `run` says of `ticks`, on the track's clock, in about `columns` spans: what
    /// its keep rules let go of was this. Empty for a track whose rule keeps none ([KeepRule::overview](eventfull_core::KeepRule::overview)).
    ///
    /// Never data: a read of these ticks answers the hole ([Store::dropped_by_rules]), and a caller says that they are gone.
    /// Where [OverviewRead::has_more] is set, ask again for the rest.
    pub fn overview(&self, key: (RunId, TrackId), ticks: TickSpan, columns: NonZeroU32) -> OverviewRead {
        if let Some(store) = self.inner.unsaved_store(key.0) {
            return store.overview(key, ticks, columns);
        }
        let parts = self.inner.with_overview(key, |keep| {
            let all = keep.overviews.get(&key.1).into_iter().flat_map(|parts| parts.values());
            all.filter(|p| p.span.overlaps(ticks)).cloned().collect::<Vec<_>>()
        });
        let mut parts: Vec<OverviewPartOwned> = parts.unwrap_or_default();
        parts.sort_by_key(|p| (p.span.start(), p.span.end()));
        let shift = (ticks.end().0.abs_diff(ticks.start().0) / u64::from(columns.get())).max(1).ilog2();
        // values in part outside the ticks are read whole
        let bytes: u64 = parts.iter().map(|p| if let OverviewHeldOwned::Value(at) = &p.held { at.len } else { 0 }).sum();
        let is_fine = bytes <= FINE_BYTES_MAX;
        let mut reading = Reading {
            store: &self.inner,
            left: READ_BYTES_MAX,
            has_more: false,
            lacks_some: false,
        };
        let mut out = OverviewRead::default();
        for p in &parts {
            let value;
            let nodes = match &p.held {
                OverviewHeldOwned::Here(nodes) => nodes,
                OverviewHeldOwned::Value(at) => {
                    let Some(read) = reading.nodes(*at, is_fine) else { continue };
                    value = read;
                    &*value
                }
                OverviewHeldOwned::Unknown(_) => {
                    reading.lacks_some = true;
                    continue;
                }
            };
            if out.spans.is_empty() {
                out.numbers = usize::from(nodes.numbers);
            }
            if out.numbers == usize::from(nodes.numbers) {
                out.take(nodes, p.span, ticks, shift);
            }
        }
        (out.has_more, out.lacks_some) = (reading.has_more, reading.lacks_some);
        out
    }

    /// Whether the overview left of track `track` of run `run` says something of items `first` to `end`, `end` not among them.
    /// Reads nothing of it.
    pub fn has_overview(&self, (run, track): (RunId, TrackId), (first, end): (u64, u64)) -> bool {
        if let Some(store) = self.inner.unsaved_store(run) {
            return store.has_overview((run, track), (first, end));
        }
        let has = |keep: &eventfull_core::KeepState| {
            let parts = keep.overviews.get(&track)?;
            parts.range(..end).next_back().map(|(_, part)| part.end > first)
        };
        self.inner.with_overview((run, track), has).flatten().unwrap_or(false)
    }

    /// The bytes that the overview of what went of track `track` of run `run` takes; 0 without one.
    pub fn overview_bytes(&self, (run, track): (RunId, TrackId)) -> Bytes<u64> {
        if let Some(store) = self.inner.unsaved_store(run) {
            return store.overview_bytes((run, track));
        }
        Bytes::new(self.inner.with_overview((run, track), |keep| held_bytes(keep, track)).unwrap_or(0))
    }
}
