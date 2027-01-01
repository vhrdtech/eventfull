//! A run's lineage checked against its sources: per reader, each checkpoint's range of source items compared with what
//! the source holds there now, and the ranges the lineage can't speak for.
//!
//! A checkpoint's hash is the fold of its whole chunks' unit hashes ([InputCheckpoint]). The source's chunks of the
//! range are folded the same way ([TapeReader::range_hash]) and compared. With [ChunkChecks::Overview] the fold takes
//! the unit hashes the source's index states: equal is [SpanCheck::StatedEqual], the source writer's statement, never
//! proven. With [ChunkChecks::Strict] every finished source piece holding the range is verified whole first
//! ([TapeReader::verify]), and a piece still written has its chunks read and hashed: equal is
//! [SpanCheck::ProvenEqual]. A fold that read and hashed every chunk is proven with either.
//!
//! A range is checked only where the run's lineage names it: a range between two checkpoints is
//! [Unchecked::NotRead], one whose checkpoints went with the run's removed pieces [Unchecked::LineageGone], one
//! across lineage items that don't read [Unchecked::LineageDamaged], and what the run read after its last checkpoint
//! is [ReaderCheck::after]. Nothing is decided from a check: a stale read is reported ([StaleRead]), never acted on.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{InputCheckpoint, LineageOff, OpenRead, RangeHashed, RunId, TrackId, Unfolded};
use ww_tape::TapeReader;
use ww_tape::piece::TrackHash;

use crate::error::StoreError;
use crate::input::{LineageFault, ReaderLineage, ReadsAfter, RunLineage, run_lineage};
use crate::read::{ChainReader, ChunkChecks, read_err};
use crate::sources::PieceSources;

/// What the source holds over a checkpoint's range, against the checkpoint's hash. The two equal answers are apart:
/// only [SpanCheck::ProvenEqual] rests on the source's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanCheck {
    /// Equal to the unit hashes the source's index states: the source writer's statement, not proven.
    StatedEqual,
    /// Equal, and every chunk's unit hash proven from its bytes: its piece verified whole, or the chunk read and hashed.
    ProvenEqual,
    /// The source holds other chunks over the range, or not all of them; `proven` when every unit hash compared was
    /// proven from its bytes.
    Changed { proven: bool },
    /// A source piece holding the range doesn't verify ([ChunkChecks::Strict]), or the source's reads met damage
    /// where the range lies: neither equal nor changed can be said.
    Damaged,
    /// The source's pieces don't fold over the range, and why.
    SourceUnfolded(Unfolded),
    /// The source isn't here to compare with, and why.
    Absent(Absent),
    /// The range isn't compared, and why.
    Unchecked(Unchecked),
}

/// Why a range's source isn't here to compare with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Absent {
    /// The store knew the source, and it is gone.
    Gone(Gone),
    /// No run of the project claims the source run's id: the source is not here, a run the project never held.
    Unresolved,
    /// Several runs claim the source run's id; none is picked. `claimants` lists at most
    /// [CLAIMANTS_LISTED_MAX](crate::claims::CLAIMANTS_LISTED_MAX) of them, `count` says how many.
    Ambiguous { claimants: Vec<RunId>, count: usize },
    /// The source track carries an owner (`owner`, a ww_tape file of another kind): a checkpoint names a track by
    /// run and id alone, so which track it means there is not known.
    ForeignOwner { owner: [u8; 32] },
}

/// How a source the store knew went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    /// Its pieces holding the range were removed from the head of its chain.
    HeadPieces,
    /// A keep rule let go of pieces holding a part of the range (CORE-277).
    KeepRule,
    /// The whole run: hidden in the project, or with `removed`, its bytes removed by a compact or a prune.
    Run { removed: bool },
}

/// Why a range isn't compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unchecked {
    /// The range lies between two checkpoints: the run didn't read it.
    NotRead,
    /// The range's checkpoints went with pieces of the run's own chain, removed from its head.
    LineageGone,
    /// Lineage items in this stretch of the lineage track (by ordinal) don't read: the range's checkpoints may be
    /// among them.
    LineageDamaged { items: core::ops::Range<u64> },
    /// The checkpoint's hash is of a kind this build doesn't know.
    OtherHash,
}

/// A range of a source track's items, by ordinal, and what its check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanVerdict {
    /// The source run as the checkpoint names it.
    pub run: RunId,
    pub track: TrackId,
    pub first: u64,
    pub end: u64,
    pub check: SpanCheck,
}

