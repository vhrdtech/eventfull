//! The summary trees of a piece a stopped writer left without its end (CORE-269).
//!
//! The last summary blocks of a run are placed at a cut or at the project's close, not at the run's: a cut for each run
//! would start a piece, with every definition in it again. Until then only the writer holds them, and a kill loses them. The next
//! writer reads the chunks of the piece back before its first write and makes their trees again, but only those of tracks it
//! holds the definition of ([TapeMux::resume]). An open to write takes the unclosed runs' tracks again one run after another, and
//! those of closed runs never. So it first has the writer hold the definitions of every summarised track with chunks in the
//! piece, as the writer before it did. Nothing is written for that, and nothing is read where the piece has its end.
//!
//! Left out are the tracks whose writer made no tree:
//! - those of a backfill run, whose chunks may overlap ([StoreNote::Backfill]);
//! - an events track whose chunks here are copies of older ones, which a gather wrote ([super::together]): the piece they come
//!   from holds their tree;
//! - banks of digital signals, over which this writer keeps no tree;
//! - those of no run.
//!
//! The summary blocks of a series are as large as a run's by default ([PROJECT_SUMMARY_BLOCK_BYTES_MAX]): the first write makes the trees again,
//! before a run taken again says its own size. A tree the piece kept blocks of goes on in their size.
//!
//! What doesn't read is left out too: such a track lacks its last summary blocks, and keeps its items.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{RunId, StoreNote};
use exact_units::Bytes;
use shrink_wrap::{DeserializeShrinkWrap, DeserializeShrinkWrapOwned};
use ww_tape::{
    BlockKind, ByteSource, ClockDef, ClockMap, ClockNum, ClockOrigin, Definitions, Describe, DescribeOwned, MapSegment, OwnerId, Resumed,
    Slot, TapeReader, TrackNum,
};
use ww_tape_mux::{MuxError, TapeMux};

use super::gather::{in_blocks, units};
use super::memory::MemoryBound;
use crate::describe::run_described_by;
use crate::error::StoreError;
use crate::kinds::{has_tree, is_chunk};
use crate::read::read_err;
use crate::sink::{RunTapes, SinkError};
use crate::write::{PROJECT_SUMMARY_BLOCK_BYTES_MAX, summary_blocks};

/// Have `mux`, just resumed as `resumed` says, hold the definitions of the summarised tracks with chunks in the piece it goes
/// on in, the last of `src`; see the [module docs](self).
pub(super) fn hold_definitions<S: ByteSource>(mux: &TapeMux<RunTapes>, resumed: &Resumed, bound: Option<MemoryBound>, src: S) {
    let blocks = summary_blocks(PROJECT_SUMMARY_BLOCK_BYTES_MAX, bound);
    let held = Torn::read(resumed, src).map(|torn| torn.hold(mux, blocks));
    debug_assert!(!matches!(held, Some(Err(_))), "the definitions of a piece are held as they were: {held:?}");
}

/// Have `mux`, just resumed as `resumed` says on a copy of the piece `src`, hold the definitions of `tracks` too, each under its
/// number there: they get chunks next. False when one is not held so.
pub(super) fn hold_tracks<S: ByteSource>(
    mux: &TapeMux<RunTapes>,
    (resumed, bound): (&Resumed, MemoryBound),
    src: &S,
    tracks: &[TrackNum],
) -> Result<bool, StoreError> {
    let blocks = summary_blocks(PROJECT_SUMMARY_BLOCK_BYTES_MAX, Some(bound));
    let Some(mut held) = Torn::of(resumed, src) else {
        return Ok(false);
    };
    held.tracks.extend(tracks);
    held.hold(mux, blocks).map_err(StoreError::Mux)
}

/// Whether the piece `resumed` tells of was left without its end and holds chunks with a summary tree written after its last one.
pub(super) fn is_torn(resumed: &Resumed) -> bool {
    resumed.entries.iter().any(|e| has_tree(e.kind))
}

/// Whether the piece `resumed` tells of was left without its end before any data: what its cut carried may be torn.
pub(super) fn may_lack_slots(resumed: &Resumed) -> bool {
    resumed.after_close.is_none() && resumed.entries.iter().all(|e| !is_chunk(e.kind) && e.kind != BlockKind::Records)
}

/// Whether the last piece of `src` holds chunks with a summary tree written after its last end: their last summary blocks are not in it.
pub(super) fn lacks_end<S: ByteSource>(src: S) -> Result<bool, StoreError>
where
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let t = TapeReader::open(src).map_err(read_err)?;
    let Some(last) = t.pieces().len().checked_sub(1) else {
        return Ok(false);
    };
    let ended = t.pieces().get(last).and_then(|p| p.close_offset);
    let is_after = |offset: u64| ended.is_none_or(|end| offset > end);
    Ok(t.entries(last).map_err(read_err)?.iter().any(|e| has_tree(e.kind) && is_after(e.offset)))
}

/// The definitions of a piece left without its end, and its summarised tracks.
struct Torn {
    defs: Definitions,
    tracks: BTreeSet<TrackNum>,
}

impl Torn {
    /// Of the last piece of `src`. None where it has its end, or its definitions don't read.
    fn read<S: ByteSource>(resumed: &Resumed, src: S) -> Option<Self> {
        if is_torn(resumed) { Self::of(resumed, src) } else { None }
    }

