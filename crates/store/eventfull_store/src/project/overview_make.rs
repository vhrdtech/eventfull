//! The overview of what a keep rule lets go of, made before its bytes go (CORE-277): a few numbers for each stretch of a
//! series, a count for each stretch of events.
//!
//! - A piece is read by itself, and of a series its summaries alone where they say enough.
//! - The nodes go into the [Dropped](eventfull_core::Dropped) entry while they are few. Past
//!   [OVERVIEW_HERE_BYTES_MAX](eventfull_core::OVERVIEW_HERE_BYTES_MAX) they become a value in the project file, written before the
//!   entry and on the disk with it. So nothing is kept beside the project's state, and a kill leaves either the data or its overview.
//! - A node stands for 1/[NODES_OF_WINDOW] of the window's age or 1/[NODES_OF_WINDOW_BYTES] of its bytes, whichever is less, and
//!   never for more than [NODE_SAMPLES_MAX] samples while the overview is below its share ([share_of]). Each half of the share
//!   more doubles that, so an overview grows by the logarithm of what was recorded.
//! - What cannot be read has no overview, and goes all the same: an overview never holds data back.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{
    DroppedSpan, HeadRef, KeepRule, KeepState, OVERVIEW_HERE_BYTES_MAX, OVERVIEW_PARTS_MAX, OVERVIEW_VALUE_BYTES_MAX, OverviewChangeOwned,
    OverviewHeldOwned, OverviewNodesOwned, OverviewPartOwned, OverviewRange, TrackId,
};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;
use ww_tape::samples::Scalar;
use ww_tape::{ItemNum, TrackKindOwned};
use ww_tape_mux::TapeMux;

use super::ProjectInner;
use super::own_chains::OwnKey;
use crate::describe::TrackOwner;
use crate::error::StoreError;
use crate::live::PieceHome;
use crate::read::{ChainReader, NodeView, NumberBufs, ReadMode};
use crate::sink::RunTapes;
use crate::sources::{ChainPlace, MemoryChain, OPEN_FILES_MAX, OpenFiles, PieceFiles, ProjectPieces};
use crate::track_folder::TrackFolder;

/// Samples a node stands for at most while its track's overview is below its share.
pub(crate) const NODE_SAMPLES_MAX: u64 = 1 << 18;
/// Samples a node stands for at least, where its piece holds as many that follow each other.
const NODE_SAMPLES_MIN: u64 = 64;
/// The same of items, which a node only counts.
const NODE_ITEMS_MAX: u64 = 1 << 12;
const NODE_ITEMS_MIN: u64 = 8;
/// Nodes in the age of a window, so that a lane over a hundred windows still has some for each few points.
const NODES_OF_WINDOW: u128 = 64;
/// Nodes in the bytes of a window.
const NODES_OF_WINDOW_BYTES: u128 = 512;
/// The share of an overview, of its window's bytes.
const SHARE_OF_WINDOW: u64 = 32;
const SHARE_BYTES_MIN: u64 = 64 << 10;
const SHARE_BYTES_MAX: u64 = 64 << 20;
/// Parts in entries that are joined into one.
const PARTS_HERE_MAX: usize = 8;
/// A value below this is small. Small ones are joined once they are [SMALL_VALUES_MAX], or [SMALL_BYTES_MAX] together: so a node is in
/// two values at most, and an overview has few parts.
const SMALL_VALUE_BYTES: u64 = 64 << 10;
const SMALL_VALUES_MAX: usize = 16;
const SMALL_BYTES_MAX: u64 = 128 << 10;

/// A piece that is to go, as its overview is made of.
pub(super) struct ToGo {
    pub seq: u64,
    pub home: PieceHome,
    pub gone: DroppedSpan,
    /// The rule it goes by
    pub rule: KeepRule,
    /// The age of that rule's window, in the track's ticks
    pub age: Option<i64>,
    /// Its items come in any order of tick
    pub is_late: bool,
}