/// Reads past the source's final items that late items went in among: the items read had other ordinals than the
/// source gives them now. Reported, never acted on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleRead {
    pub run: RunId,
    pub track: TrackId,
    /// The ordinals the reader saw: from the end of the chunks hashed before, as many as it read past them.
    pub first: u64,
    pub end: u64,
    /// The start of the last item it read there.
    pub last_start: i64,
    /// The late items found among them.
    pub late: u64,
}

/// One reader's lineage checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderCheck {
    /// The source run as the reader's checkpoints name it.
    pub run: RunId,
    pub track: TrackId,
    pub reader: u32,
    /// From item 0 to [Self::covered], one range after the other.
    pub spans: Vec<SpanVerdict>,
    /// The end of the whole chunks the checkpoints name.
    pub covered: u64,
    /// Read past [Self::covered] and never hashed.
    pub tail: Option<OpenRead>,
    /// What the run read after its last checkpoint.
    pub after: ReadsAfter,
    pub stale: Vec<StaleRead>,
}

/// A run's lineage checked against its sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineageCheck {
    /// The run opened no input.
    NoInputs,
    /// The run read inputs and kept no lineage: what it read is not known, never taken as verified.
    NotKept(LineageOff),
    /// Each reader checked, in the order the run opened them; `lost` the readers with no checkpoint that reads;
    /// `faults` the stretches of the lineage track that don't read, whichever readers they held.
    Checked {
        readers: Vec<ReaderCheck>,
        lost: Vec<u32>,
        faults: Vec<LineageFault>,
    },
}

/// Check the lineage of the run whose events chain is `lineage`: each checkpoint with a hash goes to `source` with
/// that hash, which checks it against the source run ([check_span]).
pub fn check_lineage<P: PieceSources + Sync>(
    lineage: &ChainReader<P>,
    checks: ChunkChecks,
    mut source: impl FnMut(&InputCheckpoint, TrackHash, ChunkChecks) -> Result<SpanCheck, StoreError>,
) -> Result<LineageCheck, StoreError> {
    let readers = match run_lineage(lineage)? {
        RunLineage::NoInputs => return Ok(LineageCheck::NoInputs),
        RunLineage::NotKept(off) => return Ok(LineageCheck::NotKept(off)),
        RunLineage::Kept { readers, faults } => (readers, faults),
    };
    let (readers, faults) = readers;
    let head_cut = lineage.report().head_cut;
    let mut out = Vec::with_capacity(readers.len());
    let mut lost = Vec::new();
    for r in readers {
        if r.checkpoints.is_empty() {
            lost.push(r.reader);
            continue;
        }
        let (spans, stale) = walk(&r, head_cut, &faults, |c, hash| source(c, hash, checks))?;
        out.push(ReaderCheck {
            run: r.run,
            track: r.track,
            reader: r.reader,
            spans,
            covered: r.covered,
            tail: r.tail,
            after: r.after,
            stale,
        });
    }
    Ok(LineageCheck::Checked { readers: out, lost, faults })
}

/// The ranges of reader `r`'s checkpoints from item 0, each checked by `source` where it has a hash, and its stale
/// reads; `head_cut` when the run's chain lost its first pieces, `faults` the lineage items that don't read.
fn walk(
    r: &ReaderLineage,
    head_cut: bool,
    faults: &[LineageFault],
    mut source: impl FnMut(&InputCheckpoint, TrackHash) -> Result<SpanCheck, StoreError>,
) -> Result<(Vec<SpanVerdict>, Vec<StaleRead>), StoreError> {
    let verdict = |first, end, check| SpanVerdict { run: r.run, track: r.track, first, end, check };
    let mut spans = Vec::new();
    let mut stale = Vec::new();
    let mut at = 0u64;
    let mut tail_before: Option<(u64, OpenRead)> = None;
    let mut ordinal_before: Option<u64> = None;
    for (c, ordinal) in r.checkpoints.iter().zip(&r.ordinals) {
        if c.first > at {
            // a checkpoint of the gap may be in lineage items that don't read, between this one and the one before
            let fault = faults.iter().find(|f| f.items.start < *ordinal && ordinal_before.is_none_or(|b| f.items.end > b));
            let gap = match fault {
                Some(f) => Unchecked::LineageDamaged { items: f.items.clone() },
                None if ordinal_before.is_none() && head_cut => Unchecked::LineageGone,
                None => Unchecked::NotRead,
            };
            spans.push(verdict(at, c.first, SpanCheck::Unchecked(gap)));
        }
        ordinal_before = Some(*ordinal);
        if c.end > c.first {
            let check = match c.hash {
                RangeHashed::Folded { hash, .. } => source(c, TrackHash(hash))?,
                RangeHashed::Unknown(_) => SpanCheck::Unchecked(Unchecked::OtherHash),
            };
            spans.push(verdict(c.first, c.end, check));
        }
        if c.late > 0
            && let Some((first, t)) = tail_before
        {
            stale.push(StaleRead {
                run: r.run,
                track: r.track,
                first,
                end: first.saturating_add(t.count),
                last_start: t.last_start,
                late: c.late,
            });
        }
        tail_before = c.tail.map(|t| (c.end, t));
        at = at.max(c.end);
    }
    Ok((spans, stale))
}

