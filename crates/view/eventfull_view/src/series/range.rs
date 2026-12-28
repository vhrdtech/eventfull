//! How a series track's value axes follow its data: settings per lane. By a [RangeRule] a range follows the samples the
//! track holds, or is given, so panning and zooming never change an axis; by an [AutoRange] it follows the samples the
//! window shows (TL-308).

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::{ChainReader, LayerStretch, NumberBufs, PieceSources, SeriesMerge, StoreError, SummaryRead};
use shrink_wrap::prelude::*;
use ww_tape::{Element, SeriesStretch, TrackKindOwned};

use crate::away::missed;

use super::{Extents, Round, SeriesChains, SeriesLaneError, SeriesTrack, ValueAxis, ValueRange, ValueScale, read};

/// The most bytes of raw samples one call reads for a track's value axes, counted as stored and in whole chunks, as a
/// chunk is read and decoded whole: one chunk is read however long it is.
///
/// A range comes from the summaries. Samples no summary tells of are read one by one, on the thread that draws: more than
/// this wait for the next call ([SeriesTrack::read_range_on]), and the range widens as they are read. Where an axis
/// widened is looked for among as many again.
pub const RANGE_RAW_BYTES_MAX: u64 = 2 << 20;

/// The places a call reads at of samples that wait since a track was opened: spread, so that the first range is near the
/// whole one. A place is a chunk at least, so long chunks make it fewer.
const RANGE_PLACES: u64 = 8;

/// Samples of a source whose values are not in a track's extents yet.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Unread {
    /// The stretch taken that holds them.
    of: LayerStretch,
    part: Range<u64>,
    /// They were there as the track was opened, so they fit its axes; else they widen them by [RangeRule].
    is_opening: bool,
}

/// What a read of samples that waited did.
#[derive(Debug, Clone, Copy, Default)]
struct Took {
    /// Some were there since the open: the axes fit them.
    fits: bool,
    /// An axis widened.
    widened: bool,
}

/// How a growing track's value axes follow samples past them, saved per lane ([crate::LaneDef]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum RangeRule {
    /// The range is the one around every sample so far, as a lane opened now would find it: it changes as samples
    /// past it come, and the lane marks the sample where it widened.
    #[default]
    Widen,
    /// The range stays as first found, at the open or by the first samples after it; samples past it are marked at the
    /// lane's edge.
    Fixed,
    /// The range is the bounds given, from before the first sample on, whatever the samples: those past it are marked
    /// at the lane's edge.
    #[since = "w5.22"]
    Bounds(ValueBounds),
}

/// Whether a series lane's value range follows the samples its window shows (TL-308), saved per lane
/// ([crate::LaneDef::auto_range]): anew at each pan, zoom and new sample.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum AutoRange {
    /// It does not: the range is the lane's [RangeRule]'s, whatever the window shows.
    #[default]
    Off,
    /// From the lowest value shown to the highest, rounded outward by at most a hundredth of their span.
    MinMax,
    /// The round range around the values shown ([ValueRange::around]).
    Round,
}

impl AutoRange {
    /// Its name in a menu: "fixed", "visible min and max", "visible, round values".
    pub fn name(self) -> &'static str {
        match self {
            Self::Off | Self::Unknown(_) => "fixed",
            Self::MinMax => "visible min and max",
            Self::Round => "visible, round values",
        }
    }

    /// Whether the range follows the window.
    pub fn follows(self) -> bool {
        matches!(self, Self::MinMax | Self::Round)
    }
}

impl RangeRule {
    /// The range held from `lo` to `hi`, in the track's unit; None where [ValueBounds::new] refuses them.
    pub fn bounds(lo: f64, hi: f64) -> Option<Self> {
        ValueBounds::new(lo, hi).map(Self::Bounds)
    }
}

/// The bounds a lane's value range is held at ([RangeRule::Bounds]), in the track's unit: finite, the lower under the
/// upper, their span finite too. On the wire, bounds that break this do not decode.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy), validate = ValueBounds::validate)]
pub struct ValueBounds {
    /// The lower bound.
    lo: f64,
    /// The upper bound.
    hi: f64,
}

impl ValueBounds {
    /// From `lo` to `hi`; None where either is not finite, `lo` is not under `hi`, or their span is past an `f64`.
    pub const fn new(lo: f64, hi: f64) -> Option<Self> {
        // adding zero makes −0 a zero
        let b = Self { lo: lo + 0.0, hi: hi + 0.0 };
        if b.in_order() { Some(b) } else { None }
    }