/// What the samples or items that follow each other from `start` up to `end` say; none of them for a count of 0.
#[derive(Debug, Clone, PartialEq)]
struct Node {
    first: u64,
    /// Past its last item
    past: u64,
    start: i64,
    end: i64,
    count: u64,
    ranges: Vec<Sums>,
}

/// One number of a node's samples.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sums {
    min: f64,
    max: f64,
    sum: f64,
}

impl Sums {
    const NONE: Self = Self { min: f64::NAN, max: f64::NAN, sum: 0.0 };

    fn of(v: f64) -> Self {
        Self { min: v, max: v, sum: if v.is_nan() { 0.0 } else { v } }
    }

    /// `f64::min` and `max` leave NaN out.
    fn join(&mut self, other: Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
        self.sum += other.sum;
    }

    fn range(self, count: u64) -> Option<OverviewRange> {
        #[expect(clippy::cast_precision_loss, reason = "a mean is only drawn")]
        let mean = self.sum / count as f64;
        (self.min <= self.max).then_some(OverviewRange { min: self.min, max: self.max, mean })
    }
}

impl Node {
    /// Take `next`, which follows it.
    fn join(&mut self, next: &Self) {
        (self.past, self.end) = (next.past, next.end);
        self.count += next.count;
        for (mine, theirs) in self.ranges.iter_mut().zip(&next.ranges) {
            mine.join(*theirs);
        }
    }
}

/// The nodes of a piece that is to go, and how many numbers each has.
#[derive(Debug, Default)]
pub(super) struct MadeOf {
    numbers: u16,
    /// Items or samples a node stands for at most
    size: u64,
    nodes: Vec<Node>,
}

/// Bytes an overview under `rule` takes before its nodes get coarser.
pub(crate) fn share_of(rule: &KeepRule) -> u64 {
    let of_window = |b: exact_units::Bytes<u64>| (b.get() / SHARE_OF_WINDOW).clamp(SHARE_BYTES_MIN, SHARE_BYTES_MAX);
    rule.window.bytes.map_or(SHARE_BYTES_MAX, of_window)
}

/// How often the nodes doubled of an overview that holds `held` bytes of its `share`.
fn doublings(held: u64, share: u64) -> u32 {
    let over = held.checked_sub(share).map_or(0, |over| 1 + over / (share / 2).max(1));
    u32::try_from(over).unwrap_or(u32::MAX).min(32)
}

/// Bytes the overview of track `track` takes.
pub(crate) fn held_bytes(keep: &KeepState, track: TrackId) -> u64 {
    let parts = keep.overviews.get(&track).into_iter().flat_map(|parts| parts.values());
    parts.map(part_bytes).sum()
}

fn part_bytes(part: &OverviewPartOwned) -> u64 {
    match &part.held {
        OverviewHeldOwned::Here(nodes) => nodes.bytes() as u64,
        OverviewHeldOwned::Value(at) => at.len,
        OverviewHeldOwned::Unknown(_) => 0,
    }
}

impl ToGo {
    /// The items a node stands for, a power of two, `least` to `most` of them before `doublings`.
    fn node_items(&self, (least, most): (u64, u64), doublings: u32) -> u64 {
        let items = u128::from(self.gone.end - self.gone.first);
        let ticks = u128::from(self.gone.span.end().0.abs_diff(self.gone.span.start().0)).max(1);
        let window = &self.rule.window;
        let by_age = self.age.and_then(|age| u128::try_from(age).ok()).map(|age| items * age / NODES_OF_WINDOW / ticks);
        let bytes = u128::from(self.gone.bytes.get()).max(1);
        let by_bytes = window.bytes.map(|b| items * u128::from(b.get()) / NODES_OF_WINDOW_BYTES / bytes);
        let asked = by_age.into_iter().chain(by_bytes).min().map_or(most, |n| u64::try_from(n).unwrap_or(u64::MAX));
        let asked = asked.clamp(least, most);
        (1 << asked.ilog2()) << doublings.min(u64::BITS - 1 - asked.ilog2())
    }