/// Most sources of one source run whose tapes a [SourceProofs] keeps open: checks go forward through the source, so
/// the lowest is let go first.
pub const TAPES_KEPT_MAX: usize = 8;

/// What was proven of one source run's pieces, and its sources opened, kept between the checks of its ranges: each
/// source's index is read once per [SourceProofs], not once per range.
pub struct SourceProofs<S: ww_tape::ByteSource + ?Sized> {
    /// By piece of the chain ([ChainReader::pieces]), whether it verifies
    verified: BTreeMap<usize, bool>,
    /// By source of the chain, its tape
    tapes: BTreeMap<usize, TapeReader<Shared<S>>>,
    /// By source of the chain and track id, the unit hashes its final indexes state, by first item; None where one
    /// doesn't state them all
    units: BTreeMap<(usize, u64), Option<Vec<Stated>>>,
}

/// One chunk as a source's index states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stated {
    first: u64,
    end: u64,
    unit: ww_tape::piece::UnitHash,
}

impl<S: ww_tape::ByteSource + ?Sized> Default for SourceProofs<S> {
    fn default() -> Self {
        Self {
            verified: BTreeMap::new(),
            tapes: BTreeMap::new(),
            units: BTreeMap::new(),
        }
    }
}

impl<S: ww_tape::ByteSource + ?Sized> core::fmt::Debug for SourceProofs<S> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SourceProofs")
            .field("verified", &self.verified)
            .field("tapes", &self.tapes.len())
            .finish_non_exhaustive()
    }
}

/// A source held open while its tape is kept.
struct Shared<S: ?Sized>(Arc<S>);

impl<S: ww_tape::ByteSource + ?Sized> ww_tape::ByteSource for Shared<S> {
    type Error = S::Error;

    fn size(&self) -> Result<u64, S::Error> {
        self.0.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), S::Error> {
        self.0.read_at(offset, buf)
    }
}

