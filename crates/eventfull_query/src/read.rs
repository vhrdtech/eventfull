//! The items and samples of a range, read a bounded piece at a time.

use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Range};

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, ItemName, NumberBufs, PieceSources, StoreError, zero_of};
use eventfull_time::{Tick, TickSpan};
use ww_tape::series::SeriesGrid;
use ww_tape::{ElementDesc, ItemNum, ItemsOwned, TrackKindOwned};

use crate::error::QueryError;
use crate::source::{Chosen, View};

/// Items taken from a store at once.
const BATCH: NonZeroUsize = NonZeroUsize::new(256).expect("256 is not zero");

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

type Visit<'v> = dyn FnMut(&Event<'_>) -> ControlFlow<()> + 'v;

/// Give `visit` the items of `chosen` that start in `ticks`, in order of their start, until it breaks.
pub(crate) fn events(view: &View<'_>, chosen: &Chosen, ticks: TickSpan, visit: &mut Visit<'_>) -> Result<(), QueryError> {
    match (view, chosen.asked) {
        (View::Project(p), None) => {
            let track = p.timeline.track(chosen.id)?;
            let mut cursor = track.cursor(Some(ticks))?;
            while let Some(batch) = cursor.next_batch(BATCH)? {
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
            let reader = p.store.read_run(run)?;
            run_events(reader.chain_of(chosen.id), (run, chosen.id), ticks, visit)
        }
        (View::Tape(t), _) => run_events(&t.chain, (t.run, chosen.id), ticks, visit),
    }
}

fn run_events<P: PieceSources + Sync>(
    chain: &ChainReader<P>,
    (run, track): (RunId, TrackId),
    ticks: TickSpan,
    visit: &mut Visit<'_>,
) -> Result<(), QueryError> {
    let reads = chain.event_reads(track)?;
    let from = reads.lower_bound(ticks.start().0)?;
    for item in reads.iter_items(from..reads.end_ordinal()) {
        let item = item?;
        if item.start >= ticks.end().0 {
            break;
        }
        let event = Event {
            run,
            number: Some(item.ordinal),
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
    period: exact_units::Ratio64,
}

impl Part<'_> {
    /// The tick of sample `i`.
    pub(crate) fn tick(&self, i: u64) -> Option<i64> {
        self.grid.tick(self.period, ItemNum::new(i))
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

    fn first_at(&self, tick: Tick) -> u64 {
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

/// What the answer lacks: items of a run named that is being written here.
pub(crate) fn not_sealed(view: &View<'_>, chosen: &Chosen) -> Option<String> {
    let (View::Project(p), Some(run)) = (view, chosen.asked) else {
        return None;
    };
    let live = p.snapshot.runs.get(&run)?.tracks.get(&chosen.id)?;
    let sealed = p.store.read_run(run).ok()?.chain_of(chosen.id).event_reads(chosen.id).ok()?.len();
    let open = live.len().saturating_sub(sealed);
    (open > 0)
        .then(|| format!("The last {open} items of the run are not in the file yet and are left out; ask without the run to have them."))
}
