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
//! [SpanCheck::NotRead], one whose checkpoints went with the run's removed pieces [SpanCheck::LineageGone], and what
//! the run read after its last checkpoint is [ReaderCheck::after]. Nothing is decided from a check: a stale read is
//! reported ([StaleRead]), never acted on.

use std::collections::BTreeMap;

use eventfull_core::{InputCheckpoint, LineageOff, OpenRead, RangeHashed, RunId, TrackId, Unfolded};
use ww_tape::TapeReader;
use ww_tape::piece::TrackHash;

use crate::error::StoreError;
use crate::input::{ReaderLineage, ReadsAfter, RunLineage, run_lineage};
use crate::read::{ChainReader, ChunkChecks, read_err};
use crate::sources::PieceSources;

/// What the source holds over a checkpoint's range, against the checkpoint's hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanCheck {
    /// Equal to the unit hashes the source's index states: the source writer's statement, not proven.
    StatedEqual,
    /// Equal, and every chunk's unit hash proven from its bytes: its piece verified whole, or the chunk read and hashed.
    ProvenEqual,
    /// The source holds other chunks over the range, or not all of them; `proven` when every unit hash compared was
    /// proven from its bytes.
    Changed { proven: bool },
    /// The source's pieces holding the range were removed from the head of its chain: known gone, not changed.
    SourceGone,
    /// A source piece holding the range doesn't verify ([ChunkChecks::Strict]), or the source's reads met damage
    /// where the range lies: neither equal nor changed can be said.
    Damaged,
    /// The source's pieces don't fold over the range, and why.
    SourceUnfolded(Unfolded),
    /// The checkpoint has no hash, and why: its writer met what it couldn't vouch for.
    NotFolded(Unfolded),
    /// The checkpoint's hash is of a kind this build doesn't know.
    OtherHash,
    /// The range lies between two checkpoints: the run didn't read it.
    NotRead,
    /// The range's checkpoints went with pieces of the run's own chain, removed from its head.
    LineageGone,
    /// No run of the store claims the source run's id: the source is not here.
    Unresolved,
    /// Several runs claim the source run's id; none is picked.
    Ambiguous { claimants: Vec<RunId> },
    /// The source track carries an owner (`owner`, a ww_tape file of another kind): a checkpoint names a track by
    /// run and id alone, so which track it means there is not known.
    ForeignOwner { owner: [u8; 32] },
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
    /// Each reader checked, in the order the run opened them; `lost` the readers whose every checkpoint went with
    /// the run's removed pieces.
    Checked { readers: Vec<ReaderCheck>, lost: Vec<u32> },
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
        RunLineage::Kept(readers) => readers,
    };
    let head_cut = lineage.report().head_cut;
    let mut out = Vec::with_capacity(readers.len());
    let mut lost = Vec::new();
    for r in readers {
        if r.checkpoints.is_empty() {
            lost.push(r.reader);
            continue;
        }
        let (spans, stale) = walk(&r, head_cut, |c, hash| source(c, hash, checks))?;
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
    Ok(LineageCheck::Checked { readers: out, lost })
}