/// Check items `first..end` of track `track` in the source chain `chain`, whole chunks, against `hash`, their fold from
/// [TrackHash::START] as a checkpoint states it.
///
/// `proofs` keeps what was verified of the chain's pieces.
pub fn check_span<P: PieceSources + Sync>(
    chain: &ChainReader<P>,
    track: TrackId,
    items: core::ops::Range<u64>,
    hash: TrackHash,
    checks: ChunkChecks,
    proofs: &mut SourceProofs<P::Source>,
) -> Result<SpanCheck, StoreError> {
    if let Some(owner) = chain.described().others.get(&track).copied() {
        return Ok(SpanCheck::Absent(Absent::ForeignOwner { owner }));
    }
    // the chunks of the span alone: a series track's paged list is read by the pages that hold them
    let chunks = chain.chunks_in(track, items.clone())?;
    let covers = chunks.first().is_some_and(|k| k.first_item <= items.start)
        && chunks.last().is_some_and(|k| k.first_item.saturating_add(k.count) >= items.end);
    let whole = chunks
        .windows(2)
        .all(|w| matches!(w, [a, b] if a.first_item.saturating_add(a.count) >= b.first_item));
    if !covers || !whole {
        let before_all = chain.first_chunk(track)?.is_none_or(|k| k.first_item.saturating_add(k.count) > items.start)
            && chunks.first().is_none_or(|k| k.first_item > items.start);
        use ww_tape::piece::ChainLink;
        let report = chain.report();
        let broken = !chain.damage().is_empty()
            || !chain.unread().is_empty()
            || !report.strays.is_empty()
            || !report.links.iter().all(|l| matches!(l, ChainLink::Linked | ChainLink::Removed { .. }));
        return Ok(if !covers && before_all && report.head_cut {
            SpanCheck::Absent(Absent::Gone(Gone::HeadPieces))
        } else if chain.holes(track).part_of((items.start, items.end)).next().is_some() {
            SpanCheck::Absent(Absent::Gone(Gone::KeepRule))
        } else if broken {
            SpanCheck::Damaged
        } else {
            SpanCheck::Changed { proven: false }
        });
    }
    let mut folded = TrackHash::START;
    let mut proven = true;
    // the chunks of each source in turn: ww_tape folds the pieces one source holds
    for group in chunks.chunk_by(|a, b| source_of(chain, a.piece) == source_of(chain, b.piece)) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let at = source_of(chain, first.piece);
        let tape = match proofs.tapes.entry(at) {
            std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::btree_map::Entry::Vacant(_) => {
                let tape = TapeReader::open(Shared(chain.sources().open(at)?)).map_err(read_err)?;
                if proofs.tapes.len() >= TAPES_KEPT_MAX
                    && let Some((gone, _)) = proofs.tapes.pop_first()
                {
                    proofs.units.retain(|(s, _), _| *s != gone);
                }
                proofs.tapes.entry(at).or_insert(tape)
            }
        };
        let want = first.first_item..last.first_item.saturating_add(last.count);
        let units = match proofs.units.entry((at, track.0)) {
            std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::btree_map::Entry::Vacant(v) => v.insert(stated_units(tape, track)?),
        };
        // the units the index states, folded in memory: what range_hash folds from the index, without walking it
        // again for each range
        if let Some(units) = units.as_deref()
            && let Some(hash) = fold_stated(units, &want, folded)
        {
            folded = hash;
            if checks == ChunkChecks::Overview {
                proven = false;
                continue;
            }
            let mut pieces: Vec<usize> = group.iter().map(|k| k.piece).collect();
            pieces.dedup();
            for p in pieces {
                match verified(chain, tape, p, &mut proofs.verified)? {
                    Some(true) => {}
                    Some(false) => return Ok(SpanCheck::Damaged),
                    None => proven = false,
                }
            }
            continue;
        }
        let r = match tape.range_hash(
            ww_tape::TrackId::new(track.0),
            // a run in a project file: its tracks are its owner's; a lone chain's name none
            match chain.described().owner() {
                crate::describe::TrackOwner::Of(o) => o,
                _ => ww_tape::OwnerId([0; 32]),
            },
            ww_tape::ItemNum::new(want.start)..ww_tape::ItemNum::new(want.end),
            folded,
        ) {
            Err(ww_tape::ReadError::Source(e)) => return Err(read_err(ww_tape::ReadError::Source(e))),
            Err(_) => return Ok(SpanCheck::SourceUnfolded(Unfolded::Unreadable)),
            Ok(r) if r.skipped != 0 => return Ok(SpanCheck::SourceUnfolded(Unfolded::Skipped { bytes: r.skipped })),
            Ok(r) if r.headless != 0 => return Ok(SpanCheck::SourceUnfolded(Unfolded::Headless { pieces: r.headless })),
            Ok(r) if r.items.start.get() != want.start || r.items.end.get() != want.end => {
                return Ok(SpanCheck::SourceUnfolded(Unfolded::Unreadable));
            }
            Ok(r) => r,
        };
        folded = r.hash;
        if r.read == r.chunks {
            continue;
        }
        if checks == ChunkChecks::Overview {
            proven = false;
            continue;
        }
        let mut pieces: Vec<usize> = group.iter().map(|k| k.piece).collect();
        pieces.dedup();
        for p in pieces {
            match verified(chain, tape, p, &mut proofs.verified)? {
                Some(true) => {}
                Some(false) => return Ok(SpanCheck::Damaged),
                // still written: its chunks were read and hashed only where its index states no unit hash
                None => proven = false,
            }
        }
    }
    Ok(match (folded == hash, proven) {
        (true, true) => SpanCheck::ProvenEqual,
        (true, false) => SpanCheck::StatedEqual,
        (false, proven) => SpanCheck::Changed { proven },
    })
}