    /// Finite, the lower under the upper, their span finite.
    const fn in_order(self) -> bool {
        self.lo < self.hi && (self.hi - self.lo).is_finite()
    }

    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        if self.in_order() {
            Ok(())
        } else {
            Err(shrink_wrap::Error::SubtypeOutOfRange)
        }
    }

    /// The lower bound.
    pub fn lo(self) -> f64 {
        self.lo
    }

    /// The upper bound.
    pub fn hi(self) -> f64 {
        self.hi
    }

    /// The axis over exactly these bounds, spaced by `scale`.
    pub fn axis(self, scale: ValueScale) -> ValueAxis {
        ValueAxis::over(ValueRange { lo: Round::of(self.lo), hi: Round::of(self.hi) }, scale)
    }
}

// compared by bits, so bounds equal themselves and hash as they compare
impl PartialEq for ValueBounds {
    fn eq(&self, other: &Self) -> bool {
        self.lo.to_bits() == other.lo.to_bits() && self.hi.to_bits() == other.hi.to_bits()
    }
}

impl Eq for ValueBounds {}

impl Hash for ValueBounds {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.lo.to_bits().hash(state);
        self.hi.to_bits().hash(state);
    }
}

/// An axis widened by new samples: from `from` to `to`, at sample `index`, the first past `from`. Each axis, linear
/// and log, widens on its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Widening {
    /// The source of the sample ([eventfull_store::LayerStretch::source]).
    pub source: usize,
    /// The first sample past the axis before.
    pub index: u64,
    /// The axis before.
    pub from: ValueAxis,
    /// The axis after.
    pub to: ValueAxis,
}

impl SeriesTrack {
    /// Takes the samples written since the track was opened or last refreshed: its stretches and levels anew, and
    /// their extent; past an axis, [RangeRule] says what follows. Returns whether an axis widened.
    pub fn refresh<P: PieceSources>(&mut self, chain: &ChainReader<P>) -> Result<bool, SeriesLaneError> {
        let stretches = super::single_stretches(chain, self.track)?;
        self.take(chain, stretches, false)
    }

