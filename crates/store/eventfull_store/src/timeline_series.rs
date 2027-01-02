//! A series track of the timeline: its current layers' samples merged on read.
//!
//! The layers own ticks as for an events track ([timeline](crate::timeline)): the newest layer reaching a tick owns
//! it. A series layer without a range or covered range reaches its run's samples, from its first sample's tick to
//! its last's. [SeriesMerge] cuts each layer's [SeriesStretch]es to the ticks its layer owns: every sample whose tick
//! an owner holds comes from that owner's run, so a rerun of one range replaces the samples there and nothing else.
//! A stretch whose owned span starts where another layer's ends is a seam ([LayerStretch::seam]) when a layer cuts
//! a run there: a rerun of a range over an older run. Where two runs abut, the first's samples ending at the edge and
//! the next's starting there with none missing between, the stretch joins the one before and is no seam: a pass that
//! writes a run per chunk of a broadcast reads as one series. A missing layer's owned ticks are holes, never older
//! samples.
//!
//! [TimelineSeries] reads samples, summary nodes at any level and columns for drawing over the merge, each stretch
//! from its run's chain and only within its samples: a column whose nodes reach past them is left out and its
//! samples are uncovered, for the caller to read them one by one. A read into a value kept from the last one
//! ([TimelineSeries::columns_into]) allocates nothing once its lists have grown and the chains keep the blocks read.
//!
//! A layer on another clock than its track's is placed on the track's clock through its route: each stretch is cut
//! where a segment of the map ends, its grid's tick taken through the segment's line, rounded down, and its ticks per
//! sample scaled by the segment's slope. Samples no segment holds don't show.
//!
//! A caller that reads a run on while it is written (the widget follows a live run's chain in place) gives its newer
//! stretches to [TimelineTrack::series_merge_with]: the layer's reach follows them.

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use eventfull_core::{RunId, TrackId};
use eventfull_time::{ClockMap, Rounding, Tick, TickSpan};
use exact_units::Ratio64;
use ww_tape::{ItemNum, Sample, SampleShape, SeriesGrid, SeriesStretch, SeriesTimeline, TrackDefOwned};

use crate::error::{Refused, StoreError};
use crate::merge::Owned;
use crate::parts::RunIndex;
use crate::read::{ChainReader, SamplesRead, SeriesColumns, SummaryRead};
use crate::sources::ProjectPieces;
use crate::timeline::{Hole, HoleWhy, Missing, TimelineTrack, TrackState};

/// A layer's run's series track: its chain, kept open, and its stretches.
pub(crate) struct SeriesAt {
    pub number: u32,
    pub index: Arc<RunIndex>,
    pub shape: SampleShape,
    /// The ticks its samples take
    pub extent: Option<TickSpan>,
    /// Its stretches: read by the first merge where they take chunk heads, for a head lies in a block of the file of
    /// its own and most tracks of a project are not drawn
    timeline: OnceLock<SeriesTimeline>,
}

impl SeriesAt {
    /// Of series `def` of track `track`, in the run opened as `index`. None where it does not read.
    pub(crate) fn of(index: &Arc<RunIndex>, track: TrackId, def: &TrackDefOwned) -> Option<Self> {
        let chain = index.reader.chain_of(track);
        let shape = crate::series::series_shape(def)?;
        let (extent, timeline) = if let Some(extent) = chain.series_ticks_before_heads(track).ok()? {
            (Some(extent), OnceLock::new())
        } else {
            let (timeline, _) = chain.series_timeline(track).ok()?;
            (read_extent(chain, track, &timeline).ok()?, OnceLock::from(timeline))
        };
        Some(Self {
            number: def.number.get(),
            index: Arc::clone(index),
            shape,
            extent,
            timeline,
        })
    }

    /// Its stretches. A read that fails is not kept: the next ask reads again.
    fn timeline(&self, track: TrackId) -> Result<&SeriesTimeline, StoreError> {
        if let Some(t) = self.timeline.get() {
            return Ok(t);
        }
        let (read, _) = crate::files::away::whole(|| self.index.reader.chain_of(track).series_timeline(track))?;
        Ok(self.timeline.get_or_init(|| read))
    }
}

