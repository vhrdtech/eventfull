//! The places of entries lost with bytes of the newest piece.
//!
//! An entry states its place, so entries lost before one that reads show as a gap. Of those lost behind the last block that
//! states a place nothing tells, and the next entry written would take the place of the first. An open to write passes over as
//! many places as the lost bytes could hold ([pass_over]): a reader then finds a gap there too.

use ww_tape::{Block, BlockKind, ByteSource, IndexEntry, ReadError, RecordTrack, Resumed, TapeReader, TrackNum};

use eventfull_core::EntryOwned;
use shrink_wrap::DeserializeShrinkWrapOwned;

use super::{ModelRead, PROJECT_TRACK};
use crate::describe::store_key;
use crate::error::{Refused, StoreError};
use crate::read::read_err;

/// Bytes an entry takes at least: its wall time and its open.
const ENTRY_BYTES_MIN: u64 = 16;

/// Have the model of `read`, the project whose newest piece file is `newest`, pass over the places of the entries that bytes
/// lost behind the last place told may have held.
///
/// Refused ([Refused::Hole]) where these bytes held an older end of the piece, which `resumed` went on past: the slots of
/// the model would be written as the whole state, without what the lost entries did. Of the piece only the first `kept` bytes
/// tell places: an end that the open itself placed behind them repeats older slots.
pub(super) fn pass_over<S: ByteSource>(read: &mut ModelRead, (resumed, kept): (&Resumed, u64), newest: S) -> Result<(), StoreError>
where
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let t = TapeReader::open(newest).map_err(read_err)?;
    let Some(piece) = t.pieces().len().checked_sub(1) else {
        return Ok(());
    };
    // what a damaged index lost is told once it was looked up
    let mut entries = t.entries(piece).map_err(read_err)?;
    entries.retain(|e| e.offset < kept);
    let mut lost = t.lost_stretches(piece).map_err(read_err)?;
    lost.retain(|l| l.blocks != Some(0));
    if lost.is_empty() && read.lost.damage.is_empty() {
        return Ok(());
    }
    let track = resumed.numbers.track(ww_tape::track_id(store_key(PROJECT_TRACK), []), [0; 32]);
    let told = Told::last(&t, (piece, entries), track)?;
    lost.retain(|l| l.start >= told.at);
    let offset = lost.iter().map(|l| l.start).chain(told.unread.iter().map(|l| l.0)).min();
    let hole = Refused::Hole { offset: offset.unwrap_or(told.at) };
    if resumed.lost_ends.iter().any(|l| l.blocks != Some(0) && l.bytes.end > told.at) {
        return Err(StoreError::Refused(hole));
    }
    let lens = lost.iter().map(|l| l.len).chain(told.unread.iter().map(|l| l.1));
    let may_be_lost = lens.fold(0_u64, |sum, len| sum.saturating_add(len.div_ceil(ENTRY_BYTES_MIN)));
    let to = read.model.next_place().max(told.next).saturating_add(may_be_lost);
    if read.model.check_place(to).is_err() {
        return Err(StoreError::Refused(hole));
    }
    read.model.pass_to(to);
    Ok(())
}

/// Whether a reader of the piece that `resumed` goes on in, the last of `newest`, stops before the end of what the writer kept
/// of it: behind an older end that was lost, with no index after it that leads there.
pub(super) fn ends_before<S: ByteSource>(resumed: &Resumed, newest: S) -> Result<bool, StoreError>
where
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let t = TapeReader::open(newest).map_err(read_err)?;
    Ok(t.pieces().last().is_some_and(|p| p.end.saturating_sub(p.start) < resumed.kept_bytes))
}

/// Have `resumed` tell of what `before` lost too: a resume right after an end reads nothing before that, and names no loss.
pub(super) fn take_losses(resumed: &mut Resumed, before: Resumed) {
    resumed.lost_ends.splice(0..0, before.lost_ends);
    resumed.lost_close = resumed.lost_close.take().or(before.lost_close);
    for track in before.items_unproven {
        if !resumed.items_unproven.contains(&track) {
            resumed.items_unproven.push(track);
        }
    }
}

/// The last block of a piece that states a place, by an entry of the project track or by the head slot.
#[derive(Default)]
struct Told {
    /// Its offset
    at: u64,
    /// The place after it
    next: u64,
    /// The offsets and lengths of the blocks of records behind it that don't read
    unread: Vec<(u64, u64)>,
}

impl Told {
    /// That of piece `piece` of `t`, which lists `entries` and whose project track is numbered `track`; at 0 when no block
    /// states a place.
    fn last<S: ByteSource>(
        t: &TapeReader<S>,
        (piece, mut entries): (usize, Vec<IndexEntry>),
        track: Option<TrackNum>,
    ) -> Result<Self, StoreError>
    where
        S::Error: std::error::Error + Send + Sync + 'static,
    {
        entries.retain(|e| matches!(e.kind, BlockKind::Records | BlockKind::KeyedPuts));
        entries.sort_unstable_by_key(|e| std::cmp::Reverse(e.offset));
        let mut told = Self::default();
        let mut bytes = Vec::new();
        for e in entries {
            let block = match t.read_block(piece, &e, &mut bytes) {
                Ok(block) if block.is_intact() => block,
                Ok(_) | Err(ReadError::Block { .. }) => {
                    told.unread.push((e.offset, u64::from(e.len)));
                    continue;
                }
                Err(e) => return Err(read_err(e)),
            };
            if let Some(next) = told_by(&block, track)? {
                (told.at, told.next) = (e.offset, next);
                break;
            }
        }
        Ok(told)
    }
}

/// The place after the newest entry that the records of `block` tell of.
fn told_by(block: &Block<'_>, track: Option<TrackNum>) -> Result<Option<u64>, StoreError> {
    let mut decoded = Vec::new();
    let block = block.decode(&mut decoded).map_err(StoreError::Block)?;
    let after = |r: ww_tape::Record<'_>| {
        let is_entry = matches!(r.track, RecordTrack::Data(n) if Some(n) == track);
        let entry = is_entry.then(|| EntryOwned::from_ww_bytes_owned(r.item).ok()).flatten();
        entry.and_then(|e| e.place?.checked_add(1)).or_else(|| super::state::head_applied(r.item))
    };
    Ok(block.records().filter_map(Result::ok).filter_map(after).max())
}

#[cfg(test)]
mod tests {
    use eventfull_core::{Actor, ActorId, CallOwned, EntryOwned, OpenId, PieceCutOwned};
    use eventfull_time::Tick;
    use shrink_wrap::prelude::*;

    /// The least entry, all its numbers 0 and its call without a field: lost bytes hold no more entries than are passed over.
    #[test]
    fn no_entry_is_shorter_than_the_least_counted() {
        let entry = EntryOwned {
            wall: Tick(0),
            actor: Actor { id: ActorId(0), session: 0 },
            open: OpenId(0),
            call: CallOwned::PieceCut(PieceCutOwned { label: None }),
            inverse: Vec::new(),
            place: None,
            clocks: Vec::new(),
        };
        let bytes = entry.to_ww_bytes_owned().expect("encoded");
        assert!(bytes.len() as u64 >= super::ENTRY_BYTES_MIN, "{} bytes", bytes.len());
    }
}
