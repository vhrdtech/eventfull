//! The items and samples of a range, read a bounded piece at a time.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, ItemName, JoinedReads, LateRead, NumberBufs, PieceSources, StoreError, zero_of};
use eventfull_time::{Ratio64, Tick, TickSpan};
use eventfull_view::LateLeft;
use ww_tape::series::SeriesGrid;
use ww_tape::{ElementDesc, ItemNum, ItemsOwned, TrackKindOwned};

use crate::budget::Budget;
use crate::error::QueryError;
use crate::moments::real;
use crate::source::{Chosen, Project, View, holds};

/// Items taken from a store at once.
const BATCH: NonZeroUsize = NonZeroUsize::new(256).expect("256 is not zero");
/// Samples further apart than this many steps have a gap between them.
const GAP_STEPS_MAX: f64 = 1.5;
/// Samples read at once.
const SAMPLES_PIECE: u64 = 1 << 16;

/// An item of an events track.
pub(crate) struct Event<'a> {
    pub run: RunId,
    /// Its number in the run; none while it is not in the file yet
    pub number: Option<u64>,
    pub start: i64,
    pub end: i64,
    pub flags: u32,
    pub payload: &'a [u8],
    pub suspect: bool,
}

impl Event<'_> {
    /// From its start to its end.
    pub(crate) fn span(&self) -> TickSpan {
        let start = Tick(self.start);
        TickSpan::new(start, Tick(self.end.max(self.start))).unwrap_or(TickSpan::instant(start))
    }
}

type Visit<'v> = dyn FnMut(&Event<'_>) -> ControlFlow<()> + 'v;

/// Give `visit` the items of `chosen` that start in `ticks`, in order of their start, until it breaks.
pub(crate) fn events(view: &View<'_>, chosen: &Chosen, ticks: TickSpan, visit: &mut Visit<'_>) -> Result<(), QueryError> {
    match (view, chosen.asked) {
        (View::Project(p), None) => {
            let track = p.timeline.track(chosen.id)?;
            let mut cursor = track.cursor(Some(ticks))?;
            while let Some(batch) = cursor.next_batch(BATCH)? {
                view.budget().go_on()?;
                for item in &batch.items {
                    // one that only reaches into the range started before it
                    if item.start < ticks.start().0 {
                        continue;
                    }
                    let (run, number) = match item.name {
                        ItemName::Sealed(r) => (r.run, Some(r.ordinal)),
                        ItemName::Provisional(_) => (item.layer, None),
                    };
                    let event = Event {
                        run,
                        number,
                        start: item.start,
                        end: item.end,
                        flags: item.flags,
                        payload: &item.payload,
                        suspect: item.suspect,
                    };
                    if visit(&event).is_break() {
                        return Ok(());
                    }
                }
            }
            Ok(())
        }
        (View::Project(p), Some(run)) => {
            let joined = p.store.read_joined(run)?;
            run_events(&joined.events(chosen.id)?, (view.budget(), ticks), visit)
        }
        (View::Tape(t), _) => {
            let reads = JoinedReads::new(t.run, t.chain.event_reads(chosen.id)?, None);
            run_events(&reads, (t.budget, ticks), visit)
        }
    }
}

/// As [events], but no more items than the question may read: gives the tick where it stopped for that.
///
/// The items of one tick are read together, so that a next range starts after them.
pub(crate) fn events_within(view: &View<'_>, chosen: &Chosen, ticks: TickSpan, visit: &mut Visit<'_>) -> Result<Option<i64>, QueryError> {
    let (max, mut read, mut last, mut cut) = (view.budget().items(), 0_u64, i64::MIN, None);
    events(view, chosen, ticks, &mut |e| {
        if read >= max && e.start > last {
            cut = Some(e.start);
            return ControlFlow::Break(());
        }
        (last, read) = (e.start, read + 1);
        visit(e)
    })?;
    Ok(cut)
}