    /// [Self::refresh] of a track opened over layers ([SeriesTrack::open_merged]): its stretches from `merge`, each
    /// source's new samples from its chain in `chains`.
    pub fn refresh_merged<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        merge: &SeriesMerge,
    ) -> Result<bool, SeriesLaneError> {
        self.take(chains, merge.stretches.clone(), false)
    }

    /// Takes `stretches` and each source's levels from `chains`, and the extent of the samples past each source's
    /// seen ones: on `open`, or the first samples after an open on none, into the axes as they are; else by
    /// [RangeRule]; axes at given bounds stay. A stretch without a finite sample stands in its element's range while
    /// no sample is taken. At most [RANGE_RAW_BYTES_MAX] of raw samples are read, the others left to
    /// [Self::read_range_on]. Returns whether an axis widened.
    pub(super) fn take<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        stretches: Vec<LayerStretch>,
        open: bool,
    ) -> Result<bool, SeriesLaneError> {
        let sources = stretches.iter().map(|s| s.source + 1).max().unwrap_or(0).max(self.levels.len());
        self.levels.resize(sources, Vec::new());
        self.seen.resize(sources, 0);
        for (source, levels) in self.levels.iter_mut().enumerate() {
            let Some(chain) = chains.chain(source) else { continue };
            *levels = chain.series_levels(self.track)?;
            levels.sort_unstable();
        }
        self.taken = stretches;
        self.clip();
        self.clip_unread();
        // no sample taken yet: the axes stand in until the first samples fit them, as an open on them would
        let unfit = self.extents.whole().is_none();
        let is_opening = open || unfit || self.unread.iter().any(|u| u.is_opening);
        let mut stand_in = Extents::default();
        let mut widened = false;
        let mut left = self.raw_samples_max();
        let mut marks = left;
        let mut ends = self.seen.clone();
        let waiting = self.unread.len();
        for k in 0..self.taken.len() {
            let Some(ls) = self.taken.get(k).copied() else { continue };
            let seen = self.seen.get(ls.source).copied().unwrap_or(0);
            if ls.stretch.end_item.get() <= seen {
                continue;
            }
            if let Some(e) = ends.get_mut(ls.source) {
                *e = (*e).max(ls.stretch.end_item.get());
            }
            let part = ls.stretch.first_item.get().max(seen)..ls.stretch.end_item.get();
            let found = self.take_part(chains, &ls, part, (&mut left, &mut marks), is_opening);
            // what failed is taken again, so nothing of it waits twice
            let Some(more) = found.inspect_err(|_| self.unread.truncate(waiting))? else {
                let (a, b) = super::element_extent(self.element, ls.stretch.grid.scale.to_f64());
                stand_in.add(ls.stretch.grid.scale, a, b);
                continue;
            };
            widened |= more;
        }
        self.seen = ends;
        let mut took = Took { widened, ..Took::default() };
        let read = self.read_unread(chains, (left, &mut marks), &mut took);
        let fit = if self.extents.whole().is_some() { &self.extents } else { &stand_in };
        // given bounds are the axes since the track was opened, whatever the samples
        let given = matches!(self.rule, RangeRule::Bounds(_));
        if !given && (open || (is_opening && fit.whole().is_some()) || (self.rule == RangeRule::Widen && !is_opening)) {
            self.axes = [fit.axis(ValueScale::Linear), fit.axis(ValueScale::Log)];
        }
        match read {
            // they wait on, and the lane is drawn meanwhile: [Self::read_range_on] says what they wait for
            Err(SeriesLaneError::Store(e)) if missed(&e).is_some() => {}
            read => read?,
        }
        Ok(took.widened)
    }

    /// Takes samples `part` of `ls` into the extents as [Self::take] says. Whether an axis widened; None where no value was
    /// found.
    fn take_part<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        ls: &LayerStretch,
        part: Range<u64>,
        (left, marks): (&mut u64, &mut u64),
        is_opening: bool,
    ) -> Result<Option<bool>, SeriesLaneError> {
        // bits keep no summaries and always lie in 0 to 1: no read
        let (lo, hi) = if self.element == Element::Bool {
            self.value_extents.resize(self.channels, (0.0, 1.0));
            (0.0, 1.0)
        } else {
            self.stretch_extent(super::chain_of(chains, ls.source)?, ls, part.clone(), (left, is_opening))?
        };
        if lo > hi {
            return Ok(None);
        }
        self.fold_in(chains, ls, part, (((lo, hi), is_opening), marks)).map(Some)
    }

    /// Whether its range is of every sample taken: until then it is the one of the samples read so far, and widens as
    /// [Self::read_range_on] reads the others.
    pub fn is_range_whole(&self) -> bool {
        self.unread.is_empty()
    }

    /// Reads on through the samples its range does not know yet, at most [RANGE_RAW_BYTES_MAX] of them. Those there
    /// since the track was opened fit its axes, whichever the [RangeRule]; later ones follow the rule. Returns whether an
    /// axis widened by that rule. Does nothing once [Self::is_range_whole].
    ///
    /// # Errors
    ///
    /// The store failed a read, or its bytes are on another PC and not here yet: what was not read is read by the next
    /// call, and what was read before counts.
    pub fn read_range_on<P: PieceSources, C: SeriesChains<P> + ?Sized>(&mut self, chains: &C) -> Result<bool, SeriesLaneError> {
        let mut took = Took::default();
        let samples_max = self.raw_samples_max();
        let read = self.read_unread(chains, (samples_max, &mut { samples_max }), &mut took);
        // what was read before a failure counts
        let given = matches!(self.rule, RangeRule::Bounds(_));
        if !given && (took.fits || self.rule == RangeRule::Widen) && self.extents.whole().is_some() {
            self.axes = [self.extents.axis(ValueScale::Linear), self.extents.axis(ValueScale::Log)];
        }
        read.map(|()| took.widened)
    }

    /// The samples of [RANGE_RAW_BYTES_MAX], one at least.
    fn raw_samples_max(&self) -> u64 {
        (RANGE_RAW_BYTES_MAX / self.sample_bytes()).max(1)
    }

    /// Cuts the samples unread to the stretches taken, each part within one of them: what a source no longer shows is
    /// not read.
    fn clip_unread(&mut self) {
        if self.unread.is_empty() {
            return;
        }
        let mut taken: Vec<&LayerStretch> = self.taken.iter().collect();
        taken.sort_by_key(|s| (s.source, s.samples().start));
        let mut unread = VecDeque::new();
        for u in &self.unread {
            let from = taken.partition_point(|s| (s.source, s.samples().end) <= (u.of.source, u.part.start));
            let holding = taken.iter().skip(from).take_while(|s| s.source == u.of.source && s.samples().start < u.part.end);
            unread.extend(holding.map(|s| Unread {
                of: **s,
                part: s.samples().start.max(u.part.start)..s.samples().end.min(u.part.end),
                is_opening: u.is_opening,
            }));
        }
        self.unread = unread;
    }

    /// Reads up to `left` of the samples unread into the extents: later samples in their order; those there since the
    /// open at [RANGE_PLACES] places while a part is longer than one. `took` says what was done, also before a
    /// failure.
    ///
    /// Parts of both kinds never wait together: samples that come while the first ones wait fit the axes too.
    fn read_unread<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        (mut left, marks): (u64, &mut u64),
        took: &mut Took,
    ) -> Result<(), SeriesLaneError> {
        let place = left.div_ceil(RANGE_PLACES).max(1);
        let len = |u: &Unread| u.part.end - u.part.start;
        // parts only get shorter: once none is longer than a place, none is looked for
        let mut spread = true;
        let mut is_first = left == self.raw_samples_max();
        let mut last: Option<(usize, u64)> = None;
        while left > 0 {
            let longest = self.unread.iter().enumerate().filter(|(_, u)| spread && u.is_opening && len(u) > place);
            let longest = longest.max_by_key(|(_, u)| len(u)).map(|(at, _)| at);
            spread = longest.is_some();
            let at = longest.unwrap_or(0);
            let Some(u) = self.unread.get(at).cloned() else { break };
            // the middle of the longest part: the places halve what is not read yet
            let from = if spread { u.part.start + len(&u) / 2 } else { u.part.start };
            let want = from..from.saturating_add(if spread { place } else { left }).min(u.part.end);
            let chain = super::chain_of(chains, u.of.source)?;
            let (read, cost) = self.whole_chunks(chain, &u, want, (left, last.as_ref()))?;
            // a chunk longer than what is left is read by a call of its own
            if cost > left && !is_first {
                break;
            }
            let (lo, hi) = self.raw_extent(chain, &u.of, core::slice::from_ref(&read))?;
            if lo <= hi {
                took.widened |= self.fold_in(chains, &u.of, read.clone(), (((lo, hi), u.is_opening), &mut *marks))?;
            }
            left = left.saturating_sub(cost);
            is_first = false;
            last = Some((u.of.source, read.end));
            took.fits |= u.is_opening;
            let before = Unread { part: u.part.start..read.start, ..u.clone() };
            let after = Unread { part: read.end..u.part.end, ..u };
            self.unread.remove(at);
            if len(&before) > 0 {
                self.unread.push_back(before);
            }
            if len(&after) > 0 {
                self.unread.push_front(after);
            }
        }
        Ok(())
    }

    /// `want` of `u`'s samples grown to the chunks that hold it, within its part, and the samples of those chunks: the
    /// first chunk, and those after it that `left` holds. The chunk that holds sample `last`, the end of the read before,
    /// is held and counts nothing.
    fn whole_chunks<P: PieceSources>(
        &self,
        chain: &ChainReader<P>,
        u: &Unread,
        want: Range<u64>,
        (left, last): (u64, Option<&(usize, u64)>),
    ) -> Result<(Range<u64>, u64), SeriesLaneError> {
        let mut read = want.clone();
        let mut cost = 0;
        let mut any = false;
        for c in chain.chunks_in(self.track, want.clone())? {
            let is_held = last.is_some_and(|(source, end)| *source == u.of.source && c.first_item < *end && *end <= c.end_item());
            let len = if is_held { 0 } else { c.end_item() - c.first_item };
            if any && cost + len > left {
                read.end = c.first_item;
                return Ok((read, cost));
            }
            if !any {
                read.start = c.first_item.clamp(u.part.start, read.start);
            }
            any = true;
            cost += len;
            read.end = read.end.max(c.end_item().min(u.part.end));
        }
        // samples in no sealed chunk are held in memory
        Ok((read.clone(), if any { cost } else { read.end - read.start }))
    }

    /// The samples of the chunks that hold `parts`, in sample order, each chunk once: counted no further than past `left`.
    fn chunks_cost<P: PieceSources>(&self, chain: &ChainReader<P>, parts: &[Range<u64>], left: u64) -> Result<u64, SeriesLaneError> {
        let (mut cost, mut at) = (0, 0);
        for r in parts {
            if r.end <= at {
                continue;
            }
            at = at.max(r.start);
            for c in chain.chunks_in(self.track, at..r.end)? {
                cost += c.end_item() - c.first_item;
                at = at.max(c.end_item());
            }
            cost += r.end.saturating_sub(at);
            at = at.max(r.end);
            if cost > left {
                break;
            }
        }
        Ok(cost)
    }

    /// Takes the extent `lo` to `hi` of samples `part` of `ls` into the extents; past an axis, where they are not of the
    /// opening, [RangeRule] says what follows, the first sample past it looked for among `marks` raw ones. Whether an axis
    /// widened.
    fn fold_in<P: PieceSources, C: SeriesChains<P> + ?Sized>(
        &mut self,
        chains: &C,
        ls: &LayerStretch,
        part: Range<u64>,
        (((lo, hi), is_opening), marks): (((f64, f64), bool), &mut u64),
    ) -> Result<bool, SeriesLaneError> {
        let st = &ls.stretch;
        let mut extents = self.extents.clone();
        extents.add(st.grid.scale, lo, hi);
        let mut widened = Vec::new();
        if !is_opening && !matches!(self.rule, RangeRule::Fixed | RangeRule::Bounds(_)) {
            for scale in [ValueScale::Linear, ValueScale::Log] {
                let from = *self.axis_ref(scale);
                let (fit_lo, fit_hi) = from.fit_bounds();
                if lo >= fit_lo && hi <= fit_hi {
                    continue;
                }
                let to = extents.axis(scale);
                let levels = self.levels_of(ls.source);
                let top = levels.len().checked_sub(1);
                let chain = super::chain_of(chains, ls.source)?;
                let found = first_beyond(chain, self, (st, part.clone()), (levels, top), (from.fit_bounds(), &mut *marks))?;
                let index = found.unwrap_or(part.start);
                widened.push((scale, Widening { source: ls.source, index, from, to }));
            }
        }
        // no read fails past here: samples whose place is not found yet are folded in by the next try
        self.extents = extents;
        let any = !widened.is_empty();
        for (scale, w) in widened {
            *self.axis_mut(scale) = w.to;
            self.widened.push(w);
        }
        Ok(any)
    }

    /// The lowest and highest value on every channel of samples `part` of stretch `ls`, in the unit, finite samples only:
    /// from its nodes at the highest summary level, the level below at its ends, and its samples under level 0. Those are
    /// read where all of them are within `left`, which they are taken off, else left unread.
    fn stretch_extent<P: PieceSources>(
        &mut self,
        chain: &ChainReader<P>,
        ls: &LayerStretch,
        part: Range<u64>,
        (left, is_opening): (&mut u64, bool),
    ) -> Result<(f64, f64), SeriesLaneError> {
        let levels = if keeps_extents(chain, self.track) {
            self.levels_of(ls.source)
        } else {
            &[]
        };
        let mut pieces = read::Pieces::default();
        pieces.for_extent(self.parts);
        let top = levels.len().saturating_sub(1);
        read::pieces(chain, self.track, (levels, top), part, &ls.samples(), (&mut pieces, &mut SummaryRead::default()))?;
        pieces.sort();
        let mut found = Found::new(&mut self.value_extents, self.channels);
        for p in pieces.in_order() {
            if let read::Piece::Column(_, stats) | read::Piece::Node(_, stats) = p {
                stats.iter().enumerate().for_each(|(i, (a, b, _))| found.take(i, *a, *b));
            }
        }
        let (lo, hi) = (found.lo, found.hi);
        let raw = pieces.joined_raw();
        let cost = self.chunks_cost(chain, raw, *left)?;
        if cost > *left {
            let unread = raw.iter().map(|part| Unread { of: *ls, part: part.clone(), is_opening });
            self.unread.extend(unread);
            return Ok((lo, hi));
        }
        *left -= cost;
        let (a, b) = self.raw_extent(chain, ls, raw)?;
        Ok((lo.min(a), hi.max(b)))
    }

    /// [Self::stretch_extent] of the samples `parts` of `ls`, read one by one.
    fn raw_extent<P: PieceSources>(
        &mut self,
        chain: &ChainReader<P>,
        ls: &LayerStretch,
        parts: &[Range<u64>],
    ) -> Result<(f64, f64), SeriesLaneError> {
        let mut found = Found::new(&mut self.value_extents, self.channels);
        let mut raw = NumberBufs::default();
        let (k, stride) = (ls.stretch.grid.scale.to_f64(), self.channels.max(1));
        for r in parts {
            chain.visit_numbers(self.track, r.clone(), &mut raw, &mut |_, values| {
                for (i, v) in values.iter().enumerate().filter(|(_, v)| v.is_finite()) {
                    found.take(i % stride, v * k, v * k);
                }
            })?;
        }
        Ok((found.lo, found.hi))
    }

    /// The axes widened since the track was opened, in sample order, linear and log interleaved.
    pub fn widened(&self) -> &[Widening] {
        &self.widened
    }

    /// The rule its range follows.
    pub fn rule(&self) -> RangeRule {
        self.rule
    }
}

