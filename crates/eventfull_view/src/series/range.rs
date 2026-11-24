//! How a series track's value axes follow its data while it grows (a live track): a setting per lane. Either rule
//! hangs only on the samples the track holds, never on the window, so panning and zooming never change an axis.

use std::ops::Range;

use eventfull_store::{ChainReader, PieceSources, StoreError, SummaryRead};
use shrink_wrap::prelude::*;
use ww_tape::SeriesStretch;

use super::{SeriesLaneError, SeriesTrack, ValueAxis, ValueScale, read, stretch_extent};

/// How a growing track's value axes follow samples past them, saved per lane ([crate::LaneDef]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum RangeRule {
    /// The range widens to take them, never narrows, and the lane marks the sample where it widened.
    #[default]
    Widen,
    /// The range stays as first found; samples past it are marked at the lane's edge.
    Fixed,
}

/// An axis widened by new samples: from `from` to `to`, at sample `index`, the first past `from`. Each axis, linear
/// and log, widens on its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Widening {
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
        let (timeline, _) = chain.series_timeline(self.track)?;
        let mut levels = chain.series_levels(self.track)?;
        levels.sort_unstable();
        self.timeline = timeline;
        self.levels = levels;
        let mut widened = false;
        let stretches = self.timeline.stretches().to_vec();
        let seen = self.seen;
        for st in stretches.iter().filter(|s| s.end_item.get() > seen) {
            let part = st.first_item.get().max(self.seen)..st.end_item.get();
            let (lo, hi) = match self.levels.len().checked_sub(1) {
                Some(top) => stretch_extent(chain, (self.track, self.element), st, part.clone(), (&self.levels, top))?,
                None => continue,
            };
            if lo > hi {
                continue;
            }
            self.extents.add(st.grid.scale, lo, hi);
            if self.rule == RangeRule::Fixed {
                continue;
            }
            for scale in [ValueScale::Linear, ValueScale::Log] {
                let from = self.axis(scale);
                let (fit_lo, fit_hi) = from.fit_bounds();
                if lo >= fit_lo && hi <= fit_hi {
                    continue;
                }
                let to = from.union(self.extents.axis(scale));
                let top = self.levels.len().checked_sub(1);
                let index = first_beyond(chain, self, (st, part.clone()), top, from.fit_bounds())?.unwrap_or(part.start);
                self.widened.push(Widening { index, from, to });
                *self.axis_mut(scale) = to;
                widened = true;
            }
        }
        self.seen = self.timeline.stretches().last().map_or(self.seen, |s| s.end_item.get().max(self.seen));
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
    at: Option<usize>,
    (lo, hi): (f64, f64),
) -> Result<Option<u64>, StoreError> {
    let beyond = |v: f64| v.is_finite() && (v < lo || v > hi);
    let mut pieces = read::Pieces::default();
    pieces.reset(track.parts);
    match at {
        Some(i) => {
            let stretch = s.first_item.get()..s.end_item.get();
            read::pieces(chain, track.track, (&track.levels, i), part, &stretch, (&mut pieces, &mut SummaryRead::default()))?;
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
                    let below = n.level.checked_sub(1).and_then(|l| track.levels.iter().position(|(m, _)| *m == l));
                    if let Some(i) = first_beyond(chain, track, (s, n.first..n.first + n.items), below, (lo, hi))? {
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