/// The ticks a series' samples take: its first sample's tick to one past its last's; None without samples.
pub(crate) fn series_extent(t: &SeriesTimeline) -> Option<TickSpan> {
    let (first, last) = (t.stretches().first()?, t.stretches().last()?);
    let a = first.grid.tick(t.period(), first.first_item)?;
    let b = last.grid.tick(t.period(), ItemNum::new(last.end_item.get().checked_sub(1)?))?;
    TickSpan::new(Tick(a), Tick(b.saturating_add(1)))
}

/// The ticks the samples of series `track` of `chain` take, whose stretches are `timeline`. A chunk whose head does not read
/// is in no stretch: its ticks stay the series'.
fn read_extent(chain: &ChainReader<ProjectPieces>, track: TrackId, timeline: &SeriesTimeline) -> Result<Option<TickSpan>, StoreError> {
    let listed = chain.series_ticks_by_entries(track)?;
    Ok(series_extent(timeline).into_iter().chain(listed).reduce(TickSpan::hull))
}

/// A series' stretch on the track's clock, with its ticks per sample there.
type Placed = (SeriesStretch, Ratio64);

/// The stretches of `t` on the track's clock, through `map` from the series' clock when it counts another: each cut
/// where a segment ends, its grid's tick through the segment's line, its period scaled by the slope. Samples no
/// segment holds are left out, and a piece whose tick or period leaves its type.
fn placed(t: &SeriesTimeline, map: Option<&ClockMap>) -> Vec<Placed> {
    let period = t.period();
    let Some(map) = map else {
        return t.stretches().iter().map(|s| (*s, period)).collect();
    };
    let mut out = Vec::new();
    for s in t.stretches() {
        let all = s.first_item.get()..s.end_item.get();
        for seg in map.segments() {
            let a = first_at(s, period, all.clone(), seg.a0().0);
            let b = seg.a1().map_or(all.end, |a1| first_at(s, period, all.clone(), a1.0));
            let (Some(grid_tick), Some(period)) = (seg.map_line(Tick(s.grid.grid_tick), Rounding::Floor), period.checked_mul(seg.slope()))
            else {
                continue;
            };
            if a < b {
                let grid = SeriesGrid { grid_tick: grid_tick.0, ..s.grid };
                out.push((SeriesStretch { first_item: ItemNum::new(a), end_item: ItemNum::new(b), grid }, period));
            }
        }
    }
    out
}

/// The ticks placed stretches' samples take: the first one's first sample's tick to one past the last one's last's.
fn placed_extent(stretches: &[Placed]) -> Option<TickSpan> {
    let (first, last) = (stretches.first()?, stretches.last()?);
    let a = first.0.grid.tick(first.1, first.0.first_item)?;
    let b = last.0.grid.tick(last.1, ItemNum::new(last.0.end_item.get().checked_sub(1)?))?;
    TickSpan::new(Tick(a), Tick(b.saturating_add(1)))
}

/// A run giving samples to a merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesSource {
    /// The layer's run.
    pub run: RunId,
    /// Ticks per sample of its series on the track's clock: of its first stretch where its route's slope varies.
    pub period: Ratio64,
    /// Its track was pruned ([Store::prune_track](crate::Store::prune_track)): its summaries read, its samples are
    /// gone, a [HoleWhy::Pruned] hole over its owned ticks.
    pub pruned: bool,
}

/// Samples of one source's stretch whose ticks its layer owns, see the module docs of `timeline_series.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerStretch {
    /// The source, an index into [SeriesMerge::sources].
    pub source: usize,
    /// The samples, cut to the owned ticks, on their grid and scale; indexes are the source chain's.
    pub stretch: SeriesStretch,
    /// Its source's ticks per sample.
    pub period: Ratio64,
    /// The ticks its layer owns where the stretch lies; the stretch's samples are inside them.
    pub owned: TickSpan,
    /// It starts where another layer's owned ticks end, or after a hole, and a layer cuts a run there: the samples
    /// before it are another run's. A stretch of another run that abuts the one before is no seam: it joins it.
    pub seam: bool,
    /// It continues the stretch before, another run's that abuts it, with no sample missing between: one line with it.
    pub joins: bool,
}

impl LayerStretch {
    /// The tick of sample `i`, rounded down; None past i64 or for a sample before the grid's.
    pub fn tick(&self, i: u64) -> Option<i64> {
        self.stretch.grid.tick(self.period, ItemNum::new(i))
    }

