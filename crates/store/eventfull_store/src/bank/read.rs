//! A bank of digital signals read: [BankReader], its chunks and its open changes in order of time.
//!
//! A chunk's directory is parsed once for all signals and kept while the run is held open, up to [CHUNKS_BYTES_MAX].

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_core::TrackId;
use ww_tape::levels::{BankShape, LevelBuf, LevelsChunk, LevelsReadError, StretchBuf, StretchEntry};

use super::OpenBank;
use super::writer::shape_of;
use crate::error::StoreError;
use crate::read::chunk::ParsedChunk;
use crate::read::{ChunkRef, RunReader};

/// Bytes of parsed chunks a run held open keeps of its banks, about; the chunk in use is kept whatever its size.
const CHUNKS_BYTES_MAX: usize = 128 << 20;

/// What a parsed chunk borrows.
struct Under {
    parsed: Arc<ParsedChunk>,
    shape: Arc<BankShape>,
}

#[derive(yoke::Yokeable)]
struct Parsed<'a>(LevelsChunk<'a, 'a>);

/// A chunk of a bank, its directory parsed; what each signal did in it is unpacked when asked for.
pub struct BankChunk {
    chunk: yoke::Yoke<Parsed<'static>, Arc<Under>>,
    /// The stretches in damaged bytes, by signal: found once, as each look goes over all stretches of all signals
    lost: Vec<StretchEntry>,
    /// About what it takes
    bytes: usize,
    /// Shared with the run that reads it
    unpacked: Arc<AtomicU64>,
}

impl BankChunk {
    fn new(parsed: Arc<ParsedChunk>, shape: Arc<BankShape>, (block, unpacked): (usize, Arc<AtomicU64>)) -> Option<Self> {
        // a stretch's own check sums its segments anew, so a whole chunk is told by one pass over them
        let is_damaged = parsed.chunk().is_none_or(|c| c.bad_segments().next().is_some());
        let chunk = yoke::Yoke::try_attach_to_cart(Arc::new(Under { parsed, shape }), |under: &Under| {
            let chunk = under.parsed.chunk().ok_or(LevelsReadError::NoStretch)?;
            LevelsChunk::read(chunk, &under.shape).map(Parsed)
        });
        // one whose columns pass their sums and say nothing a bank has: damage as any other
        let chunk: yoke::Yoke<Parsed<'static>, Arc<Under>> = chunk.ok()?;
        let entries = chunk.get().0.directory().entries().len();
        let lost: Vec<StretchEntry> = if is_damaged {
            chunk.get().0.lost().copied().collect()
        } else {
            Vec::new()
        };
        Some(Self {
            chunk,
            bytes: block.saturating_add((entries + lost.len()) * size_of::<StretchEntry>()),
            lost,
            unpacked,
        })
    }

    fn levels(&self) -> &LevelsChunk<'_, '_> {
        &self.chunk.get().0
    }

    /// What signal `signal` did in the chunk, in order: stretches of changes, and gaps.
    pub fn stretches(&self, signal: u32) -> &[StretchEntry] {
        self.levels().directory().of_signal(signal)
    }

    /// What signal `signal` is at the chunk's start, before any change there, into `out`; false where it is not known.
    pub fn level_at_start(&self, signal: u32, out: &mut LevelBuf) -> bool {
        self.levels().level_at_start(signal, out)
    }

    /// Whether what the signals are at the chunk's start was lost to damage. The chunk before says it, where that one is
    /// whole and ends where this one starts.
    pub fn is_start_lost(&self) -> bool {
        self.levels().frame_lost()
    }

    /// The changes of `stretch`, one of [Self::stretches] that is no gap, into `out`; an error where it is damaged.
    pub fn changes(&self, stretch: &StretchEntry, out: &mut StretchBuf) -> Result<(), LevelsReadError> {
        self.unpacked.fetch_add(1, Ordering::Relaxed);
        self.levels().changes(stretch, out)
    }

