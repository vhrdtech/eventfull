//! What reads found damaged of a layer, as holes on the track's clock.

use std::ops::Range;

use eventfull_core::{RunId, TrackId, TrackKindOwned};
use eventfull_store::{
    Covered, DamagedChunk, Hole, HoleWhy, LateRead, LayerPlace, Ordinals, Store, StoreError, StretchKind, TimelineTrack,
};
use eventfull_time::{Tick, TickSpan};

/// The most damaged chunks looked at of a layer, the first ones.
pub(super) const DAMAGE_MAX: usize = 1_024;

/// Adds to `holes` what reads found damaged of `track` in its layer `run`, where `covered` says the layer is shown:
/// from the directory and the verdicts, no chunk is read. Whether [DAMAGE_MAX] left some out. Adds nothing for a run
/// that does not open: its layer is a hole whole.
pub(super) fn add_holes(store: &Store, (track, run): (&TimelineTrack, RunId), covered: &[Covered], holes: &mut Vec<Hole>) -> bool {
    let found = found(store, (run, track.id)).unwrap_or_default();
    let left = found.len() > DAMAGE_MAX;
    let place = track.place(run);
    for chunk in found.into_iter().take(DAMAGE_MAX) {
        let shown = shown(chunk, place.as_ref(), (run, covered));
        holes.extend(shown.map(|span| Hole { layer: run, run, span, why: HoleWhy::Damaged(chunk.damage) }));
    }
    left
}

/// The parts of `covered` that `run` owns and `chunk` lies over, the chunk moved by `place` onto the track's clock.
fn shown(chunk: DamagedChunk, place: Option<&LayerPlace>, (run, covered): (RunId, &[Covered])) -> impl Iterator<Item = TickSpan> {
    let on_track = match place {
        Some(place) => place.damaged(chunk),
        None => Some(chunk),
    };
    let whole = on_track.and_then(|c| TickSpan::new(Tick(c.first_tick), Tick(c.last_tick.saturating_add(1))));
    let from = whole.map_or(covered.len(), |w| covered.partition_point(|c| c.span.end() <= w.start()));
    let near = covered.iter().skip(from).take_while(move |c| whole.is_some_and(|w| c.span.start() < w.end()));
    let own = near.filter(move |c| c.owner.is_some_and(|o| o.run == run));
    own.filter_map(move |c| c.span.intersect(whole?)).filter(|s| !s.is_instant())
}

/// The first damaged chunks of `track` in `run`, on the run's clock: one more than [DAMAGE_MAX] where there are more.
fn found(store: &Store, (id, track): (RunId, TrackId)) -> Result<Vec<DamagedChunk>, StoreError> {
    let described = store.described(id)?;
    let run = store.read_run(id)?;
    let chain = run.chain_of(track);
    let Some(def) = described.track_by_id(track) else {
        return Ok(Vec::new());
    };
    match &def.kind {
        TrackKindOwned::Events(_) => {
            let mut found = chain.event_reads(track)?.found_damaged(0..u64::MAX, DAMAGE_MAX + 1)?;
            // late items that do not read are missing from the same layer
            if let Some(late) = store.late(id, track, LateRead::Whole)? {
                found.extend(late.damaged().iter().map(|(_, d)| *d));
                found.sort_by_key(|d| d.first_tick);
                found.truncate(DAMAGE_MAX + 1);
            }
            Ok(found)
        }
        TrackKindOwned::Series(g) if g.axes.is_empty() => {
            let (timeline, _) = chain.series_timeline(track)?;
            let end = timeline.stretches().last().map_or(0, |s| s.end_item.get());
            let reads = chain.series_reads(track)?;
            Ok(damaged_series(end, |range| reads.explain(range, 1).stretches))
        }
        TrackKindOwned::Series(_) => {
            let end = chain.grid_index(track)?.items().end;
            // the store joins blocks of several tiles and levels over the same steps; the index is made, so it answers
            let explain = |range| chain.explain_grid(track, range, 1).map(|e| e.stretches);
            Ok(damaged_series(end, |range| explain(range).unwrap_or_default()))
        }
        TrackKindOwned::Bytes | TrackKindOwned::Levels(_) | TrackKindOwned::Unknown(_) => Ok(Vec::new()),
    }
}

/// The damaged chunks among samples `0..end` by `explain`, which joins those past its own limit into one stretch
/// that holds good data too: what it joined is asked for again.
fn damaged_series(end: u64, explain: impl Fn(Range<u64>) -> Vec<eventfull_store::Stretch>) -> Vec<DamagedChunk> {
    let mut out = Vec::new();
    let mut next = Some(0..end);
    while let Some(range) = next.take().filter(|_| out.len() <= DAMAGE_MAX) {
        for s in explain(range.clone()).into_iter().filter(|s| s.kind == StretchKind::Damaged) {
            match s.place {
                Some(damage) => out.push(DamagedChunk {
                    damage,
                    items: Ordinals { first: s.ordinals.start, past: s.ordinals.end },
                    first_tick: s.ticks.0,
                    last_tick: s.ticks.1,
                }),
                // the first of a range is never joined, so each round goes on from a later sample
                None if s.ordinals.start > range.start => next = Some(s.ordinals.start..end),
                None => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use eventfull_store::{Damage, Stretch};

    use super::*;

    /// A stretch of samples `ordinals`, a tick each; `place` None for several joined.
    fn stretch(ordinals: Range<u64>, place: Option<Damage>) -> Stretch {
        let tick = |o: u64| i64::try_from(o).expect("small");
        Stretch {
            kind: StretchKind::Damaged,
            ticks: (tick(ordinals.start), tick(ordinals.end)),
            stretches: if place.is_some() { 1 } else { 2 },
            ordinals,
            place,
        }
    }

    /// Of a series every other chunk of 10 samples is damaged, as a store explains it: 64 chunks, the rest joined.
    fn explained(chunks: u64) -> impl Fn(Range<u64>) -> Vec<Stretch> {
        move |range| {
            let bad = (0..chunks).map(|k| k * 20).filter(|at| at + 10 > range.start && *at < range.end);
            let mut all: Vec<Stretch> = bad.map(|at| stretch(at..at + 10, Some(Damage::new(0, at, 10)))).collect();
            if all.len() > 65 {
                let rest = all.split_off(64);
                let (first, last) = (rest.first().expect("past 65"), rest.last().expect("past 65"));
                all.push(stretch(first.ordinals.start..last.ordinals.end, None));
            }
            all
        }
    }

    #[test]
    fn damaged_chunks_a_store_joins_are_told_apart() {
        let found = damaged_series(4_000, explained(200));
        assert_eq!(found.len(), 200, "each chunk once");
        assert!(found.iter().all(|c| c.items.past - c.items.first == 10), "no good data between two: {found:?}");
    }

    #[test]
    fn the_search_stops_past_its_limit() {
        let found = damaged_series(200_000, explained(10_000));
        assert!(found.len() > DAMAGE_MAX && found.len() < 2 * DAMAGE_MAX, "{} chunks", found.len());
    }
}
