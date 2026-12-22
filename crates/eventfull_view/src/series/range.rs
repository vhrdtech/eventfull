//! How a series track's value axes follow its data: settings per lane. By a [RangeRule] a range follows the samples the
//! track holds, or is given, so panning and zooming never change an axis; by an [AutoRange] it follows the samples the
//! window shows (TL-308).

use std::hash::{Hash, Hasher};
use std::ops::Range;

use eventfull_store::{ChainReader, LayerStretch, PieceSources, SeriesMerge, StoreError, SummaryRead};
use shrink_wrap::prelude::*;
use ww_tape::{Element, SeriesStretch};

use super::{Extents, Round, SeriesChains, SeriesLaneError, SeriesTrack, ValueAxis, ValueRange, ValueScale, read, stretch_extent};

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
    /// no sample is taken. Returns whether an axis widened.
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
        // no sample taken yet: the axes stand in until the first samples fit them, as an open on them would
        let unfit = self.extents.whole().is_none();
        let mut stand_in = Extents::default();
        let mut widened = false;
        let mut ends = self.seen.clone();
        for k in 0..self.taken.len() {
            let Some(ls) = self.taken.get(k).copied() else { continue };
            let seen = self.seen.get(ls.source).copied().unwrap_or(0);
            if ls.stretch.end_item.get() <= seen {
                continue;
            }
            if let Some(e) = ends.get_mut(ls.source) {
                *e = (*e).max(ls.stretch.end_item.get());
            }
            let chain = super::chain_of(chains, ls.source)?;
            let st = &ls.stretch;
            let part = st.first_item.get().max(seen)..st.end_item.get();
            let levels = self.levels.get(ls.source).map_or(&[][..], Vec::as_slice);
            // without summaries (open frames, nothing sealed) the samples are read one by one: at most a chunk's
            let top = levels.len().saturating_sub(1);
            // bits keep no summaries and always lie in 0 to 1: no read
            let (lo, hi) = if self.element == Element::Bool {
                self.value_extents.resize(self.channels, (0.0, 1.0));
                (0.0, 1.0)
            } else {
                let per_value = (&mut self.value_extents, self.channels);
                stretch_extent(chain, (self.track, self.element), st, part.clone(), (levels, top), per_value)?
            };
            if lo > hi {
                let (a, b) = super::element_extent(self.element, st.grid.scale.to_f64());
                stand_in.add(st.grid.scale, a, b);
                continue;
            }
            self.extents.add(st.grid.scale, lo, hi);
            if open || unfit || matches!(self.rule, RangeRule::Fixed | RangeRule::Bounds(_)) {
                continue;
            }
            for scale in [ValueScale::Linear, ValueScale::Log] {
                let from = *self.axis_ref(scale);
                let (fit_lo, fit_hi) = from.fit_bounds();
                if lo >= fit_lo && hi <= fit_hi {
                    continue;
                }
                let to = self.extents.axis(scale);
                let levels = self.levels_of(ls.source);
                let top = levels.len().checked_sub(1);
                let index = first_beyond(chain, self, (st, part.clone()), (levels, top), from.fit_bounds())?.unwrap_or(part.start);
                self.widened.push(Widening { source: ls.source, index, from, to });
                *self.axis_mut(scale) = to;
                widened = true;
            }
        }
        self.seen = ends;
        let fit = if self.extents.whole().is_some() { &self.extents } else { &stand_in };
        // given bounds are the axes since the track was opened, whatever the samples
        let given = matches!(self.rule, RangeRule::Bounds(_));
        if !given && (open || (unfit && fit.whole().is_some()) || (self.rule == RangeRule::Widen && !unfit)) {
            self.axes = [fit.axis(ValueScale::Linear), fit.axis(ValueScale::Log)];
        }
        Ok(widened)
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

/// The first sample of `part` of stretch `s` outside `(lo, hi)` on any channel, finite samples only: nodes from level
/// `levels[at]` down, each past the range read from the level below, and samples under level 0.
fn first_beyond<P: PieceSources>(
    chain: &ChainReader<P>,
    track: &SeriesTrack,
    (s, part): (&SeriesStretch, Range<u64>),
    (levels, at): (&[(u8, u64)], Option<usize>),
    (lo, hi): (f64, f64),
) -> Result<Option<u64>, StoreError> {
    let beyond = |v: f64| v.is_finite() && (v < lo || v > hi);
    let mut pieces = read::Pieces::default();
    pieces.reset(track.parts, f64::INFINITY);
    match at {
        Some(i) => {
            let stretch = s.first_item.get()..s.end_item.get();
            read::pieces(chain, track.track, (levels, i), part, &stretch, (&mut pieces, &mut SummaryRead::default()))?;
        }
        None => pieces.raw_range(part),
    }
    pieces.sort();
    let mut raw = read::RawBufs::default();
    for p in pieces.in_order() {
        match p {
            // [read::pieces] gives no store column: only [read::column_pieces] does
            read::Piece::Column(..) => {}
            read::Piece::Node(n, stats) => {
                if stats.iter().any(|(a, b, _)| beyond(*a) || beyond(*b)) {
                    let below = n.level.checked_sub(1).and_then(|l| levels.iter().position(|(m, _)| *m == l));
                    if let Some(i) = first_beyond(chain, track, (s, n.first..n.first + n.items), (levels, below), (lo, hi))? {
                        return Ok(Some(i));
                    }
                }
            }
            read::Piece::Raw(r) => {
                let k = s.grid.scale.to_f64();
                let channels = track.channels.max(1);
                let mut found = None;
                read::visit_raw(chain, (track.track, track.element), r, &mut raw, &mut |first, values| {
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