    /// Whether `stretch`, one of [Self::stretches], is known not to read, by the sums over its bytes alone.
    pub fn is_lost(&self, stretch: &StretchEntry) -> bool {
        let from = self.lost.partition_point(|e| e.signal < stretch.signal);
        let mut of_signal = self.lost.iter().skip(from).take_while(|e| e.signal == stretch.signal);
        of_signal.any(|e| e == stretch)
    }
}

impl core::fmt::Debug for BankChunk {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BankChunk").field("bytes", &self.bytes).finish_non_exhaustive()
    }
}

/// A chunk's name among those of a run: its track, start and first item.
type Key = (TrackId, i64, u64);

/// The parsed chunks kept, each with when it was last asked for.
#[derive(Debug, Default)]
struct Kept {
    chunks: BTreeMap<Key, (u64, Arc<BankChunk>)>,
    bytes: usize,
    asked: u64,
    /// Chunks parsed so far
    parsed: u64,
}

/// What a run held open read of its banks so far ([RunReader::bank_reads]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BankReads {
    /// Chunks read, each with the directory of its signals; one read again after it was let go counts again.
    pub chunks: u64,
    /// Stretches of one signal's changes unpacked.
    pub stretches: u64,
}

impl Kept {
    fn get(&mut self, key: &Key) -> Option<Arc<BankChunk>> {
        self.asked += 1;
        let (asked, chunk) = self.chunks.get_mut(key)?;
        *asked = self.asked;
        Some(Arc::clone(chunk))
    }

    fn keep(&mut self, key: Key, chunk: &Arc<BankChunk>) {
        self.bytes += chunk.bytes;
        if let Some((_, before)) = self.chunks.insert(key, (self.asked, Arc::clone(chunk))) {
            self.bytes -= before.bytes;
        }
        while self.bytes > CHUNKS_BYTES_MAX && self.chunks.len() > 1 {
            let oldest = self.chunks.iter().min_by_key(|(_, (asked, _))| *asked).map(|(key, _)| *key);
            if let Some((_, gone)) = oldest.and_then(|key| self.chunks.remove(&key)) {
                self.bytes -= gone.bytes;
            }
        }
    }
}

/// What an open run holds of its banks.
#[derive(Debug, Default)]
pub(crate) struct Banks {
    open: BTreeMap<TrackId, Arc<OpenBank>>,
    // a leaf lock over a map: nothing is read or waited for under it
    kept: Mutex<Kept>,
    unpacked: Arc<AtomicU64>,
}

impl Banks {
    /// Bytes of the chunks kept.
    pub(crate) fn held_bytes(&self) -> usize {
        self.kept.try_lock().map_or(0, |k| k.bytes)
    }

    /// The same open changes for another reader of the run, no chunk kept yet.
    pub(crate) fn further(&self) -> Self {
        Self { open: self.open.clone(), ..Self::default() }
    }
}

/// A bank of digital signals as a run held open has it ([RunReader::bank]): its chunks, then its open changes.
#[derive(Debug, Clone)]
pub struct BankReader {
    track: TrackId,
    shape: Arc<BankShape>,
    /// In order of time, none beginning before the end of the one before
    chunks: Vec<ChunkRef>,
    open: Option<Arc<OpenBank>>,
}

impl BankReader {
    /// The bank's track.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// Each signal's width and levels.
    pub fn shape(&self) -> &BankShape {
        &self.shape
    }

    /// The chunks in order of time. Each holds what is known from its first tick up to [ChunkRef::latest_end], which is
    /// where the next begins unless data is missing between.
    pub fn chunks(&self) -> &[ChunkRef] {
        &self.chunks
    }

    /// Leave out the chunks that begin in one of `holes`, which a keep rule let go of ([Store::dropped_by_rules](crate::Store::dropped_by_rules)):
    /// their bytes may still be there.
    pub fn leave_out(&mut self, holes: &[crate::KeepHole]) {
        let is_gone = |c: &ChunkRef| holes.iter().any(|h| h.span.contains(eventfull_time::Tick(c.first_tick)));
        self.chunks.retain(|c| !is_gone(c));
    }

