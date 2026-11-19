//! How a series track's value range follows its data while it grows (a live track): a setting per row. Either rule
//! hangs only on the samples the track holds, never on the window, so panning and zooming never change a range.

use std::ops::Range;

use eventfull_store::{ChainReader, PieceSources, StoreError};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;
use ww_tape::SeriesStretch;

use super::{SeriesRowError, SeriesTrack, ValueRange, read, stretch_extent};

/// How a growing track's value range follows samples past it, saved per row ([crate::RowDef]).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum RangeRule {
    /// The range widens to take them, never narrows, and the row marks the sample where it widened.
    #[default]
    Widen,
    /// The range stays as first found; samples past it are marked at the lane's edge.
    Fixed,
}

/// A range widened by new samples: from `from` to `to` for the samples at `scale`, at sample `index`, the first past
/// `from`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Widening {
    /// The first sample past the range before.
    pub index: u64,
    /// The scale of the samples whose range widened.
    pub scale: Magnitude,
    /// The range before.
    pub from: ValueRange,
    /// The range after.
    pub to: ValueRange,
}

impl SeriesTrack {
    /// Takes the samples written since the track was opened or last refreshed: its stretches and levels anew, and a
    /// range for each new scale; past a range, [RangeRule] says what follows. Returns whether a range widened.
    pub fn refresh<P: PieceSources>(&mut self, chain: &ChainReader<P>) -> Result<bool, SeriesRowError> {
        let (timeline, _) = chain.series_timeline(self.track)?;
        let mut levels = chain.series_levels(self.track)?;
        levels.sort_unstable();
        self.timeline = timeline;
        self.levels = levels;
        let mut widened = false;
        let stretches = self.timeline.stretches().to_vec();
        for st in stretches.iter().filter(|s| s.end_item > self.seen) {
            let part = st.first_item.max(self.seen)..st.end_item;
            let (lo, hi) = match self.levels.len().checked_sub(1) {
                Some(top) => stretch_extent(chain, (self.track, self.element), st, part.clone(), (&self.levels, top))?,
                None => continue,
            };
            if lo > hi {
                continue;
            }
            let rule = self.rule;
            let Some(at) = self.ranges.iter().position(|(m, _)| *m == st.grid.scale) else {
                self.ranges.push((st.grid.scale, ValueRange::around(lo, hi)));
                continue;
            };
            let Some(&(scale, from)) = self.ranges.get(at) else { continue };
            let (fit_lo, fit_hi) = from.fit_bounds();
            if rule == RangeRule::Fixed || (lo >= fit_lo && hi <= fit_hi) {
                continue;
            }
            let to = ValueRange::around(lo.min(from.lo.value()), hi.max(from.hi.value()));
            let top = self.levels.len().checked_sub(1);
            let index = first_beyond(chain, self, (st, part.clone()), top, &from)?.unwrap_or(part.start);
            self.widened.push(Widening { index, scale, from, to });
            if let Some(r) = self.ranges.get_mut(at) {
                r.1 = to;
            }
            widened = true;
        }
        self.seen = self.timeline.stretches().last().map_or(self.seen, |s| s.end_item.max(self.seen));
        Ok(widened)
    }

    /// The ranges widened since the track was opened, in sample order.
    pub fn widened(&self) -> &[Widening] {
        &self.widened
    }

    /// The rule its range follows.
    pub fn rule(&self) -> RangeRule {
        self.rule
    }
}

/// The first sample of `part` of stretch `s` past `range` on any channel, finite samples only: nodes from level
/// `levels[at]` down, each past the range read from the level below, and samples under level 0.
fn first_beyond<P: PieceSources>(
    chain: &ChainReader<P>,
    track: &SeriesTrack,
    (s, part): (&SeriesStretch, Range<u64>),
    at: Option<usize>,
    range: &ValueRange,
) -> Result<Option<u64>, StoreError> {
    let (lo, hi) = range.fit_bounds();
    let beyond = |v: f64| v.is_finite() && (v < lo || v > hi);
    let mut pieces = read::Pieces::default();
    match at {
        Some(i) => {
            read::pieces(chain, track.track, (&track.levels, i), part, &(s.first_item..s.end_item), &mut pieces)?;
        }
        None => pieces.raw_range(part),
    }
    for p in pieces.in_order() {
        match p {
            // [read::pieces] gives no store column: only [read::column_pieces] does
            read::Piece::Column(..) => {}
            read::Piece::Node(n) => {
                let k = n.node.scale.to_f64();
                if n.node.channels.iter().any(|c| beyond(c.min[0].as_f64() * k) || beyond(c.max[0].as_f64() * k)) {
                    let below = n.level.checked_sub(1).and_then(|l| track.levels.iter().position(|(m, _)| *m == l));
                    let r = n.first_item..n.first_item + n.items;
                    if let Some(i) = first_beyond(chain, track, (s, r), below, range)? {
                        return Ok(Some(i));
                    }
                }
            }
            read::Piece::Raw(r) => {
                let k = s.grid.scale.to_f64();
                let channels = track.channels.max(1);
                for (first, values) in read::samples(chain, track.track, track.element, r)? {
                    if let Some(j) = values.chunks_exact(channels).position(|v| v.iter().any(|x| beyond(x * k))) {
                        return Ok(Some(first + j as u64));
                    }
                }
            }
        }
    }
    Ok(None)
}