/// The lowest and highest value found, and those of each value of a sample.
struct Found<'a> {
    lo: f64,
    hi: f64,
    per_value: &'a mut Vec<(f64, f64)>,
}

impl<'a> Found<'a> {
    /// Nothing found yet, `per_value` widened for `stride` values a sample.
    fn new(per_value: &'a mut Vec<(f64, f64)>, stride: usize) -> Self {
        per_value.resize(stride.max(per_value.len()), (f64::INFINITY, f64::NEG_INFINITY));
        Self { lo: f64::INFINITY, hi: f64::NEG_INFINITY, per_value }
    }

    /// Takes value `i` of samples from `a` to `b`; NaN where they have none.
    fn take(&mut self, i: usize, a: f64, b: f64) {
        if a <= b {
            self.lo = self.lo.min(a);
            self.hi = self.hi.max(b);
            if let Some(e) = self.per_value.get_mut(i) {
                *e = (e.0.min(a), e.1.max(b));
            }
        }
    }
}

/// Whether the summaries of `track` in `chain` tell the lowest and highest values: a writer may leave them out.
fn keeps_extents<P: PieceSources>(chain: &ChainReader<P>, track: TrackId) -> bool {
    let def = chain.described().track_by_id(track);
    matches!(def.map(|d| &d.kind), Some(TrackKindOwned::Series(s)) if s.summaries.is_some_and(|s| s.stats.min && s.stats.max))
}