/// Give `visit` the items of `reads` that start in `ticks`, late ones in their place with the run and the number they have.
fn run_events(reads: &JoinedReads<'_>, (budget, ticks): (&Budget, TickSpan), visit: &mut Visit<'_>) -> Result<(), QueryError> {
    let from = reads.lower_bound(ticks.start().0)?;
    for item in reads.iter_items(from..reads.end())? {
        let item = item?;
        if item.ordinal.is_multiple_of(BATCH.get() as u64) {
            budget.go_on()?;
        }
        if item.start >= ticks.end().0 {
            break;
        }
        let (run, number) = if reads.has_late() {
            reads.item(item.ordinal)?.unwrap_or((reads.run(), item.ordinal))
        } else {
            (reads.run(), item.ordinal)
        };
        let event = Event {
            run,
            number: Some(number),
            start: item.start,
            end: item.end,
            flags: item.flags,
            payload: &item.payload,
            suspect: item.suspect,
        };
        if visit(&event).is_break() {
            break;
        }
    }
    Ok(())
}

/// A reader of samples, of a project or of a tape.
pub(crate) trait Numbers {
    /// Gives `f` the numbers of the samples `range` as they are stored, part by part.
    fn visit(&self, track: TrackId, range: Range<u64>, bufs: &mut NumberBufs, f: &mut dyn FnMut(u64, &[f64])) -> Result<(), StoreError>;
}

impl<P: PieceSources> Numbers for ChainReader<P> {
    fn visit(&self, track: TrackId, range: Range<u64>, bufs: &mut NumberBufs, f: &mut dyn FnMut(u64, &[f64])) -> Result<(), StoreError> {
        self.visit_numbers(track, range, bufs, f)
    }
}

/// Consecutive samples of a series, of one run and one scale.
pub(crate) struct Part<'a> {
    pub run: RunId,
    /// Their numbers in the run
    pub samples: Range<u64>,
    /// The number that stands for zero, and what 1 is worth in the unit
    pub zero: f64,
    pub worth: f64,
    chain: &'a dyn Numbers,
    grid: SeriesGrid,
    period: Ratio64,
}

/// Where a part ends: its last sample's tick, and its step.
pub(crate) struct Tail {
    period: Ratio64,
    last: Option<i64>,
}

impl Part<'_> {
    /// The tick of sample `i`.
    pub(crate) fn tick(&self, i: u64) -> Option<i64> {
        self.grid.tick(self.period, ItemNum::new(i))
    }

    /// The number stored as `v`, in the unit.
    pub(crate) fn value(&self, v: f64) -> f64 {
        (v - self.zero) * self.worth
    }

    /// Ticks from a sample to the next.
    pub(crate) fn step(&self) -> f64 {
        let (over, under) = self.period.parts();
        real(over) / real(under)
    }

    /// Where it ends.
    pub(crate) fn tail(&self) -> Tail {
        let last = self.samples.end.checked_sub(1).and_then(|i| self.tick(i));
        Tail { period: self.period, last }
    }

    /// Whether it goes on where another ends: the same step, no sample missing between them.
    pub(crate) fn follows(&self, before: &Tail) -> bool {
        let gap = self.tick(self.samples.start).zip(before.last).filter(|(next, last)| next > last);
        let joined = gap.is_some_and(|(next, last)| real(next.abs_diff(last)) <= self.step() * GAP_STEPS_MAX);
        self.period == before.period && joined
    }

    /// The numbers of the samples `range` of `track`, as stored.
    pub(crate) fn numbers(
        &self,
        track: TrackId,
        range: Range<u64>,
        bufs: &mut NumberBufs,
        f: &mut dyn FnMut(u64, &[f64]),
    ) -> Result<(), StoreError> {
        self.chain.visit(track, range, bufs, f)
    }

    /// The first of its samples at or after `tick`.
    pub(crate) fn first_at(&self, tick: Tick) -> u64 {
        let (mut from, mut to) = (self.samples.start, self.samples.end);
        while from < to {
            let mid = from.midpoint(to);
            if self.tick(mid).is_some_and(|t| t < tick.0) {
                from = mid + 1;
            } else {
                to = mid;
            }
        }
        from
    }

    fn cut_to(mut self, ticks: TickSpan) -> Option<Self> {
        self.samples = self.first_at(ticks.start())..self.first_at(ticks.end());
        (!self.samples.is_empty()).then_some(self)
    }
}

/// The element of series `chosen` and the values one sample holds: its channels, and the parts of each.
pub(crate) fn element(chosen: &Chosen) -> Result<(ElementDesc, usize, usize), QueryError> {
    match (&chosen.def.kind, &chosen.def.items) {
        (TrackKindOwned::Series(g), ItemsOwned::Numbers { element, .. }) => Ok((*element, g.channels.0 as usize, element.parts.0 as usize)),
        _ => Err(QueryError::Nothing("the track holds no samples".to_owned())),
    }
}