    /// The changes of its writer in this process that no chunk of [Self::chunks] holds; None for a bank not written here.
    pub fn open(&self) -> Option<&OpenBank> {
        self.open.as_deref()
    }

    /// [Self::open] to keep.
    pub(crate) fn open_shared(&self) -> Option<&Arc<OpenBank>> {
        self.open.as_ref()
    }

    /// The first tick not known yet; the first tick there is for a bank that holds nothing.
    pub fn known_to(&self) -> i64 {
        let chunks = self.chunks.last().map_or(i64::MIN, |c| c.latest_end);
        // where its writer begins may still move until something is known
        let open = self.open().filter(|o| !self.chunks.is_empty() || o.known_to() > o.start());
        open.map_or(chunks, |o| o.known_to().max(chunks))
    }
}

impl RunReader {
    /// Bank `track` of digital signals as this reader holds it. A run this process writes is read up to where its writer
    /// said that every change is in ([BankWriter::advance](crate::BankWriter::advance)).
    ///
    /// # Errors
    ///
    /// [Refused::WrongKind](crate::Refused::WrongKind) for a track that is no bank, [Refused::UnknownTrackId](crate::Refused::UnknownTrackId) for none of the run.
    pub fn bank(&self, track: TrackId) -> Result<BankReader, StoreError> {
        self.bank_from(track, i64::MIN)
    }

    /// [Self::bank] without the chunks that end before `from`.
    pub(crate) fn bank_from(&self, track: TrackId, from: i64) -> Result<BankReader, StoreError> {
        let chain = self.chain_of(track);
        let def = chain.described().track_by_id(track);
        let def = def.ok_or(StoreError::Refused(crate::Refused::UnknownTrackId { id: track }))?;
        let shape = Arc::new(shape_of(def)?);
        let open = self.banks.open.get(&track).cloned();
        let limit = open.as_ref().map(|o| o.start());
        let mut chunks: Vec<ChunkRef> = Vec::new();
        let all = chain.chunks(track)?;
        let first = all.partition_point(|c| c.latest_end < from);
        for c in all.iter().skip(first) {
            // one written since the open changes were taken holds what they hold
            if limit.is_some_and(|limit| c.first_tick >= limit) {
                continue;
            }
            // chunks of one bank follow each other: one that does not is no good
            if chunks.last().is_none_or(|before| before.latest_end <= c.first_tick) && c.first_tick <= c.latest_end {
                chunks.push(*c);
            }
        }
        Ok(BankReader { track, shape, chunks, open })
    }

    /// Chunk `i` of `bank`, its directory parsed; None where it does not read.
    pub fn bank_chunk(&self, bank: &BankReader, i: usize) -> Result<Option<Arc<BankChunk>>, StoreError> {
        let Some(c) = bank.chunks.get(i) else { return Ok(None) };
        let key = (bank.track, c.first_tick, c.first_item);
        if let Some(kept) = self.kept_banks().get(&key) {
            return Ok(Some(kept));
        }
        let Some(parsed) = self.chain_of(bank.track).levels_chunk(bank.track, c)? else {
            return Ok(None);
        };
        let len = usize::try_from(c.len).unwrap_or(usize::MAX);
        let chunk = BankChunk::new(parsed, Arc::clone(&bank.shape), (len, Arc::clone(&self.banks.unpacked))).map(Arc::new);
        self.kept_banks().parsed += 1;
        if let Some(chunk) = &chunk {
            self.kept_banks().keep(key, chunk);
        }
        Ok(chunk)
    }

    /// What was read of the run's banks so far, for a measure of what a view costs.
    pub fn bank_reads(&self) -> BankReads {
        BankReads {
            chunks: self.kept_banks().parsed,
            stretches: self.banks.unpacked.load(Ordering::Relaxed),
        }
    }

    fn kept_banks(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.banks.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The open changes of the run's banks, taken before its chains were read; none for a run not written here.
    pub(crate) fn set_open_banks(&mut self, open: BTreeMap<TrackId, Arc<OpenBank>>) {
        self.banks.open = open;
    }
}