    /// The samples, as a range of the source chain's indexes.
    pub fn samples(&self) -> Range<u64> {
        self.stretch.first_item.get()..self.stretch.end_item.get()
    }

    /// The tick of its first sample.
    pub fn first_tick(&self) -> Option<i64> {
        self.tick(self.stretch.first_item.get())
    }

    /// The tick of its last sample.
    pub fn last_tick(&self) -> Option<i64> {
        self.tick(self.stretch.end_item.get().checked_sub(1)?)
    }

    /// Its samples whose ticks lie in `ticks`.
    pub fn samples_in(&self, ticks: TickSpan) -> Range<u64> {
        let r = self.samples();
        let a = first_at(&self.stretch, self.period, r.clone(), ticks.start().0);
        let b = first_at(&self.stretch, self.period, r, ticks.end().0);
        a..b.max(a)
    }
}

/// The first sample of `range` on `s`'s grid whose tick is at or after `t`; the range's end when none is.
fn first_at(s: &SeriesStretch, period: Ratio64, range: Range<u64>, t: i64) -> u64 {
    let before = |i: u64| s.grid.tick(period, ItemNum::new(i)).is_some_and(|x| x < t);
    let (mut lo, mut hi) = (range.start, range.end);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if before(mid) { lo = mid + 1 } else { hi = mid }
    }
    lo
}

/// A series track's layers merged: which samples of which run show at each tick, see the module docs of
/// `timeline_series.rs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeriesMerge {
    /// The runs giving samples, in the order of the track's runs.
    pub sources: Vec<SeriesSource>,
    /// Every stretch shown, in tick order, none overlapping.
    pub stretches: Vec<LayerStretch>,
    /// The ticks of missing layers, in tick order.
    pub holes: Vec<Hole>,
}

impl SeriesMerge {
    /// The stretches with a sample in `ticks`, in order.
    pub fn stretches_in(&self, ticks: TickSpan) -> &[LayerStretch] {
        self.stretches.get(self.places_in(ticks)).unwrap_or_default()
    }

    /// The places in [Self::stretches] of those with a sample in `ticks`.
    pub fn places_in(&self, ticks: TickSpan) -> Range<usize> {
        let from = self.stretches.partition_point(|s| s.last_tick().is_some_and(|t| t < ticks.start().0));
        let to = self.stretches.partition_point(|s| s.first_tick().is_some_and(|t| t < ticks.end().0));
        from..to.max(from)
    }

    /// The stretch holding sample `i` of source `source`, with its place in [Self::stretches].
    pub fn stretch_of(&self, source: usize, i: u64) -> Option<(usize, &LayerStretch)> {
        self.stretches.iter().enumerate().find(|(_, s)| s.source == source && s.samples().contains(&i))
    }
}

/// A run's stretches as a merge takes them.
#[derive(Clone, Copy)]
enum Stretches<'t> {
    Of(&'t SeriesTimeline),
    /// It gives none
    None,
    /// They don't read: its ticks are a hole
    Unreadable,
}