    /// The piece opened by itself.
    fn open(&self, (run, track): OwnKey, files: &Arc<OpenFiles>) -> Result<ChainReader<ProjectPieces>, StoreError> {
        let pieces = match &self.home {
            PieceHome::Memory(home) => {
                // read once, by nobody else: verdicts of its own
                let place = ChainPlace {
                    run,
                    chain: track,
                    files: crate::verdicts::VerdictTable::new().id(),
                };
                ProjectPieces::Memory(MemoryChain::one(home.tapes.clone(), place, Arc::clone(files), self.seq)?)
            }
            PieceHome::Folder(folder) => {
                // memory first: a piece that moves meanwhile has its file by then
                if let Some(held) = TrackFolder::one(folder.dir(), folder.held(), Arc::clone(files), self.seq)? {
                    ProjectPieces::Track(held)
                } else {
                    let path = folder.path_of(self.seq)?.ok_or(StoreError::NoLongerHeld { piece: self.seq })?;
                    ProjectPieces::File(PieceFiles::new(vec![path], Arc::clone(files)))
                }
            }
            PieceHome::File(path) => ProjectPieces::File(PieceFiles::new(vec![path.clone()], Arc::clone(files))),
        };
        ChainReader::open_as(pieces, ReadMode::Prefix, TrackOwner::Of(run.to_tape()))
    }

    /// Its nodes, `doublings` times coarser than its window asks; none for a track that has no overview.
    fn make(&self, key: OwnKey, doublings: u32, files: &Arc<OpenFiles>) -> Result<Option<MadeOf>, StoreError> {
        if !self.rule.overview || self.is_late || self.gone.first >= self.gone.end {
            return Ok(None);
        }
        let chain = self.open(key, files)?;
        let track = TrackId(key.1);
        let Some(def) = chain.described().track_by_id(track) else {
            return Ok(None);
        };
        let made = match &def.kind {
            TrackKindOwned::Events(_) => {
                let size = self.node_items((NODE_ITEMS_MIN, NODE_ITEMS_MAX), doublings);
                MadeOf { numbers: 0, size, nodes: self.events(&chain, track, size)? }
            }
            TrackKindOwned::Series(s) if s.axes.is_empty() => {
                let Some(shape) = crate::series::series_shape(def) else {
                    return Ok(None);
                };
                let numbers = shape.lanes().and_then(|n| u16::try_from(n).ok());
                let fits = |n: &u16| OverviewNodesOwned::node_bytes(*n) <= OVERVIEW_HERE_BYTES_MAX;
                let Some(numbers) = numbers.filter(fits).filter(|_| shape.element.scalar() != Scalar::Bool) else {
                    return Ok(None);
                };
                let leaf = s
                    .summaries
                    .map_or(NODE_SAMPLES_MIN, |s| 1_u64.checked_shl(s.base_shift.into()).unwrap_or(NODE_SAMPLES_MAX));
                let least = leaf.clamp(NODE_SAMPLES_MIN, NODE_SAMPLES_MAX);
                let size = self.node_items((least, NODE_SAMPLES_MAX), doublings);
                let nodes = self.series(&chain, track, (size, numbers))?;
                MadeOf { numbers, size, nodes }
            }
            _ => return Ok(None),
        };
        let in_order = made.nodes.is_sorted_by(|a, b| a.start <= b.start && a.past <= b.first);
        Ok(Some(made).filter(|m| in_order && !m.nodes.is_empty()))
    }