/// The chunks of track `track` whose unit hashes the final indexes of `tape`'s pieces state, by first item, a copy
/// of a chunk once; None when a piece has no final index, a chunk's entry states no unit hash, the track carries an
/// owner in a piece, or two entries of one first item differ: [TapeReader::range_hash] judges those.
fn stated_units<S: ww_tape::ByteSource<Error: core::fmt::Debug + Send + Sync + 'static>>(
    tape: &TapeReader<S>,
    track: TrackId,
) -> Result<Option<Vec<Stated>>, StoreError> {
    let mut out = Vec::new();
    for (i, p) in tape.pieces().iter().enumerate() {
        let head = tape.head(i).map_err(read_err)?;
        let owned = head
            .head
            .as_ref()
            .is_some_and(|(_, starts)| starts.iter().any(|t| t.track_id.get() == track.0 && t.owner.0 != [0; 32]));
        if p.close.is_none() || owned {
            return Ok(None);
        }
        let entries = match tape.track_entries(i, ww_tape::TrackId::new(track.0)) {
            Ok(e) => e,
            Err(ww_tape::ReadError::Source(e)) => return Err(read_err(ww_tape::ReadError::Source(e))),
            Err(_) => return Ok(None),
        };
        for e in entries.iter().filter(|e| crate::kinds::is_chunk(e.kind) && e.level == 0) {
            if e.unit.is_none() {
                return Ok(None);
            }
            out.push(Stated {
                first: e.first_item.get(),
                end: e.first_item.get().saturating_add(e.count),
                unit: e.unit,
            });
        }
    }
    out.sort_by_key(|s| s.first);
    out.dedup();
    if out.windows(2).any(|w| matches!(w, [a, b] if a.first == b.first || a.end > b.first)) {
        return Ok(None);
    }
    Ok(Some(out))
}

/// `from` folded over the stated units of the chunks that tile `want` exactly; None when they don't.
fn fold_stated(units: &[Stated], want: &core::ops::Range<u64>, from: TrackHash) -> Option<TrackHash> {
    let lo = units.partition_point(|s| s.first < want.start);
    let mut at = want.start;
    let mut hash = from;
    for s in units.get(lo..)? {
        if at == want.end {
            break;
        }
        if s.first != at {
            return None;
        }
        hash = hash.then(&s.unit);
        at = s.end;
    }
    (at == want.end && want.end > want.start).then_some(hash)
}

/// The source of piece `i` of the chain.
fn source_of<P: PieceSources>(chain: &ChainReader<P>, i: usize) -> usize {
    chain.pieces().get(i).expect("chunks name pieces of their chain").source
}