/// Give `f` the stretches of samples of series `chosen` in `ticks`, in order of time.
pub(crate) fn series(
    view: &View<'_>,
    chosen: &Chosen,
    ticks: TickSpan,
    f: &mut dyn FnMut(&[Part<'_>]) -> Result<(), QueryError>,
) -> Result<(), QueryError> {
    let zero = zero_of(&element(chosen)?.0);
    match (view, chosen.asked) {
        (View::Project(p), None) => {
            let track = p.timeline.track(chosen.id)?;
            let series = track.series()?;
            let merge = series.merge();
            let parts = merge.stretches_in(ticks).iter().filter_map(|s| {
                let part = Part {
                    run: merge.sources.get(s.source)?.run,
                    samples: s.samples(),
                    zero,
                    worth: s.stretch.grid.scale.to_f64(),
                    chain: series.chain(s.source)?,
                    grid: s.stretch.grid,
                    period: s.period,
                };
                part.cut_to(ticks)
            });
            f(&parts.collect::<Vec<_>>())
        }
        (View::Project(p), Some(run)) => {
            let reader = p.store.read_run(run)?;
            f(&run_parts(reader.chain_of(chosen.id), chosen, (run, zero), ticks)?)
        }
        (View::Tape(t), _) => f(&run_parts(&t.chain, chosen, (t.run, zero), ticks)?),
    }
}

fn run_parts<'a, P: PieceSources>(
    chain: &'a ChainReader<P>,
    chosen: &Chosen,
    (run, zero): (RunId, f64),
    ticks: TickSpan,
) -> Result<Vec<Part<'a>>, QueryError> {
    let TrackKindOwned::Series(def) = &chosen.def.kind else {
        return Ok(Vec::new());
    };
    let (timeline, _damage) = chain.series_timeline(chosen.id)?;
    let parts = timeline.stretches().iter().filter_map(|s| {
        let part = Part {
            run,
            samples: s.first_item.get()..s.end_item.get(),
            zero,
            worth: s.grid.scale.to_f64(),
            chain,
            grid: s.grid,
            period: def.period,
        };
        part.cut_to(ticks)
    });
    Ok(parts.collect())
}

/// How reading a part ended.
pub(crate) enum PartEnd {
    Whole,
    /// Whoever took the samples wants no more
    Stopped,
    /// The question may read no more: the tick of the first sample not read
    Cut(Option<i64>),
}

/// Give `f` the samples of `part` as stored, a piece at a time, no more than `left` of them, which counts down.
pub(crate) fn pieces(
    view: &View<'_>,
    chosen: &Chosen,
    part: &Part<'_>,
    left: &mut u64,
    f: &mut dyn FnMut(u64, &[f64]) -> ControlFlow<()>,
) -> Result<PartEnd, QueryError> {
    let mut bufs = NumberBufs::default();
    let mut from = part.samples.start;
    while from < part.samples.end {
        view.budget().go_on()?;
        if *left == 0 {
            return Ok(PartEnd::Cut(part.tick(from)));
        }
        let to = part.samples.end.min(from + SAMPLES_PIECE.min(*left));
        let mut flow = ControlFlow::Continue(());
        part.chain.visit(chosen.id, from..to, &mut bufs, &mut |first, numbers| {
            if flow.is_continue() {
                flow = f(first, numbers);
            }
        })?;
        if flow.is_break() {
            return Ok(PartEnd::Stopped);
        }
        *left -= to - from;
        from = to;
    }
    Ok(PartEnd::Whole)
}

/// What is given samples: the part they are of, the number of the first, and their values as stored.
pub(crate) type EachSamples<'f> = dyn FnMut(&Part<'_>, u64, &[f64]) -> ControlFlow<()> + 'f;

/// Give `f` the samples of series `chosen` in `ticks` as stored, with the part they are of, until it breaks or `max`
/// are read: gives the tick where it stopped for that.
pub(crate) fn samples(
    view: &View<'_>,
    chosen: &Chosen,
    (ticks, max): (TickSpan, u64),
    f: &mut EachSamples<'_>,
) -> Result<Option<i64>, QueryError> {
    let (mut left, mut cut) = (max, None);
    series(view, chosen, ticks, &mut |parts| {
        for part in parts {
            match pieces(view, chosen, part, &mut left, &mut |first, numbers| f(part, first, numbers))? {
                PartEnd::Whole => {}
                PartEnd::Stopped => break,
                PartEnd::Cut(at) => {
                    cut = at;
                    break;
                }
            }
        }
        Ok(())
    })?;
    Ok(cut)
}

