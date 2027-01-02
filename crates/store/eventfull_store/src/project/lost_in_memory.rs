//! What a track's keep rule held in memory as its writer stopped (CORE-277): a recovery says that it is gone, and by what.
//!
//! An entry of the writer says up to which number items may be in memory only ([HeldInMemory]). Of those the recovery names what is
//! neither in the track's folder nor in a hole told before: between two pieces there where one is missing, and behind the last one.
//! What is missing inside a piece is damage, and stays told as such.

use eventfull_core::{
    CallOwned, DROPPED_SPANS_MAX, DropWhyOwned, DroppedOwned, DroppedSpan, HeldInMemory, InMemory, NotOnDisk, RunId, RunState, TrackId,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use ww_tape::piece::ChainEnd;
use ww_tape::{BlockKind, TrackKindOwned};

use super::ProjectInner;
use crate::error::StoreError;
use crate::keep_hole::Gone;
use crate::read::RunReader;
use crate::sources::{PieceSources, ProjectPieces};

/// The reader of a track's chain.
type Read = crate::ChainReader<ProjectPieces>;

/// Items whose place is known: a chunk there, or a hole told.
#[derive(Debug, Clone, Copy)]
struct Known {
    items: (u64, u64),
    /// From the first start to past the last
    ticks: (i64, i64),
    /// The piece a chunk is in
    piece: Option<usize>,
}

/// Name in entries of `project` what the tracks of run `run`, read as `reader`, had in memory only, its writer being gone; then that
/// none of them has anything there. The reader knows of it after.
pub(super) fn say_lost(project: &ProjectInner, run: RunId, reader: &mut RunReader) -> Result<(), StoreError> {
    let Some(state) = project.run(run).filter(|r| !r.keep.in_memory.is_empty()) else {
        return Ok(());
    };
    let mut lost = Vec::new();
    for (track, held) in &state.keep.in_memory {
        // a folder that is not there is a hole of its own
        let Some(read) = reader.streams.get(track) else { continue };
        let newest = newest_tick(reader, *track)?;
        lost.push((*track, held.rule, lost_spans(read, (*track, held), &state, newest)?));
    }
    let mux = project.mux()?;
    {
        let mut w = project.lock();
        for (track, rule, spans) in lost {
            let gone = spans.chunks(DROPPED_SPANS_MAX).map(|spans| {
                let why = DropWhyOwned::NotOnDisk(NotOnDisk::WriterStopped);
                CallOwned::Dropped(DroppedOwned { run, track, rule, spans: spans.to_vec(), why, overview: None })
            });
            for call in gone.chain([CallOwned::HeldInMemory(HeldInMemory { run, track, held: None })]) {
                project.call_unchecked(&mux, &mut w, project.options.actor, call)?;
            }
        }
    }
    mux.sync().map_err(StoreError::Mux)?;
    if let Some(state) = project.run(run) {
        reader.set_rule_holes(&state);
        reader.leave_out_gone()?;
    }
    Ok(())
}

/// The latest tick an item that is there starts at, of the tracks on the clock of `track`: the writer was alive until then.
fn newest_tick(reader: &RunReader, track: TrackId) -> Result<Option<i64>, StoreError> {
    let whole = crate::parts::described_of(reader)?;
    let clock = whole.track_by_id(track).map(|d| d.clock);
    let beside = whole.tracks.values().filter(|d| Some(d.clock) == clock).map(crate::describe::track_def_id);
    let last = |t: TrackId| {
        let chunks = reader.streams.get(&t).unwrap_or(&reader.events).chunks(t);
        // a hint alone: a track that doesn't read gives none
        chunks.ok()?.iter().map(|c| c.last_tick).max()
    };
    Ok(beside.filter_map(last).max())
}

/// The stretches of `track`, read as `read`, that were in memory only as `held` says.
fn lost_spans(
    read: &Read,
    (track, held): (TrackId, &InMemory),
    state: &RunState,
    newest: Option<i64>,
) -> Result<Vec<DroppedSpan>, StoreError> {
    let is_bank = read.described().track_by_id(track).is_some_and(|d| matches!(d.kind, TrackKindOwned::Levels(_)));
    let kind = if is_bank { BlockKind::Levels } else { BlockKind::Events };
    let there: Vec<Known> = read
        .chunks(track)?
        .iter()
        .map(|c| Known {
            items: (c.first_item, c.end_item()),
            ticks: (c.first_tick, crate::kinds::last_said(kind, c.last_tick, c.latest_end).saturating_add(1)),
            piece: Some(c.piece),
        })
        .collect();
    let holes = state.keep.holes.get(&track);
    let told: Vec<Known> = holes
        .into_iter()
        .flat_map(|h| h.iter())
        .map(|h| Known {
            items: (h.gone.first, h.gone.end),
            ticks: (h.gone.span.start().0, h.gone.span.end().0),
            piece: None,
        })
        .collect();
    let gone: Gone = told.iter().map(|k| k.items).collect();
    let mut known: Vec<Known> = there.iter().chain(&told).copied().collect();
    known.sort_by_key(|k| (k.items, k.ticks));
    let pieces = read.sources().held();
    let is_missing = |from: usize, to: usize| (from..to).any(|i| !pieces.iter().any(|r| r.contains(&i)));

    let mut lost = Vec::new();
    let mut before: Option<&Known> = None;
    for next in &there {
        let from = before.map_or(0, |b| b.piece.map_or(0, |p| p + 1));
        if is_missing(from, next.piece.unwrap_or(0)) {
            let between = (before.map_or(0, |b| b.items.1), next.items.0);
            if is_bank {
                let ticks = (before.map_or(held.from.0, |b| b.ticks.1), next.ticks.0);
                lost.extend(unsaid(&told, between, ticks));
            } else {
                lost.extend(gone.left_of(between).into_iter().filter_map(|items| span_of(items, &known, held, None)));
            }
        }
        before = Some(next);
    }
    // a piece without an end was the one being written: none came after it
    if !matches!(read.end(), ChainEnd::Unclosed) {
        let end = before.map_or(0, |b| b.items.1);
        let mut until = newest.map_or(held.tick.0, |n| n.max(held.tick.0)).saturating_add(1);
        // the entry was written ahead: what is known by now of a track in order lies before what is lost. Late items are in none
        if known.is_sorted_by_key(|k| k.ticks.0) {
            until = known.last().map_or(until, |k| until.max(k.ticks.1.saturating_add(1)));
        }
        if is_bank {
            let from = before.map_or(held.from.0, |b| b.ticks.1);
            lost.extend(unsaid(&told, (end, held.before.max(end)), (from, until)));
            return Ok(lost);
        }
        let tail = gone.left_of((end, held.before.max(end)));
        lost.extend(tail.into_iter().filter_map(|items| span_of(items, &known, held, Some(until))));
    }
    Ok(lost)
}

/// Of a bank's stretch of the changes `items` and the ticks `ticks`, where pieces are missing: what of it no hole of `told` names, which
/// are in order. Levels that did not change have no number, so the ticks tell of them alone. A pause beside a hole counts as lost too:
/// nothing that is left tells it from levels.
fn unsaid(told: &[Known], items: (u64, u64), ticks: (i64, i64)) -> Vec<DroppedSpan> {
    let between = told.iter().filter(|k| k.ticks.1 > ticks.0 && k.ticks.0 < ticks.1);
    let end = Known {
        items: (items.1, items.1),
        ticks: (ticks.1, ticks.1),
        piece: None,
    };
    let (mut item, mut tick) = (items.0, ticks.0);
    let mut out = Vec::new();
    for k in between.chain([&end]) {
        let to = k.items.0.max(item);
        if let Some(span) = TickSpan::new(Tick(tick), Tick(k.ticks.0)).filter(|s| s.start() < s.end()) {
            out.push(DroppedSpan { span, first: item, end: to, bytes: Bytes::new(0) });
        }
        (item, tick) = (to.max(k.items.1), tick.max(k.ticks.1));
    }
    out
}

/// The stretch of the lost items `items`, between those of `known`, which are in order, next to it; the last up to tick `until`.
fn span_of(items: (u64, u64), known: &[Known], held: &InMemory, until: Option<i64>) -> Option<DroppedSpan> {
    let at = known.partition_point(|k| k.items.1 <= items.0);
    let next = known.iter().skip(at).find(|k| k.items.0 >= items.1).map(|k| k.ticks.0).or(until)?;
    let before = known.iter().take(at).map(|k| k.ticks.1).next_back().unwrap_or(held.from.0);
    // late items are in no order of tick
    let (start, end) = (before.min(next), before.max(next));
    Some(DroppedSpan {
        span: TickSpan::new(Tick(start), Tick(end.max(start.saturating_add(1))))?,
        first: items.0,
        end: items.1,
        // what they took was counted in memory alone
        bytes: Bytes::new(0),
    })
}