/// The merge of `runs`' series over `owned`, each run's stretches from `timelines`, by its slot.
fn merge(track: &TimelineTrack, owned: &[Owned], timelines: &[Stretches<'_>]) -> SeriesMerge {
    let runs = track.runs();
    let mut out = SeriesMerge::default();
    let mut source_of = Vec::with_capacity(runs.len());
    let mut placed_of: Vec<Option<Vec<Placed>>> = Vec::with_capacity(runs.len());
    for (slot, r) in runs.iter().enumerate() {
        let t = match timelines.get(slot) {
            Some(Stretches::Of(t)) if r.state.reads() => Some(*t),
            _ => None,
        };
        let p = t.map(|t| placed(t, r.route().map(AsRef::as_ref)));
        let source = t.map(|t| {
            out.sources.push(SeriesSource {
                run: r.run,
                period: p.as_ref().and_then(|p| p.first()).map_or(t.period(), |(_, period)| *period),
                pruned: r.state == TrackState::Pruned,
            });
            out.sources.len() - 1
        });
        source_of.push(source);
        placed_of.push(p);
    }
    let placed_at = |slot: usize| placed_of.get(slot).and_then(Option::as_deref);
    // the owned span before, and the run owning it when that run gives samples
    let mut last_owner: Option<(TickSpan, Option<usize>)> = None;
    for o in owned {
        let Some(r) = runs.get(o.run) else { continue };
        let missing = match (r.state, timelines.get(o.run)) {
            (TrackState::Missing(m), _) => Some(m),
            (_, Some(Stretches::Unreadable)) => Some(Missing::Unreadable),
            _ => None,
        };
        if let Some(m) = missing {
            out.holes.push(Hole { layer: r.run, run: r.run, span: o.span, why: HoleWhy::Missing(m) });
            last_owner = Some((o.span, None));
            continue;
        }
        if r.state == TrackState::Pruned {
            out.holes.push(Hole { layer: r.run, run: r.run, span: o.span, why: HoleWhy::Pruned });
        }
        r.lost_holes(o.span, None, &mut out.holes);
        let (Some(source), Some(t)) = (source_of.get(o.run).copied().flatten(), placed_at(o.run)) else {
            continue;
        };
        let mut first = true;
        // what a keep rule let go of is not given back while its bytes are still there
        let gone = r.gone_of(r.run);
        let kept = t.iter().flat_map(|(s, period)| {
            let left = gone.left_of((s.first_item.get(), s.end_item.get())).into_iter();
            left.map(|(a, b)| {
                (
                    SeriesStretch {
                        first_item: ItemNum::new(a),
                        end_item: ItemNum::new(b),
                        grid: s.grid,
                    },
                    *period,
                )
            })
        });
        for (s, period) in kept {
            let all = LayerStretch {
                source,
                stretch: s,
                period,
                owned: o.span,
                seam: false,
                joins: false,
            };
            let r = all.samples_in(o.span);
            let (a, b) = (ItemNum::new(r.start), ItemNum::new(r.end));
            if r.is_empty() {
                continue;
            }
            // a seam: the first stretch of an owned span that follows another owner's span, unless their runs abut
            let follows = last_owner.filter(|(p, _)| p.end() == o.span.start());
            let joins = follows
                .and_then(|(_, before)| before)
                .and_then(placed_at)
                .is_some_and(|b| abut(b, t, o.span.start().0));
            let (seam, joins) = (first && follows.is_some() && !joins, first && joins);
            first = false;
            let stretch = SeriesStretch { first_item: a, end_item: b, grid: s.grid };
            out.stretches.push(LayerStretch { stretch, seam, joins, ..all });
        }
        last_owner = Some((o.span, Some(o.run)));
    }
    out
}

/// Whether the placed series `before` and `after` abut at tick `edge`: every sample of `before` is before the edge
/// and the next would be at or past it, and every sample of `after` is at or past the edge, the first less than a
/// period past.
fn abut(before: &[Placed], after: &[Placed], edge: i64) -> bool {
    let (Some(b), Some(a)) = (placed_extent(before), placed_extent(after)) else {
        return false;
    };
    let (Some((_, before_period)), Some((_, after_period))) = (before.last(), after.first()) else {
        return false;
    };
    let last = b.end().0.saturating_sub(1);
    b.end().0 <= edge && a.start().0 >= edge && within(edge - last, *before_period) && a.start().0 - edge < ticks_up(*after_period)
}

/// Whether `d` ticks, at least 0, are at most `period`.
fn within(d: i64, period: Ratio64) -> bool {
    let (num, den) = period.parts();
    i128::from(d) * i128::from(den) <= i128::from(num)
}

/// `period` rounded up to whole ticks, at least 1.
fn ticks_up(period: Ratio64) -> i64 {
    let (num, den) = period.parts();
    i64::try_from(num.div_ceil(den.max(1))).unwrap_or(i64::MAX).max(1)
}

impl TimelineTrack {
    /// The merge of this series track's layers as the track was built, see the module docs of `timeline_series.rs`.
    /// Refused for an events track.
    pub fn series_merge(&self) -> Result<SeriesMerge, StoreError> {
        self.series_merge_with(&[])
    }

    /// [Self::series_merge] with the samples of each run in `fresh` taken from the chain beside it, not as they were when
    /// the track was built: a run read on since, its layer reaching its newer samples when it has no range.
    pub fn series_merge_with(&self, fresh: &[(RunId, &ChainReader<ProjectPieces>)]) -> Result<SeriesMerge, StoreError> {
        self.refuse_events()?;
        let read = |(run, chain): &(RunId, &ChainReader<ProjectPieces>)| -> Result<_, StoreError> {
            let (timeline, _) = chain.series_timeline(self.id)?;
            let extent = read_extent(chain, self.id, &timeline)?;
            Ok((*run, timeline, extent))
        };
        let fresh = fresh.iter().map(read).collect::<Result<Vec<_>, _>>()?;
        let runs = self.runs();
        let fresh_of = |slot: usize| {
            let r = runs.get(slot)?;
            fresh.iter().find(|(run, ..)| *run == r.run).map(|(_, t, _)| t)
        };
        let mut timelines = Vec::with_capacity(runs.len());
        for (slot, r) in runs.iter().enumerate() {
            let read = fresh_of(slot).map(Ok).or_else(|| Some(r.series.as_ref()?.timeline(self.id)));
            timelines.push(match read {
                Some(Ok(t)) => Stretches::Of(t),
                Some(Err(e)) if e.is_away() => return Err(e),
                Some(Err(_)) => Stretches::Unreadable,
                None => Stretches::None,
            });
        }
        if fresh.is_empty() {
            return Ok(merge(self, self.owned(), &timelines));
        }
        // on the track's clock, as the layers' reaches are
        let on_track = |run: RunId, span: TickSpan| match self.run_at(run).and_then(|r| r.route()) {
            Some(m) => crate::placed::span_on(m, span),
            None => Some(span),
        };
        // what a keep rule let go of is the run's still, though its chain holds it no more
        let gone = |run: RunId| self.run_at(run).and_then(|r| r.extent_dropped());
        let extents: Vec<(RunId, Option<TickSpan>)> = fresh
            .iter()
            .map(|(run, _, extent)| (*run, extent.and_then(|s| on_track(*run, s)).into_iter().chain(gone(*run)).reduce(TickSpan::hull)))
            .collect();
        Ok(merge(self, &self.owned_with(&extents), &timelines))
    }

    /// The chain of `run`'s series of this track, as the track opened it; None for a run giving none.
    pub fn series_chain(&self, run: RunId) -> Option<&ChainReader<ProjectPieces>> {
        let s = self.run_at(run)?.series.as_ref()?;
        Some(s.index.reader.chain_of(self.id))
    }

    /// Reads of this series track's merged layers, see the module docs of `timeline_series.rs`. Refused for an
    /// events track.
    pub fn series(&self) -> Result<TimelineSeries<'_>, StoreError> {
        let merge = self.series_merge()?;
        let chains = merge.sources.iter().map(|s| self.series_chain(s.run)).collect::<Option<Vec<_>>>();
        let chains = chains.ok_or(StoreError::Refused(Refused::UnknownTrackId { id: self.id }))?;
        Ok(TimelineSeries { track: self.id, merge, chains })
    }

    /// Refused when a layer's run gives an events track.
    fn refuse_events(&self) -> Result<(), StoreError> {
        let events = self.runs().iter().any(|r| r.state.reads() && r.series.is_none() && r.has_sources());
        if events {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: self.id }));
        }
        Ok(())
    }
}

