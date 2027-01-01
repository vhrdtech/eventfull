//! The memory-only tracks of the runs of a project file ([SeriesChain::Memory](crate::SeriesChain::Memory)), CORE-157.
//!
//! Each is a chain of memory tapes, a piece each, that the project holds beside its file and never writes to it: no
//! entry, manifest or definition of the file names it. Readers in the process read it as a stream file of its run.
//! One [MemoryBound] covers the pieces of all of them: past it, the oldest finished pieces are dropped, whatever their
//! run, so the newest of each track stays readable. A chain whose every piece was dropped holds nothing readable;
//! its run lists the track no more. What each track lost is kept as its [Eviction]s, a hole for reads in the process:
//! no entry can name a track the file doesn't hold.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use eventfull_core::{Eviction, RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::ByteSource;
use ww_tape::sink::MemPieces;

use super::memory::{MEMORY_BYTES_MIN, MemoryBound, MemoryHeld, mem_err};
use crate::error::{Refused, StoreError};
use crate::write::WallClock;

/// Default bound of a project's memory-only tracks ([ProjectFile::memory_tracks_bound](crate::ProjectFile::memory_tracks_bound)): 256 MiB.
pub const MEMORY_TRACKS_BYTES_DEFAULT: u64 = 256 << 20;

/// A memory-only track: its chain's pieces, by run and track.
type Key = (RunId, TrackId);

/// The memory-only tracks of a project's runs and their bound.
pub(crate) struct MemoryTracks {
    bound: MemoryBound,
    /// When a drop happened
    wall: WallClock,
    chains: BTreeMap<Key, MemoryTrack>,
    /// The finished pieces held, oldest first: their chain, seq and bytes
    finished: VecDeque<(Key, u64, u64)>,
    /// Bytes of [Self::finished]
    finished_bytes: u64,
    dropped_pieces: u64,
    dropped_bytes: u64,
}

/// One memory-only track's chain.
struct MemoryTrack {
    tapes: MemPieces,
    /// The seq up to which its pieces were seen finished
    finished_to: u64,
    /// Its writer writes it still: its newest piece is being written
    writing: bool,
    /// The first and last start of the chunks written to each piece held, by seq
    starts: BTreeMap<u64, (i64, i64)>,
    /// What the bound dropped of it: in order, apart, none an instant
    evicted: Vec<Eviction>,
    dropped_pieces: u64,
    dropped_bytes: u64,
}

impl MemoryTracks {
    /// No track yet, bounded by `bound`, its drops stamped by `wall`.
    pub(crate) fn new(bound: MemoryBound, wall: WallClock) -> Self {
        Self {
            bound,
            wall,
            chains: BTreeMap::new(),
            finished: VecDeque::new(),
            finished_bytes: 0,
            dropped_pieces: 0,
            dropped_bytes: 0,
        }
    }

    /// The bound of the pieces of every memory-only track.
    pub(crate) fn bound(&self) -> MemoryBound {
        self.bound
    }

    /// Bound the pieces by `bound` from now on, the oldest dropped at once past it; refused below [MEMORY_BYTES_MIN].
    pub(crate) fn set_bound(&mut self, bound: MemoryBound) -> Result<(), StoreError> {
        if bound.bytes_max < MEMORY_BYTES_MIN {
            return Err(StoreError::Refused(Refused::MemoryBoundTooSmall { bytes_max: bound.bytes_max }));
        }
        self.bound = bound;
        self.trim()
    }

    /// The pieces of a new memory-only track `track` of run `run`, to be written; refused for one there already.
    pub(crate) fn add(&mut self, (run, track): Key) -> Result<MemPieces, StoreError> {
        if self.chains.contains_key(&(run, track)) {
            return Err(StoreError::Refused(Refused::Exists));
        }
        let tapes = MemPieces::new();
        let t = MemoryTrack {
            tapes: tapes.clone(),
            finished_to: 0,
            writing: true,
            starts: BTreeMap::new(),
            evicted: Vec::new(),
            dropped_pieces: 0,
            dropped_bytes: 0,
        };
        self.chains.insert((run, track), t);
        Ok(tapes)
    }

    /// Track `key` was written to, a chunk whose items start from `chunk`'s first to its last tick among it: the
    /// pieces before its newest are finished, and the oldest pieces past the bound are dropped.
    pub(crate) fn wrote(&mut self, key: Key, chunk: Option<(i64, i64)>) -> Result<(), StoreError> {
        if let Some((first, last)) = chunk
            && let Some(t) = self.chains.get_mut(&key)
            && let Some(&newest) = t.tapes.keys().map_err(mem_err("listing the pieces"))?.last()
        {
            let (a, b) = t.starts.entry(newest).or_insert((first, last));
            (*a, *b) = ((*a).min(first), (*b).max(last));
        }
        self.take_finished(key)?;
        self.trim()
    }