    /// Of the last piece of `src`, with its end or not. None where its definitions don't read.
    fn of<S: ByteSource>(resumed: &Resumed, src: S) -> Option<Self> {
        // some number may be another track's now
        if resumed.numbers_unread > 0 {
            return None;
        }
        let t = TapeReader::open(src).ok()?;
        let piece = t.pieces().len().checked_sub(1)?;
        let at = t.definitions_at(piece, u64::MAX).ok()?;
        if !at.is_whole() {
            return None;
        }
        let (_, starts) = t.head(piece).ok()?.head.as_ref()?;
        let next: BTreeMap<u32, u64> = starts.iter().map(|s| (s.track_number.get(), s.next_item.get())).collect();
        let is_copy = |number: u32, first: u64| next.get(&number).is_some_and(|next| first < *next);
        let mut with_chunks = BTreeSet::new();
        let mut copied = BTreeSet::new();
        for e in resumed.entries.iter().filter(|e| has_tree(e.kind)) {
            with_chunks.insert(e.number);
            if e.kind == BlockKind::Events && is_copy(e.number, e.first_item.get()) {
                copied.insert(e.number);
            }
        }
        let items: BTreeMap<Slot, Vec<u8>> = at.items.into_iter().map(|(slot, s)| (slot, s.item)).collect();
        let ordered = ordered_runs(items.values());
        let mut defs = Definitions::new();
        for block in in_blocks(units(items)) {
            defs.take_items(block.iter().map(Vec::as_slice)).ok()?;
        }
        let is_summarised = |number: &TrackNum| {
            let def = defs.get(&Slot::Track { number: *number }).map(Describe::from_ww_bytes);
            let Some(Ok(Describe::Track(def))) = def else { return false };
            RunId::from_tape(&OwnerId(def.owner)).is_some_and(|run| ordered.contains(&run))
                && def.series().is_none_or(|s| s.summaries.is_some())
        };
        let numbers = with_chunks.difference(&copied).filter_map(|n| TrackNum::try_new(*n));
        let tracks: BTreeSet<TrackNum> = numbers.filter(is_summarised).collect();
        Some(Self { defs, tracks })
    }

    /// Have `mux` hold them, each under its number in the piece, the summary blocks of series, not of grids, within `blocks`.
    /// False when one got another number than it has: the rest are not held.
    fn hold(&self, mux: &TapeMux<RunTapes>, blocks: Bytes<u32>) -> Result<bool, MuxError<SinkError>> {
        let needed: BTreeSet<Slot> = self.tracks.iter().flat_map(|t| self.defs.needs(*t)).collect();
        let decoded: Vec<Describe<'_>> = needed.iter().filter_map(|slot| Describe::from_ww_bytes(self.defs.get(slot)?).ok()).collect();
        let (mut maps, mut others, mut epochs) = (Vec::new(), Vec::new(), Vec::new());
        let mut held = BTreeSet::new();
        for d in &decoded {
            match d {
                Describe::Clock(c) if matches!(c.origin, ClockOrigin::Epoch) => epochs.push(c),
                Describe::Clock(c) => {
                    if mux.define_clock(c.spec())? != c.number {
                        return Ok(false);
                    }
                    held.insert(c.number);
                }
                Describe::Map(m) => maps.push(m.clone()),
                Describe::Track(_) => {}
                _ => others.push(d.clone()),
            }
        }
        if !hold_epochs(mux, epochs, &maps, held)? {
            return Ok(false);
        }
        others.extend(maps.into_iter().map(Describe::Map));
        mux.define_all(&others)?;
        for d in &decoded {
            if let Describe::Track(t) = d {
                let number = mux.define_track(t.spec())?;
                if number != t.number {
                    return Ok(false);
                }
                if t.series().is_some_and(|s| s.axes.is_empty()) {
                    mux.set_summary_block_bytes(number, crate::write::by_level(blocks))?;
                }
            }
        }
        Ok(true)
    }
}

/// Have `mux` hold the epoch clocks `epochs`, each with its maps of `maps`, after the clocks those lead to, `held` being held
/// already. False when one got another number than it has.
fn hold_epochs(
    mux: &TapeMux<RunTapes>,
    mut epochs: Vec<&ClockDef<'_>>,
    maps: &[ClockMap<'_>],
    mut held: BTreeSet<ClockNum>,
) -> Result<bool, MuxError<SinkError>> {
    while let Some(at) = epochs.iter().position(|c| maps_of(maps, c.number).all(|m| held.contains(&m.to))) {
        let clock = epochs.swap_remove(at);
        let segments: Vec<(ClockNum, Vec<MapSegment>)> = maps_of(maps, clock.number)
            .map(|m| (m.to, m.segments.iter().filter_map(Result::ok).collect()))
            .collect();
        let to: Vec<(ClockNum, &[MapSegment])> = segments.iter().map(|(to, s)| (*to, s.as_slice())).collect();
        if mux.define_clock_with_maps(clock.spec(), &to)? != clock.number {
            return Ok(false);
        }
        held.insert(clock.number);
    }
    Ok(true)
}

/// The maps of `maps` from clock `from`.
fn maps_of<'a, 'd>(maps: &'a [ClockMap<'d>], from: ClockNum) -> impl Iterator<Item = &'a ClockMap<'d>> {
    maps.iter().filter(move |m| m.from == from)
}

/// The runs that the describe items among `definitions` tell of, but the backfill runs.
fn ordered_runs<'a>(definitions: impl Iterator<Item = &'a Vec<u8>>) -> BTreeSet<RunId> {
    let mut backfill = BTreeMap::new();
    for d in definitions {
        if let Ok(DescribeOwned::Item(item)) = DescribeOwned::from_ww_bytes_owned(d)
            && let Some(run) = run_described_by(&item)
        {
            *backfill.entry(run.id).or_insert(false) |= run.notes.iter().any(|n| matches!(n, StoreNote::Backfill { .. }));
        }
    }
    backfill.into_iter().filter(|(_, is)| !is).map(|(run, _)| run).collect()
}