/// One stretch's part of a merged read: the place of the stretch in [SeriesMerge::stretches], and its read.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPart<R> {
    pub stretch: usize,
    pub read: R,
}

/// Columns of a merged read for drawing, a part per stretch; kept from read to read, see
/// [TimelineSeries::columns_into].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergedColumns {
    parts: Vec<SeriesPart<SeriesColumns>>,
    used: usize,
}

impl MergedColumns {
    /// The parts of the last read, in tick order.
    pub fn parts(&self) -> &[SeriesPart<SeriesColumns>] {
        self.parts.get(..self.used).unwrap_or_default()
    }
}

/// Reads of a series track's merged layers, see the module docs of `timeline_series.rs`.
pub struct TimelineSeries<'t> {
    track: TrackId,
    merge: SeriesMerge,
    chains: Vec<&'t ChainReader<ProjectPieces>>,
}

impl core::fmt::Debug for TimelineSeries<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TimelineSeries")
            .field("track", &self.track)
            .field("merge", &self.merge)
            .finish_non_exhaustive()
    }
}

impl<'t> TimelineSeries<'t> {
    /// The merge read.
    pub fn merge(&self) -> &SeriesMerge {
        &self.merge
    }

    /// The chain of source `source`.
    pub fn chain(&self, source: usize) -> Option<&'t ChainReader<ProjectPieces>> {
        self.chains.get(source).copied()
    }

    /// The chain and samples in `ticks` of each stretch reaching into them, with its place.
    fn parts(&self, ticks: TickSpan) -> impl Iterator<Item = (usize, &'t ChainReader<ProjectPieces>, Range<u64>)> + '_ {
        self.merge.places_in(ticks).filter_map(move |k| {
            let s = self.merge.stretches.get(k)?;
            let r = s.samples_in(ticks);
            let chain = self.chain(s.source)?;
            (!r.is_empty()).then_some((k, chain, r))
        })
    }

    /// The samples whose ticks lie in `ticks`, a part per stretch, each from its layer's run, as
    /// [ChainReader::samples] reads them; none of a pruned source's stretches, whose ticks are a hole of the merge.
    pub fn samples<T: Sample>(&self, ticks: TickSpan) -> Result<Vec<SeriesPart<SamplesRead<T>>>, StoreError> {
        let pruned = |k: usize| self.merge.stretches.get(k).and_then(|s| self.merge.sources.get(s.source)).is_some_and(|s| s.pruned);
        self.parts(ticks)
            .filter(|(k, _, _)| !pruned(*k))
            .map(|(stretch, chain, r)| Ok(SeriesPart { stretch, read: chain.samples(self.track, Some(r))? }))
            .collect()
    }

    /// The summary nodes at `level` over the samples in `ticks`, a part per stretch, as
    /// [ChainReader::series_summaries] reads them; nodes at a stretch's ends may reach past its samples.
    pub fn summaries(&self, level: u8, ticks: TickSpan) -> Result<Vec<SeriesPart<SummaryRead>>, StoreError> {
        self.parts(ticks)
            .map(|(stretch, chain, r)| Ok(SeriesPart { stretch, read: chain.series_summaries(self.track, level, r)? }))
            .collect()
    }

    /// The samples in `ticks` in about `columns` columns, shared among the stretches by their ticks, each stretch's
    /// read as [ChainReader::series_columns] gives it, into `out`. A column whose nodes reach past its stretch's
    /// samples is left empty and those samples are in its part's [SeriesColumns::uncovered]: no column holds a
    /// sample of another layer's ticks.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: a part read names a stretch of the merge.
    pub fn columns_into(&self, ticks: TickSpan, columns: usize, out: &mut MergedColumns) -> Result<(), StoreError> {
        out.used = 0;
        let width = ticks.end().0.saturating_sub(ticks.start().0).max(1);
        for (stretch, chain, r) in self.parts(ticks) {
            let s = self.merge.stretches.get(stretch).expect("parts name stretches");
            let (a, b) = (s.first_tick().unwrap_or(i64::MIN), s.last_tick().unwrap_or(i64::MAX));
            let share = b.min(ticks.end().0).saturating_sub(a.max(ticks.start().0)).max(1);
            #[expect(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a share of drawn columns"
            )]
            let n = ((columns as f64) * (share as f64 / width as f64)).ceil().max(1.0) as usize;
            if out.parts.len() <= out.used {
                out.parts.push(SeriesPart { stretch, read: SeriesColumns::default() });
            }
            let part = out.parts.get_mut(out.used).expect("pushed above");
            part.stretch = stretch;
            chain.series_columns_into(self.track, r, n, &mut part.read)?;
            clip_columns(&mut part.read, &s.samples());
            out.used += 1;
        }
        Ok(())
    }
}

/// Empties each column of `c` whose nodes reach outside `samples`, its samples inside them moved to
/// [SeriesColumns::uncovered], and cuts the uncovered parts to `samples`.
fn clip_columns(c: &mut SeriesColumns, samples: &Range<u64>) {
    let channels = c.channels;
    for (j, span) in c.spans.iter_mut().enumerate() {
        if span.is_empty() || (samples.start <= span.start && span.end <= samples.end) {
            continue;
        }
        let inside = span.start.max(samples.start)..span.end.min(samples.end);
        if !inside.is_empty() {
            c.uncovered.push(inside);
        }
        *span = span.start..span.start;
        for s in c.stats.iter_mut().skip(j * channels).take(channels) {
            *s = crate::read::ColumnStats::EMPTY;
        }
    }
    for r in &mut c.uncovered {
        *r = r.start.max(samples.start)..r.end.min(samples.end);
    }
    c.uncovered.retain(|r| r.start < r.end);
    c.uncovered.sort_unstable_by_key(|r| r.start);
}