    /// Track `key`'s writer closed it: its newest piece is finished too, and the oldest pieces past the bound are
    /// dropped.
    pub(crate) fn closed(&mut self, key: Key) -> Result<(), StoreError> {
        if let Some(t) = self.chains.get_mut(&key) {
            t.writing = false;
        }
        self.take_finished(key)?;
        self.trim()
    }

    /// Count the pieces of track `key` finished since the last look, oldest first: all but its newest while it is
    /// written.
    fn take_finished(&mut self, key: Key) -> Result<(), StoreError> {
        let Some(t) = self.chains.get_mut(&key) else { return Ok(()) };
        let keys = t.tapes.keys().map_err(mem_err("listing the pieces"))?;
        let Some(&newest) = keys.last() else { return Ok(()) };
        let to = if t.writing { newest } else { newest + 1 };
        for &seq in keys.iter().filter(|s| (t.finished_to..to).contains(*s)) {
            let size = t.tapes.get(&seq).map_err(mem_err("listing the pieces"))?.map_or(Ok(0), |p| p.size());
            let size = size.map_err(mem_err("sizing a piece"))?;
            self.finished.push_back((key, seq, size));
            self.finished_bytes += size;
        }
        t.finished_to = t.finished_to.max(to);
        Ok(())
    }

    /// Bytes of the pieces being written: the newest of each track still written.
    fn writing_bytes(&self) -> Result<u64, StoreError> {
        let mut bytes = 0;
        for t in self.chains.values().filter(|t| t.writing) {
            let keys = t.tapes.keys().map_err(mem_err("listing the pieces"))?;
            if let Some(newest) = keys.last() {
                let piece = t.tapes.get(newest).map_err(mem_err("listing the pieces"))?;
                bytes += piece.map_or(Ok(0), |p| p.size()).map_err(mem_err("sizing a piece"))?;
            }
        }
        Ok(bytes)
    }

    /// Drop the oldest finished pieces while all pieces hold more than the bound; the pieces being written stay.
    fn trim(&mut self) -> Result<(), StoreError> {
        let writing = self.writing_bytes()?;
        while self.finished_bytes.saturating_add(writing) > self.bound.bytes_max {
            let Some((key, seq, size)) = self.finished.pop_front() else { break };
            self.finished_bytes -= size;
            let Some(t) = self.chains.get_mut(&key) else { continue };
            if t.tapes.remove(&seq).map_err(mem_err("dropping a piece"))? {
                t.dropped_pieces += 1;
                t.dropped_bytes += size;
                self.dropped_pieces += 1;
                self.dropped_bytes += size;
            }
            if let Some((first, last)) = t.starts.remove(&seq) {
                // up to the first start held, so the hole meets what is left; past the last start dropped without one
                let past = last.saturating_add(1);
                let end = t.starts.values().map(|s| s.0).min().map_or(past, |held| held.max(past));
                if let Some(span) = TickSpan::new(Tick(first), Tick(end)) {
                    let now = self.wall.now();
                    let e = Eviction {
                        span,
                        bytes_max: exact_units::Bytes::new(self.bound.bytes_max),
                        first: now,
                        last: now,
                    };
                    eventfull_core::add_eviction(&mut t.evicted, e);
                }
            }
        }
        Ok(())
    }

    /// What the bound dropped of memory-only track `key`: in order, apart; empty for a track that is not one.
    pub(crate) fn evicted(&self, key: Key) -> &[Eviction] {
        self.chains.get(&key).map_or(&[], |t| t.evicted.as_slice())
    }

    /// The memory-only tracks of run `run` that hold a piece, with their pieces.
    pub(crate) fn chains_of(&self, run: RunId) -> Vec<(TrackId, MemPieces)> {
        self.chains
            .range((run, TrackId(0))..=(run, TrackId(u64::MAX)))
            .filter(|(_, t)| t.tapes.keys().is_ok_and(|k| !k.is_empty()))
            .map(|((_, track), t)| (*track, t.tapes.clone()))
            .collect()
    }