    /// Counts of its items, `size` of them to a node.
    fn events(&self, chain: &ChainReader<ProjectPieces>, track: TrackId, size: u64) -> Result<Vec<Node>, StoreError> {
        let reads = chain.event_reads(track)?;
        let mut nodes: Vec<Node> = Vec::new();
        for items in cut(self.gone.first..self.gone.end, size) {
            let Some(summary) = reads.node_extent(items.clone())? else {
                continue;
            };
            if let Some(before) = nodes.last_mut() {
                before.end = summary.first_start;
            }
            nodes.push(Node {
                first: items.start,
                past: items.end,
                start: summary.first_start,
                end: self.gone.span.end().0,
                count: items.end - items.start,
                ranges: Vec::new(),
            });
        }
        Ok(nodes)
    }

    /// What its samples lay between, `size` of them to a node.
    fn series(&self, chain: &ChainReader<ProjectPieces>, track: TrackId, (size, numbers): (u64, u16)) -> Result<Vec<Node>, StoreError> {
        let (timeline, _) = chain.series_timeline(track)?;
        let level = chain.series_level(track, size)?;
        let lanes = usize::from(numbers);
        let mut bufs = NumberBufs::default();
        let mut nodes = Vec::new();
        for s in timeline.stretches() {
            let items = s.first_item.get().max(self.gone.first)..s.end_item.get().min(self.gone.end);
            if items.is_empty() {
                continue;
            }
            let mut sums =
                vec![(0_u64, vec![Sums::NONE; lanes]); usize::try_from(items.end.div_ceil(size) - items.start / size).unwrap_or(0)];
            let mut add = |first: u64, count: u64, of: &mut dyn FnMut(usize) -> Sums| {
                let at = first.clamp(items.start, items.end - 1) / size - items.start / size;
                let Some((n, sums)) = usize::try_from(at).ok().and_then(|at| sums.get_mut(at)) else {
                    return;
                };
                *n += count;
                sums.iter_mut().enumerate().for_each(|(i, s)| s.join(of(i)));
            };
            let uncovered = match level {
                Some(level) => {
                    let of_node = |n: &NodeView<'_>| {
                        let k = n.scale.to_f64();
                        let components = if n.channels.is_empty() {
                            1
                        } else {
                            (lanes / n.channels.len()).max(1)
                        };
                        add(n.first_item, n.items, &mut |i| {
                            let Some(c) = n.channels.get(i / components) else {
                                return Sums::NONE;
                            };
                            let part = i % components;
                            let of = |v: &[_; 2]| v.get(part).map_or(f64::NAN, |v: &ww_tape_summary::Value| v.as_f64() * k);
                            Sums {
                                min: of(&c.min),
                                max: of(&c.max),
                                sum: c.sum.get(part).map_or(0.0, |s| s * k),
                            }
                        });
                    };
                    chain.series_reads(track)?.visit(level, items.clone(), of_node)?.uncovered
                }
                None => vec![items.clone()],
            };
            let k = s.grid.scale.to_f64();
            for range in uncovered {
                chain.visit_numbers(track, range, &mut bufs, &mut |first, values| {
                    for (i, sample) in values.chunks_exact(lanes.max(1)).enumerate() {
                        add(first + i as u64, 1, &mut |c| sample.get(c).map_or(Sums::NONE, |v| Sums::of(v * k)));
                    }
                })?;
            }
            let tick = |item: u64| s.grid.tick(timeline.period(), ItemNum::new(item));
            let period = timeline.period();
            let step = i64::try_from(period.num.div_ceil(period.den.max(1))).unwrap_or(i64::MAX);
            for (held, (count, ranges)) in cut(items.clone(), size).zip(sums) {
                let (Some(start), Some(last)) = (tick(held.start), tick(held.end - 1)) else {
                    continue;
                };
                if count == 0 {
                    continue;
                }
                nodes.push(Node {
                    first: held.start,
                    past: held.end,
                    start,
                    end: last.saturating_add(step),
                    count: held.end - held.start,
                    ranges,
                });
            }
        }
        Ok(nodes)
    }
}