/// What is read of a track one number at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holding {
    Items,
    Samples,
}

impl Holding {
    /// What `chosen` holds; refused where it holds neither items nor samples.
    pub(crate) fn of(chosen: &Chosen) -> Result<Self, QueryError> {
        match &chosen.def.kind {
            TrackKindOwned::Events(_) => Ok(Self::Items),
            TrackKindOwned::Series(g) if g.axes.is_empty() => Ok(Self::Samples),
            TrackKindOwned::Series(_) => Err(QueryError::Nothing(
                "a grid's cells are not read one at a time; ask \"stats\" or \"histogram\" for what they hold".to_owned(),
            )),
            TrackKindOwned::Levels(_) => Err(QueryError::Nothing(
                "the changes of a bank of digital signals are not read one at a time; ask \"track\" for how many it holds".to_owned(),
            )),
            TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => {
                Err(QueryError::Nothing("the track's kind holds nothing this program reads".to_owned()))
            }
        }
    }

    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Items => "items",
            Self::Samples => "samples",
        }
    }
}

/// `ticks` with its open ends held to the data of `chosen`; none where there is none.
pub(crate) fn closed(view: &View<'_>, chosen: &Chosen, ticks: TickSpan) -> Result<Option<TickSpan>, QueryError> {
    if ticks.start().0 != i64::MIN && ticks.end().0 != i64::MAX {
        return Ok(Some(ticks));
    }
    let mut data = None;
    if Holding::of(chosen)? == Holding::Samples {
        series(view, chosen, ticks, &mut |parts| {
            let first = parts.first().and_then(|p| p.tick(p.samples.start));
            let last = parts.last().and_then(|p| p.tick(p.samples.end - 1));
            data = first.zip(last.and_then(|l| l.checked_add(1)));
            Ok(())
        })?;
    } else {
        data = items_extent(view, chosen)?;
    }
    let Some((first, end)) = data else { return Ok(None) };
    let start = if ticks.start().0 == i64::MIN { Tick(first) } else { ticks.start() };
    let end = if ticks.end().0 == i64::MAX { Tick(end) } else { ticks.end() };
    Ok(TickSpan::new(start, end).filter(|s| !s.is_instant()))
}

/// The first tick of the items of `chosen`, and where the last of them ends, past the last tick one starts at.
fn items_extent(view: &View<'_>, chosen: &Chosen) -> Result<Option<(i64, i64)>, QueryError> {
    let held = match (view, chosen.asked) {
        (View::Project(p), None) => {
            return Ok(p.timeline.track(chosen.id)?.extent().map(|s| (s.start().0, s.end().0)));
        }
        (View::Project(p), Some(run)) => p.holds_joined(run, chosen.id),
        (View::Tape(t), _) => holds(&t.chain, chosen.id, &chosen.def),
    };
    Ok(held.and_then(|h| h.ticks).and_then(|(first, last)| Some((first, last.checked_add(1)?))))
}

/// What the answer lacks: items of a run named that is being written here, and its late items that do not read.
pub(crate) fn not_sealed(view: &View<'_>, chosen: &Chosen) -> Option<String> {
    let (View::Project(p), Some(run)) = (view, chosen.asked) else {
        return None;
    };
    let late = || LateLeft::of(&*p.store.late(run, chosen.id, LateRead::Whole).ok()??);
    let late = late().map(|left| left.to_string());
    let open = open_items(p, run, chosen.id)
        .map(|n| format!("The last {n} items of the run are not in the file yet and are left out; ask without the run to have them."));
    match (open, late) {
        (Some(open), Some(late)) => Some(format!("{open} Of its late items: {late}.")),
        (open, late) => open.or_else(|| late.map(|l| format!("Of the late items of the run: {l}."))),
    }
}

/// How many items of a run being written here are not in the file yet; None for none.
fn open_items(p: &Project<'_>, run: RunId, track: TrackId) -> Option<u64> {
    let live = p.snapshot.runs.get(&run)?.tracks.get(&track)?;
    let sealed = p.store.read_run(run).ok()?.chain_of(track).event_reads(track).ok()?.len();
    let open = live.len().saturating_sub(sealed);
    (open > 0).then_some(open)
}