    /// The memory-only tracks of run `run`, those that hold no piece too.
    pub(crate) fn tracks_of(&self, run: RunId) -> impl Iterator<Item = TrackId> + '_ {
        self.chains.range((run, TrackId(0))..=(run, TrackId(u64::MAX))).map(|((_, track), _)| *track)
    }

    /// The runs whose memory-only track each is that hold a piece of it, by track.
    pub(crate) fn runs_by_track(&self) -> BTreeMap<TrackId, BTreeSet<RunId>> {
        let mut out: BTreeMap<TrackId, BTreeSet<RunId>> = BTreeMap::new();
        for ((run, track), t) in &self.chains {
            if t.tapes.keys().is_ok_and(|k| !k.is_empty()) {
                out.entry(*track).or_default().insert(*run);
            }
        }
        out
    }

    /// The pieces dropped of each memory-only track of run `run`: a reader of the run reads it again when they change.
    pub(crate) fn drops_of(&self, run: RunId, out: &mut Vec<(TrackId, u64)>) {
        let tracks = self.chains.range((run, TrackId(0))..=(run, TrackId(u64::MAX)));
        out.extend(tracks.map(|((_, track), t)| (*track, t.dropped_pieces)));
    }

    /// The pieces dropped of the memory-only tracks of run `run`, all of them.
    pub(crate) fn dropped_of(&self, run: RunId) -> u64 {
        self.chains.range((run, TrackId(0))..=(run, TrackId(u64::MAX))).map(|(_, t)| t.dropped_pieces).sum()
    }

    /// What the pieces of every memory-only track hold now and what the bound dropped; the seq of the oldest piece
    /// held is each track's own, 0 here.
    pub(crate) fn held(&self) -> Result<MemoryHeld, StoreError> {
        let writing = self.writing_bytes()?;
        let open = self.chains.values().filter(|t| t.writing && t.tapes.keys().is_ok_and(|k| !k.is_empty())).count();
        Ok(MemoryHeld {
            bytes: self.finished_bytes + writing,
            pieces: (self.finished.len() + open) as u64,
            first_piece: 0,
            dropped_pieces: self.dropped_pieces,
            dropped_bytes: self.dropped_bytes,
            warned: false,
            full: false,
        })
    }

    /// What memory-only track `track` of run `run` holds now and what the bound dropped of it; None for a track that
    /// is not one.
    pub(crate) fn track_held(&self, key: Key) -> Option<Result<MemoryHeld, StoreError>> {
        let t = self.chains.get(&key)?;
        Some((|| {
            let keys = t.tapes.keys().map_err(mem_err("listing the pieces"))?;
            let mut bytes = 0;
            for k in &keys {
                let piece = t.tapes.get(k).map_err(mem_err("listing the pieces"))?;
                bytes += piece.map_or(Ok(0), |p| p.size()).map_err(mem_err("sizing a piece"))?;
            }
            Ok(MemoryHeld {
                bytes,
                pieces: keys.len() as u64,
                first_piece: keys.first().copied().unwrap_or(t.finished_to),
                dropped_pieces: t.dropped_pieces,
                dropped_bytes: t.dropped_bytes,
                warned: false,
                full: false,
            })
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ww_tape::TapeSink;

    fn key(track: u64) -> Key {
        (RunId { record: [1; 16], nonce: 0 }, TrackId(track))
    }

    /// A piece `seq` of `len` bytes in `tapes`, closed.
    fn piece(tapes: &MemPieces, seq: u64, len: usize) {
        let mut sink = tapes.create(&seq).expect("a new piece");
        sink.write_all(&vec![0u8; len]).expect("written");
        sink.close().expect("closed");
    }

    #[test]
    fn the_oldest_finished_pieces_of_any_track_are_dropped_past_the_bound() {
        let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
        let mut tracks = MemoryTracks::new(bound, WallClock::Fixed(0));
        let a = tracks.add(key(1)).expect("a");
        let b = tracks.add(key(2)).expect("b");
        let len = (MEMORY_BYTES_MIN / 4) as usize;
        for seq in 0..3 {
            piece(&a, seq, len);
            tracks.wrote(key(1), None).expect("wrote");
        }
        tracks.closed(key(1)).expect("closed");
        for seq in 0..3 {
            piece(&b, seq, len);
            tracks.wrote(key(2), None).expect("wrote");
        }
        let held = tracks.held().expect("held");
        assert!(held.bytes <= bound.bytes_max, "{held:?}");
        assert_eq!(held.dropped_pieces, 2, "the first two of track 1: {held:?}");
        assert_eq!(a.keys().expect("keys"), [2], "track 1 keeps its newest");
        assert_eq!(b.keys().expect("keys"), [0, 1, 2], "track 2's are newer");
        tracks.set_bound(MemoryBound::dropping(MEMORY_BYTES_MIN / 2)).expect_err("below the least");
        tracks.closed(key(2)).expect("closed");
        tracks.set_bound(MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("same");
        piece(&b, 3, len);
        tracks.closed(key(2)).expect("closed");
        assert!(a.keys().expect("keys").is_empty(), "track 1 dropped whole");
        assert_eq!(tracks.chains_of(key(1).0).iter().map(|(t, _)| *t).collect::<Vec<_>>(), [TrackId(2)]);
        let mut drops = Vec::new();
        tracks.drops_of(key(1).0, &mut drops);
        assert_eq!(drops, [(TrackId(1), 3), (TrackId(2), 0)]);
    }
}