/// `items` cut at the multiples of `size`.
fn cut(items: Range<u64>, size: u64) -> impl Iterator<Item = Range<u64>> {
    let end = items.end;
    let next = move |at: u64| (at / size).saturating_add(1).saturating_mul(size).min(end);
    let first = (items.start < end).then(|| items.start..next(items.start));
    std::iter::successors(first, move |r| (r.end < end).then(|| r.end..next(r.end)))
}

/// The nodes of a batch's pieces as one list: those of one cut that lie in two pieces joined.
fn joined(made: Vec<MadeOf>) -> Option<(u16, Vec<Node>)> {
    let numbers = made.first()?.numbers;
    let mut nodes: Vec<Node> = Vec::new();
    for m in made.into_iter().filter(|m| m.numbers == numbers) {
        for n in m.nodes {
            match nodes.last_mut() {
                Some(last) if last.past == n.first && n.start <= last.end && last.first / m.size == n.first / m.size => last.join(&n),
                _ => nodes.push(n),
            }
        }
    }
    (!nodes.is_empty()).then_some((numbers, nodes))
}

/// Nodes of parts, each from its start to its end, those that stand for nothing left out.
struct Stretch {
    start: i64,
    end: i64,
    count: u32,
    ranges: Vec<Option<OverviewRange>>,
}

/// The stretches of `part`, whose nodes are `nodes`.
fn stretches(nodes: &OverviewNodesOwned, span: TickSpan) -> impl Iterator<Item = Stretch> {
    let ends = nodes.starts.iter().skip(1).copied().chain([span.end().0]);
    let all = nodes.starts.iter().zip(&nodes.counts).zip(ends).enumerate();
    all.filter(|(_, ((_, count), _))| **count > 0).map(|(i, ((start, count), end))| Stretch {
        start: *start,
        end,
        count: *count,
        ranges: (0..usize::from(nodes.numbers)).map(|n| nodes.range(i, n)).collect(),
    })
}

/// `stretches` as the nodes of one part, with one that stands for nothing wherever the next does not follow; the ticks they
/// lie in.
fn laid_out(numbers: u16, mut stretches: Vec<Stretch>) -> Option<(OverviewNodesOwned, TickSpan)> {
    stretches.sort_by_key(|s| s.start);
    let first = stretches.first()?.start;
    let mut nodes = OverviewNodesOwned { numbers, ..OverviewNodesOwned::default() };
    let nothing = vec![None; usize::from(numbers)];
    let mut end = first;
    for s in stretches {
        if s.start > end {
            nodes.push(Tick(end), 0, &nothing);
        }
        nodes.push(Tick(s.start), s.count, &s.ranges);
        end = s.end.max(s.start);
    }
    Some((nodes, TickSpan::new(Tick(first), Tick(end))?))
}

/// What is to be written of the overview of the pieces an entry names: the nodes of each part, with the parts they replace.
pub(super) struct Parts {
    parts: Vec<(Range<u64>, TickSpan, OverviewNodesOwned)>,
    replaced: Vec<u64>,
}

/// Small values to be joined, as read: each part with its nodes, none where they do not read.
#[derive(Default)]
pub(super) struct Small(Vec<(OverviewPartOwned, Option<OverviewNodesOwned>)>);

/// The small values of track `track` in `keep`, once they are to be joined.
fn small_values(keep: &KeepState, track: TrackId) -> Vec<(OverviewPartOwned, HeadRef)> {
    let all = keep.overviews.get(&track).into_iter().flat_map(|parts| parts.values());
    let small = all.filter_map(|p| match &p.held {
        OverviewHeldOwned::Value(at) if at.len < SMALL_VALUE_BYTES => Some((p, *at)),
        _ => None,
    });
    let small: Vec<_> = small.take(SMALL_VALUES_MAX).collect();
    let bytes: u64 = small.iter().map(|(_, at)| at.len).sum();
    if small.len() < SMALL_VALUES_MAX && bytes < SMALL_BYTES_MAX {
        return Vec::new();
    }
    small.into_iter().map(|(p, at)| (p.clone(), at)).collect()
}