/// Whether piece `i` of the chain, read by `tape`, verifies whole; None for a piece without a close.
fn verified<P: PieceSources, S: ww_tape::ByteSource<Error: core::fmt::Debug + Send + Sync + 'static>>(
    chain: &ChainReader<P>,
    tape: &TapeReader<S>,
    i: usize,
    verified: &mut BTreeMap<usize, bool>,
) -> Result<Option<bool>, StoreError> {
    if chain.piece_info(i).is_none_or(|p| p.close.is_none()) {
        return Ok(None);
    }
    if let Some(v) = verified.get(&i) {
        return Ok(Some(*v));
    }
    let at = chain.pieces().get(i).expect("a piece of the chain").piece;
    let v = match tape.verify(at) {
        Ok(v) => v.holds,
        Err(ww_tape::ReadError::Source(e)) => return Err(read_err(ww_tape::ReadError::Source(e))),
        Err(_) => false,
    };
    verified.insert(i, v);
    Ok(Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::FaultKind;

    fn checkpoint(first: u64, end: u64, hash: RangeHashed, tail: Option<OpenRead>, late: u64) -> InputCheckpoint {
        InputCheckpoint {
            run: RunId { record: [1; 16], nonce: 0 },
            track: TrackId(7),
            reader: 0,
            first,
            end,
            hash,
            tail,
            past_final: true,
            late,
            source_late: 0,
            at_finish: false,
        }
    }

    /// The ranges `cps` give, each checkpoint `(ordinal, checkpoint)` in the lineage track.
    fn walked(cps: &[(u64, InputCheckpoint)], head_cut: bool, faults: &[LineageFault]) -> (Vec<(u64, u64, SpanCheck)>, Vec<StaleRead>) {
        let r = ReaderLineage {
            run: RunId { record: [1; 16], nonce: 0 },
            track: TrackId(7),
            reader: 0,
            checkpoints: cps.iter().map(|(_, c)| *c).collect(),
            ordinals: cps.iter().map(|(o, _)| *o).collect(),
            covered: 0,
            tail: None,
            after: ReadsAfter::Unknown,
        };
        let (spans, stale) = walk(&r, head_cut, faults, |_, _| Ok(SpanCheck::StatedEqual)).expect("walk");
        (spans.into_iter().map(|s| (s.first, s.end, s.check)).collect(), stale)
    }

    fn unchecked(why: Unchecked) -> SpanCheck {
        SpanCheck::Unchecked(why)
    }

    /// Ranges between checkpoints are not read, ranges before the first one lost with the run's head pieces are
    /// lineage gone, ranges across lineage items that don't read are lineage damaged, and late items among a tail
    /// read before make it stale.
    #[test]
    fn a_walk_names_every_range_from_0_and_the_stale_reads() {
        let folded = RangeHashed::Folded { hash: [2; 32], stated: 1, read: 0 };
        let tail = OpenRead { count: 5, last_start: 100 };
        let cps = [
            (0, checkpoint(0, 16, folded, Some(tail), 0)),
            (1, checkpoint(16, 32, folded, None, 2)),
            (2, checkpoint(48, 64, folded, None, 0)),
            (3, checkpoint(64, 64, folded, None, 0)),
        ];
        let (spans, stale) = walked(&cps, false, &[]);
        assert_eq!(
            spans,
            [
                (0, 16, SpanCheck::StatedEqual),
                (16, 32, SpanCheck::StatedEqual),
                (32, 48, unchecked(Unchecked::NotRead)),
                (48, 64, SpanCheck::StatedEqual),
            ],
            "an empty checkpoint names no range"
        );
        let want = StaleRead {
            run: RunId { record: [1; 16], nonce: 0 },
            track: TrackId(7),
            first: 16,
            end: 21,
            last_start: 100,
            late: 2,
        };
        assert_eq!(stale, [want]);
        let rest = &cps[1..];
        let (spans, _) = walked(rest, true, &[]);
        assert_eq!(spans.first(), Some(&(0, 16, unchecked(Unchecked::LineageGone))));
        assert_eq!(
            spans.get(2),
            Some(&(32, 48, unchecked(Unchecked::NotRead))),
            "only before the first checkpoint left"
        );
        let (spans, _) = walked(rest, false, &[]);
        assert_eq!(
            spans.first(),
            Some(&(0, 16, unchecked(Unchecked::NotRead))),
            "a whole chain: the run didn't read it"
        );
        // checkpoints 10 and 11 of the lineage track don't read: the gaps across them are lineage damaged
        let fault = LineageFault { items: 10..12, why: FaultKind::Missing };
        let spaced = [(5, cps[0].1), (9, cps[1].1), (13, cps[2].1)];
        let (spans, _) = walked(&spaced, true, core::slice::from_ref(&fault));
        assert_eq!(spans.get(2), Some(&(32, 48, unchecked(Unchecked::LineageDamaged { items: 10..12 }))));
        let (spans, _) = walked(&spaced[1..], true, core::slice::from_ref(&fault));
        assert_eq!(spans.first(), Some(&(0, 16, unchecked(Unchecked::LineageGone))), "the fault lies after it");
        let (spans, _) = walked(&spaced[2..], true, core::slice::from_ref(&fault));
        assert_eq!(
            spans.first(),
            Some(&(0, 48, unchecked(Unchecked::LineageDamaged { items: 10..12 }))),
            "damage before gone"
        );
    }

    /// A stated fold takes the chunks that tile the range exactly, from the hash given; any other range is left to
    /// ww_tape's own fold.
    #[test]
    fn a_stated_fold_takes_only_chunks_that_tile_the_range() {
        let unit = |n: u8| ww_tape::piece::UnitHash([n; 32]);
        let units = [
            Stated { first: 0, end: 4, unit: unit(1) },
            Stated { first: 4, end: 8, unit: unit(2) },
            Stated { first: 10, end: 12, unit: unit(3) },
        ];
        let from = TrackHash::START;
        assert_eq!(fold_stated(&units, &(0..8), from), Some(from.then(&unit(1)).then(&unit(2))));
        assert_eq!(fold_stated(&units, &(4..8), from), Some(from.then(&unit(2))));
        assert_eq!(fold_stated(&units, &(2..8), from), None, "not a chunk's first item");
        assert_eq!(fold_stated(&units, &(0..6), from), None, "not a chunk's end");
        assert_eq!(fold_stated(&units, &(4..12), from), None, "a gap");
        assert_eq!(fold_stated(&units, &(12..16), from), None, "no chunk");
        assert_eq!(fold_stated(&units, &(4..4), from), None, "empty");
    }
}