/// The first sample of `part` of stretch `s` outside `(lo, hi)` on any channel, finite samples only: nodes from level
/// `levels[at]` down, each past the range read from the level below, and samples under level 0: at most `left` of them,
/// a range of more passed over.
fn first_beyond<P: PieceSources>(
    chain: &ChainReader<P>,
    track: &SeriesTrack,
    (s, part): (&SeriesStretch, Range<u64>),
    (levels, at): (&[(u8, u64)], Option<usize>),
    ((lo, hi), left): ((f64, f64), &mut u64),
) -> Result<Option<u64>, StoreError> {
    let at = at.filter(|_| keeps_extents(chain, track.track));
    let beyond = |v: f64| v.is_finite() && (v < lo || v > hi);
    let mut pieces = read::Pieces::default();
    pieces.for_extent(track.parts);
    match at {
        Some(i) => {
            let stretch = s.first_item.get()..s.end_item.get();
            read::pieces(chain, track.track, (levels, i), part, &stretch, (&mut pieces, &mut SummaryRead::default()))?;
        }
        None => pieces.raw_range(part),
    }
    pieces.sort();
    let mut raw = NumberBufs::default();
    for p in pieces.in_order() {
        match p {
            // [read::pieces] gives no store column: only [read::column_pieces] does
            read::Piece::Column(..) => {}
            read::Piece::Node(n, stats) => {
                if stats.iter().any(|(a, b, _)| beyond(*a) || beyond(*b)) {
                    let below = n.level.checked_sub(1).and_then(|l| levels.iter().position(|(m, _)| *m == l));
                    if let Some(i) = first_beyond(chain, track, (s, n.first..n.first + n.items), (levels, below), ((lo, hi), &mut *left))? {
                        return Ok(Some(i));
                    }
                }
            }
            read::Piece::Raw(r) => {
                let Some(rest) = left.checked_sub(r.end - r.start) else { continue };
                *left = rest;
                let k = s.grid.scale.to_f64();
                let channels = track.channels.max(1);
                let mut found = None;
                chain.visit_numbers(track.track, r, &mut raw, &mut |first, values| {
                    if found.is_none()
                        && let Some(j) = values.chunks_exact(channels).position(|v| v.iter().any(|x| beyond(x * k)))
                    {
                        found = Some(first + j as u64);
                    }
                })?;
                if found.is_some() {
                    return Ok(found);
                }
            }
        }
    }
    Ok(None)
}