/// The overview of `made`, joined with the small parts that `keep` has of track `track`, and with the values `values`.
fn parts_of(made: Vec<MadeOf>, keep: Option<&KeepState>, track: TrackId, values: Small) -> Option<Parts> {
    let (numbers, nodes) = joined(made)?;
    // one that stands for nothing may come before each
    let node = 2 * OverviewNodesOwned::node_bytes(numbers);
    let bytes = nodes.len() * node;
    let all = keep.and_then(|k| k.overviews.get(&track));
    let small = all.into_iter().flat_map(|parts| parts.values()).filter_map(|p| match &p.held {
        OverviewHeldOwned::Here(n) if n.numbers == numbers => Some((p, n)),
        _ => None,
    });
    let mut small: Vec<_> = small.take(OVERVIEW_PARTS_MAX - SMALL_VALUES_MAX).collect();
    // another batch may have joined them meanwhile
    let is_there = |p: &OverviewPartOwned| all.and_then(|parts| parts.get(&p.first)).is_some_and(|now| now == p);
    let values: Vec<_> = values.0.into_iter().filter(|(p, _)| is_there(p)).collect();
    let of_values = values.iter().filter_map(|(p, n)| Some((p, n.as_ref().filter(|n| n.numbers == numbers)?)));
    small.extend(of_values);
    let together = bytes + small.iter().map(|(_, n)| n.bytes()).sum::<usize>();
    // a value is written once: small parts are gathered for it, and now and then among themselves
    let gathers = together > OVERVIEW_HERE_BYTES_MAX || small.len() >= PARTS_HERE_MAX;
    let small = if gathers && together <= OVERVIEW_VALUE_BYTES_MAX {
        small
    } else {
        Vec::new()
    };
    // a value that does not read says nothing more: it goes with those joined
    let unread = values.iter().filter(|(_, n)| !small.is_empty() && n.as_ref().is_none_or(|n| n.numbers != numbers));
    let replaced: Vec<u64> = small.iter().map(|(p, _)| p.first).chain(unread.map(|(p, _)| p.first)).collect();
    let of = |n: &Node| Stretch {
        start: n.start,
        end: n.end,
        count: u32::try_from(n.count).unwrap_or(u32::MAX),
        ranges: n.ranges.iter().map(|r| r.range(n.count)).collect(),
    };
    let mut parts = Vec::new();
    for (i, chunk) in nodes.chunks((OVERVIEW_VALUE_BYTES_MAX / node).max(1)).enumerate() {
        let (first, last) = chunk.first().zip(chunk.last())?;
        let (mut items, mut all) = (first.first..last.past, chunk.iter().map(of).collect::<Vec<_>>());
        if i == 0 {
            for (p, n) in &small {
                items = items.start.min(p.first)..items.end.max(p.end);
                all.extend(stretches(n, p.span));
            }
        }
        let (nodes, span) = laid_out(numbers, all)?;
        parts.push((items, span, nodes));
    }
    (parts.len() <= OVERVIEW_PARTS_MAX).then_some(Parts { parts, replaced })
}

impl ProjectInner {
    /// The overviews of the pieces `to_go` of the track `key`, each by its piece's seq; none of one that has none or does not
    /// read.
    pub(super) fn make_overviews(&self, key: OwnKey, to_go: &[ToGo]) -> std::collections::BTreeMap<u64, Option<MadeOf>> {
        let wanted = to_go.iter().any(|p| p.rule.overview && !p.is_late);
        let held = if wanted {
            self.with_run(key.0, |r| held_bytes(&r.keep, TrackId(key.1))).unwrap_or(0)
        } else {
            0
        };
        let files = OpenFiles::marking(Arc::clone(self.through()), OPEN_FILES_MAX, crate::marks::Marks::default());
        let make = |p: &ToGo| {
            // one that fails has no overview, and its data goes all the same
            let made = p.make(key, doublings(held, share_of(&p.rule)), &files).ok().flatten();
            (p.seq, made)
        };
        to_go.iter().map(make).collect()
    }