/// The ranges of reader `r`'s checkpoints from item 0, each checked by `source` where it has a hash, and its stale
/// reads; `head_cut` when the run's chain lost its first pieces.
fn walk(
    r: &ReaderLineage,
    head_cut: bool,
    mut source: impl FnMut(&InputCheckpoint, TrackHash) -> Result<SpanCheck, StoreError>,
) -> Result<(Vec<SpanVerdict>, Vec<StaleRead>), StoreError> {
    let verdict = |first, end, check| SpanVerdict { run: r.run, track: r.track, first, end, check };
    let mut spans = Vec::new();
    let mut stale = Vec::new();
    let mut at = 0u64;
    let mut tail_before: Option<(u64, OpenRead)> = None;
    for (i, c) in r.checkpoints.iter().enumerate() {
        if c.first > at {
            let gap = if i == 0 && head_cut {
                SpanCheck::LineageGone
            } else {
                SpanCheck::NotRead
            };
            spans.push(verdict(at, c.first, gap));
        }
        if c.end > c.first {
            let check = match c.hash {
                RangeHashed::Folded { hash, .. } => source(c, TrackHash(hash))?,
                RangeHashed::NotFolded { why } => SpanCheck::NotFolded(why),
                RangeHashed::Unknown(_) => SpanCheck::OtherHash,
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

/// What was proven of one source run's pieces, kept between the checks of its ranges.
#[derive(Debug, Default)]
pub struct SourceProofs {
    /// By piece of the chain ([ChainReader::pieces]), whether it verifies
    verified: BTreeMap<usize, bool>,
}

/// Check items `first..end` of track `track` in the source chain `chain`, whole chunks, against `hash`, their fold
/// from [TrackHash::START] as a checkpoint states it; `proofs` keeps what was verified of the chain's pieces.
pub fn check_span<P: PieceSources + Sync>(
    chain: &ChainReader<P>,
    track: TrackId,
    items: core::ops::Range<u64>,
    hash: TrackHash,
    checks: ChunkChecks,
    proofs: &mut SourceProofs,
) -> Result<SpanCheck, StoreError> {
    if let Some(owner) = chain
        .described()
        .tracks
        .values()
        .find(|d| crate::describe::track_def_id(d) == track)
        .map(|d| d.owner)
        && owner != [0; 32]
    {
        return Ok(SpanCheck::ForeignOwner { owner });
    }
    let all = chain.chunks(track);
    let lo = all.partition_point(|k| k.first_item.saturating_add(k.count) <= items.start);
    let hi = all.partition_point(|k| k.first_item < items.end);
    let chunks = all.get(lo..hi).unwrap_or_default();
    let covers = chunks.first().is_some_and(|k| k.first_item <= items.start)
        && chunks.last().is_some_and(|k| k.first_item.saturating_add(k.count) >= items.end);
    if !covers {
        let before_all = lo == 0 && chunks.first().is_none_or(|k| k.first_item > items.start);
        return Ok(if before_all && chain.report().head_cut {
            SpanCheck::SourceGone
        } else if !chain.damage().is_empty() || !chain.unread().is_empty() {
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
        let src = chain.sources().open(source_of(chain, first.piece))?;
        let tape = TapeReader::open(&*src).map_err(read_err)?;
        let want = first.first_item..last.first_item.saturating_add(last.count);
        let r = match tape.range_hash(track.0, ww_tape::OwnerId([0; 32]), want.clone(), folded) {
            Err(ww_tape::ReadError::Source(e)) => return Err(read_err(ww_tape::ReadError::Source(e))),
            Err(_) => return Ok(SpanCheck::SourceUnfolded(Unfolded::Unreadable)),
            Ok(r) if r.skipped != 0 => return Ok(SpanCheck::SourceUnfolded(Unfolded::Skipped { bytes: r.skipped })),
            Ok(r) if r.headless != 0 => return Ok(SpanCheck::SourceUnfolded(Unfolded::Headless { pieces: r.headless })),
            Ok(r) if r.items != want => return Ok(SpanCheck::SourceUnfolded(Unfolded::Unreadable)),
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
            match verified(chain, &tape, p, proofs)? {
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

/// The source of piece `i` of the chain.
fn source_of<P: PieceSources>(chain: &ChainReader<P>, i: usize) -> usize {
    chain.pieces().get(i).expect("chunks name pieces of their chain").source
}

/// Whether piece `i` of the chain, read by `tape`, verifies whole; None for a piece without its finish.
fn verified<P: PieceSources, S: ww_tape::ByteSource<Error: core::fmt::Debug + Send + Sync + 'static>>(
    chain: &ChainReader<P>,
    tape: &TapeReader<S>,
    i: usize,
    proofs: &mut SourceProofs,
) -> Result<Option<bool>, StoreError> {
    if chain.piece_info(i).is_none_or(|p| p.finish.is_none()) {
        return Ok(None);
    }
    if let Some(v) = proofs.verified.get(&i) {
        return Ok(Some(*v));
    }
    let at = chain.pieces().get(i).expect("a piece of the chain").piece;
    let v = match tape.verify(at) {
        Ok(v) => v,
        Err(ww_tape::ReadError::Source(e)) => return Err(read_err(ww_tape::ReadError::Source(e))),
        Err(_) => false,
    };
    proofs.verified.insert(i, v);
    Ok(Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn walked(checkpoints: Vec<InputCheckpoint>, head_cut: bool) -> (Vec<(u64, u64, SpanCheck)>, Vec<StaleRead>) {
        let r = ReaderLineage {
            run: RunId { record: [1; 16], nonce: 0 },
            track: TrackId(7),
            reader: 0,
            checkpoints,
            covered: 0,
            tail: None,
            after: ReadsAfter::Unknown,
        };
        let (spans, stale) = walk(&r, head_cut, |_, _| Ok(SpanCheck::StatedEqual)).expect("walk");
        (spans.into_iter().map(|s| (s.first, s.end, s.check)).collect(), stale)
    }

    /// Ranges between checkpoints are not read, ranges before the first one lost with the run's head pieces are
    /// lineage gone, a checkpoint without a hash says why, and late items among a tail read before make it stale.
    #[test]
    fn a_walk_names_every_range_from_0_and_the_stale_reads() {
        let folded = RangeHashed::Folded { hash: [2; 32], stated: 1, read: 0 };
        let tail = OpenRead { count: 5, last_start: 100 };
        let cps = vec![
            checkpoint(0, 16, folded, Some(tail), 0),
            checkpoint(16, 32, folded, None, 2),
            checkpoint(48, 64, RangeHashed::NotFolded { why: Unfolded::Skipped { bytes: 3 } }, None, 0),
            checkpoint(64, 64, folded, None, 0),
        ];
        let (spans, stale) = walked(cps.clone(), false);
        assert_eq!(
            spans,
            [
                (0, 16, SpanCheck::StatedEqual),
                (16, 32, SpanCheck::StatedEqual),
                (32, 48, SpanCheck::NotRead),
                (48, 64, SpanCheck::NotFolded(Unfolded::Skipped { bytes: 3 })),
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
        let (spans, _) = walked(cps.iter().skip(1).cloned().collect(), true);
        assert_eq!(spans.first(), Some(&(0, 16, SpanCheck::LineageGone)));
        assert_eq!(spans.get(2), Some(&(32, 48, SpanCheck::NotRead)), "only before the first checkpoint left");
        let (spans, _) = walked(cps.iter().skip(1).cloned().collect(), false);
        assert_eq!(spans.first(), Some(&(0, 16, SpanCheck::NotRead)), "a whole chain: the run didn't read it");
    }
}