    /// The small values of the overview of the track `key`, read once they are to be joined.
    ///
    /// Those written in this open are still in memory: a value read from a file being written costs a walk over its newest blocks,
    /// which are more the longer the run.
    pub(super) fn small_values(&self, key: OwnKey) -> Small {
        let of = self.with_run(key.0, |r| small_values(&r.keep, TrackId(key.1))).unwrap_or_default();
        if of.is_empty() {
            return Small::default();
        }
        let here = self.own_chains().get(key).map(|c| c.small_values.clone()).unwrap_or_default();
        #[cfg(test)]
        if let Some(c) = self.own_chains().get_mut(key) {
            c.small_read.0 += of.len() as u64;
            c.small_read.1 += of.iter().filter(|(_, at)| !here.contains_key(at)).count() as u64;
        }
        let nodes = |at: HeadRef| here.get(&at).cloned().or_else(|| self.overview_nodes(at).ok());
        Small(of.into_iter().map(|(p, at)| (p, nodes(at))).collect())
    }

    /// Keep the small values `new` of the track `key` in memory until they are joined; those that are not among the parts `keep`
    /// any more go, and those joined now, `replaced`.
    fn keep_small(&self, key: OwnKey, new: Vec<(HeadRef, OverviewNodesOwned)>, (keep, replaced): (Option<&KeepState>, &[u64])) {
        let mut own = self.own_chains();
        let Some(c) = own.get_mut(key) else { return };
        let parts = keep.and_then(|k| k.overviews.get(&TrackId(key.1)));
        let is_there = |at: &HeadRef| {
            let mut all = parts.into_iter().flat_map(|parts| parts.values());
            all.any(|p| matches!(&p.held, OverviewHeldOwned::Value(v) if v == at) && !replaced.contains(&p.first))
        };
        c.small_values.retain(|at, _| is_there(at));
        c.small_values.extend(new);
    }

    /// Write the overview of `made` that is too long for an entry, and give what the entry is to say of it; none without one. The
    /// caller syncs the project file once its entry is in it.
    pub(super) fn write_overview(
        &self,
        mux: &TapeMux<RunTapes>,
        model: &eventfull_core::ProjectModel,
        key: OwnKey,
        (made, small): (Vec<MadeOf>, Small),
    ) -> Result<Option<OverviewChangeOwned>, StoreError> {
        let keep = model.state.runs.get(&key.0).map(|r| &r.keep);
        let Some((Parts { parts, replaced }, tracks)) = parts_of(made, keep, TrackId(key.1), small).zip(self.tracks) else {
            return Ok(None);
        };
        let mut change = OverviewChangeOwned { parts: Vec::new(), replaced };
        let mut new = Vec::new();
        for (items, span, nodes) in parts {
            let held = if nodes.bytes() <= OVERVIEW_HERE_BYTES_MAX {
                OverviewHeldOwned::Here(nodes)
            } else {
                let bytes = nodes.to_ww_bytes_owned().map_err(StoreError::Encode)?;
                let is_small = (bytes.len() as u64) < SMALL_VALUE_BYTES;
                let value = crate::head::Pending::of(mux, tracks.heads, bytes)?;
                let at: HeadRef = value.put(self.options.wall_now().0)?;
                if is_small {
                    new.push((at, nodes));
                }
                OverviewHeldOwned::Value(at)
            };
            change.parts.push(OverviewPartOwned { first: items.start, end: items.end, span, held });
        }
        if !new.is_empty() || !change.replaced.is_empty() {
            self.keep_small(key, new, (keep, &change.replaced));
        }
        Ok(Some(change))
    }
}
