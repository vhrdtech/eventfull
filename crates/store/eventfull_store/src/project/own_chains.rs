//! The tracks of a memory project in a chain of their own ([SeriesChain::Pieces](crate::SeriesChain::Pieces),
//! [EventsChain::Pieces](crate::EventsChain::Pieces), [BankChain::Pieces](crate::BankChain::Pieces)), CORE-277.
//!
//! The project's pieces hold every track mixed, so none can go for one track alone. A track in a chain of its own has pieces
//! that hold nothing else: its keep rules let go of its oldest ones ([Keeping]) while every other track stays. The project's
//! entries name the track as any other.
//!
//! The bound of the project ([MemoryBound](crate::MemoryBound)) stands above the rules and counts these pieces with its own.
//! Pieces go from the front of a chain only, so what a kept stretch holds keeps all that came after it too (piece 4 of the
//! rules changes that).

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, MutexGuard, Weak};

use eventfull_core::{FactRef, KeepRule, ProjectModel, RunId, TrackId};
use eventfull_time::Tick;
use ww_tape::ByteSource;
use ww_tape::sink::{MemPiece, MemPieces};

use super::keep_apply::{Going, KeptBy, dropped_span};
use super::keep_window::{Batch, Keeping, Past};
use super::memory::{InPiece, mem_err};
use super::own_copy::{Moving, SentAs};
use super::run::TrackOut;
use crate::error::{Refused, StoreError};
use crate::live::{LiveRun, MemoryHome};
use crate::marks::Marks;
use crate::sink::MemTapes;
use crate::sync::Mutex;

/// A track in a chain of its own, by run and track id.
pub(crate) type OwnKey = (RunId, u64);

/// What the writer of a chain reads without the project's lock.
pub(crate) struct OwnTold {
    /// Counts the changes of the track's rules and kept stretches: the writer looks at them again once it moved
    changes: AtomicU64,
    /// Bytes a piece is cut at, past the definitions it starts with
    piece_bytes: AtomicU64,
    /// Ticks from a piece's first start after which it is cut; [i64::MAX] for none
    piece_ticks: std::sync::atomic::AtomicI64,
    /// Held while a chunk is written: the chain moves into the project's between two
    gate: Mutex<Gate>,
}

/// Where the chunks of a track go that began in a chain of its own.
pub(crate) enum Gate {
    /// Into its own chain
    Own,
    /// Into the project's, through this, until its writer takes it
    Moved(Option<NextOut>),
}

/// Gives the handle a moved chain's writer goes on through. Its type is hidden, as the compiler's proof that a future with a
/// store in it is `Send` otherwise goes through the mux from here too, past the depth it allows.
type NextOut = Box<dyn FnOnce() -> Box<TrackOut> + Send>;

impl Gate {
    /// Every chunk is in the project's chain: the next ones go through `out`.
    pub(super) fn moved(&mut self, out: TrackOut) {
        let out = Box::new(out);
        *self = Self::Moved(Some(Box::new(move || out)));
    }

    /// Where the writer sends from now on, once its chain moved; None while it did not, and once taken.
    pub(crate) fn take(&mut self) -> Option<Box<TrackOut>> {
        match self {
            Self::Own => None,
            Self::Moved(out) => out.take().map(|out| out()),
        }
    }
}

impl OwnTold {
    /// Held by the writer while it writes a chunk or ends the chain, and by who moves the chain at its last step.
    pub(crate) fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.held("a write or a move of a chain that panicked leaves it in no state to trust")
    }

    pub(crate) fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    pub(crate) fn piece_bytes(&self) -> u64 {
        self.piece_bytes.load(Ordering::Acquire)
    }

    pub(crate) fn piece_ticks(&self) -> i64 {
        self.piece_ticks.load(Ordering::Acquire)
    }
}

/// The items of one chunk, or of all chunks of a piece. Of a bank of digital signals its changes: a chunk without one has the
/// number of the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Items {
    /// Their numbers: from the first up to the end, not with it.
    pub first: u64,
    pub end: u64,
    /// The earliest and the latest tick one of them starts at; of a bank the first and the last tick the chunks say something of.
    pub starts: (i64, i64),
}

/// A piece of a chain that is held, with those after it that hold no item: a close may start one for what it says last.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OwnPiece {
    pub seq: u64,
    /// The seq of the last of them, its own without one
    last: u64,
    /// When it was finished, counted over all pieces of the project; none while it is written
    pub finished: Option<u64>,
    pub bytes: u64,
    /// None before its first chunk.
    pub items: Option<Items>,
    chunks: u64,
    /// Named by a [Dropped](eventfull_core::Dropped) entry on its way: no bound takes it
    pub going: bool,
}

impl OwnPiece {
    /// What a bound says of it once it dropped it.
    pub(super) fn placed(&self) -> Option<InPiece> {
        self.items.map(|i| InPiece::of(i.starts, i.end - i.first, self.chunks))
    }
}

/// One chain: its pieces and its rules.
pub(crate) struct OwnChain {
    home: MemoryHome,
    live: Weak<LiveRun>,
    /// In order of seq; the last one is being written while [Self::writing]
    pub(super) pieces: VecDeque<OwnPiece>,
    writing: bool,
    /// Bytes of [Self::pieces]
    bytes: u64,
    dropped: u64,
    /// The latest start of an item written
    pub(super) newest: Option<i64>,
    told: Arc<OwnTold>,
    /// The run whose late items it holds, its backfill run's track; none for a track of a run itself
    pub(super) late_of: Option<RunId>,
    pub(super) keeping: Keeping,
    /// Of a track of late items, the rule in force on the run it takes them of
    wanted: Option<KeepRule>,
    /// How its chunks are sent into the project's chain; none before its definition is there
    pub(super) sent_as: Option<SentAs>,
    /// How far a move into the project's chain is that failed
    pub(super) moving: Option<Moving>,
}

/// What a new chain is made for.
pub(crate) struct OwnAsk<'a> {
    pub key: OwnKey,
    pub live: &'a Arc<LiveRun>,
    /// The run it takes the late items of.
    pub late_of: Option<RunId>,
    /// The track's clock, for the ages of its rules.
    pub clock: Option<eventfull_time::Clock>,
    pub marks: Marks,
}

/// Every such chain of a project.
#[derive(Default)]
pub(crate) struct OwnChains {
    chains: BTreeMap<OwnKey, OwnChain>,
    /// Bytes a piece is cut at where no rule says less or more
    piece_bytes: u64,
    /// How many hold every piece at the moment: a save, or a move into a file, which stays
    pauses: u32,
    /// The chains of each run that moved into the project's, with the pieces that went from them before
    moved: BTreeMap<RunId, u64>,
}

impl OwnChains {
    pub(crate) fn new(piece_bytes: u64) -> Self {
        Self { piece_bytes, ..Self::default() }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chains.is_empty()
    }

    /// A chain for a new track, with no piece yet: where its pieces go, and what its writer reads of its rules.
    pub(crate) fn add(&mut self, ask: OwnAsk<'_>) -> Result<(MemoryHome, Arc<OwnTold>), StoreError> {
        if self.chains.contains_key(&ask.key) {
            return Err(StoreError::Refused(Refused::Exists));
        }
        let home = MemoryHome {
            tapes: MemTapes::new(MemPieces::new(), ask.marks),
            first_piece: Arc::default(),
        };
        let told = Arc::new(OwnTold {
            changes: AtomicU64::new(0),
            piece_bytes: AtomicU64::new(self.piece_bytes),
            piece_ticks: i64::MAX.into(),
            gate: Mutex::new(ask.marks.lock("own.gate"), Gate::Own),
        });
        let chain = OwnChain {
            home: home.clone(),
            live: Arc::downgrade(ask.live),
            pieces: VecDeque::new(),
            writing: true,
            bytes: 0,
            dropped: 0,
            newest: None,
            told: Arc::clone(&told),
            late_of: ask.late_of,
            keeping: Keeping::new(ask.clock),
            wanted: None,
            sent_as: None,
            moving: None,
        };
        self.chains.insert(ask.key, chain);
        Ok((home, told))
    }

    /// Let go of the chain of the track `key`, which was not added after all.
    pub(super) fn remove(&mut self, key: OwnKey) {
        self.chains.remove(&key);
    }

    pub(crate) fn get(&self, key: OwnKey) -> Option<&OwnChain> {
        self.chains.get(&key)
    }

    pub(super) fn get_mut(&mut self, key: OwnKey) -> Option<&mut OwnChain> {
        self.chains.get_mut(&key)
    }

    /// The chains of run `run`.
    pub(crate) fn of_run(&self, run: RunId) -> impl Iterator<Item = (TrackId, &OwnChain)> {
        self.chains.range((run, 0)..=(run, u64::MAX)).map(|((_, track), c)| (TrackId(*track), c))
    }

    /// The pieces of each of run `run`'s chains that hold one.
    pub(crate) fn pieces_of(&self, run: RunId) -> Vec<(TrackId, MemPieces)> {
        let chains = self.of_run(run).filter(|(_, c)| !c.pieces.is_empty());
        chains.map(|(track, c)| (track, c.home.tapes.memory.clone())).collect()
    }

    /// Bytes the pieces of every chain hold, those a rule lets go of now left out.
    pub(super) fn bytes(&self) -> u64 {
        self.chains.values().map(OwnChain::bytes_staying).sum()
    }

    /// Pieces of every chain.
    pub(super) fn count(&self) -> u64 {
        self.chains.values().map(|c| c.pieces.len() as u64).sum()
    }

    /// Bytes of each run's chains, a run once for each of them.
    pub(super) fn bytes_by_run(&self) -> impl Iterator<Item = (RunId, u64)> {
        self.chains.iter().map(|((run, _), c)| (*run, c.bytes_staying()))
    }

    /// How many of the oldest pieces of each of run `run`'s chains hold nothing from `tick` on; those with none left out.
    pub(super) fn before(&self, run: RunId, tick: i64) -> Vec<(OwnKey, usize)> {
        let count = |c: &OwnChain| {
            let goes = |p: &&OwnPiece| !p.going && p.finished.is_some() && p.items.is_none_or(|i| i.starts.1 < tick);
            c.pieces.iter().take_while(goes).count()
        };
        self.of_run(run).map(|(t, c)| ((run, t.0), count(c))).filter(|(_, n)| *n > 0).collect()
    }

    /// Take the rules of the track `key` from `model`, or of every track for None: a writer whose track has others now is told
    /// to look, and a kept stretch that held a track's oldest piece is asked again.
    pub(super) fn take_rules(&mut self, model: &ProjectModel, key: Option<OwnKey>) {
        let piece_bytes = self.piece_bytes;
        let chains = self.chains.iter_mut().filter(|(k, _)| key.is_none_or(|key| key == **k));
        for ((run, track), c) in chains {
            let keep = |run: &RunId| model.state.runs.get(run).map(|r| &r.keep);
            let rules = keep(run).and_then(|k| k.rules.get(&TrackId(*track))).map_or(&[][..], Vec::as_slice);
            let of = c.late_of.and_then(|of| keep(&of)?.rule(TrackId(*track)).map(|r| r.rule));
            // the piece being written is the next one until it has a chunk
            let next_piece = c.pieces.back().map_or(0, |p| if p.items.is_some() { p.last + 1 } else { p.seq });
            let changed = c.keeping.set(rules, next_piece) || c.wanted != of;
            c.wanted = of;
            if changed {
                c.tell(piece_bytes);
                c.told.changes.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    /// The pieces of the track `key` to go now ([Keeping::batch]); None for a chain no longer written.
    pub(super) fn batch(&mut self, key: OwnKey, now: Tick) -> Option<Batch> {
        if self.pauses > 0 {
            return None;
        }
        // late items are as old as the newest of their track says, in whichever run that is
        let of = self.chains.get(&key)?.late_of;
        let of = of.and_then(|of| self.chains.get(&(of, key.1))?.newest);
        let c = self.chains.get_mut(&key).filter(|c| c.writing)?;
        let newest = c.newest.max(of);
        c.keeping.batch(&c.pieces, (c.bytes, newest), now)
    }

    /// Mark the pieces of the track `key` to go now, if any: what an entry is to say of each.
    pub(super) fn mark(&mut self, key: OwnKey, now: Tick) -> Option<Going> {
        let batch = self.batch(key, now)?;
        let c = self.chains.get_mut(&key)?;
        let mut spans = Vec::with_capacity(batch.count);
        for i in 0..batch.count {
            let next = c.pieces.get(i + 1).and_then(|p| p.items).map(|i| i.starts.0);
            // late items lie in any order: what one piece holds says nothing of the ticks up to the next one's
            let next = next.filter(|_| c.late_of.is_none());
            let p = c.pieces.get_mut(i)?;
            p.going = true;
            spans.extend(p.items.and_then(|items| dropped_span(items, p.bytes, next)));
        }
        Some(Going {
            spans,
            rule: batch.rule,
            window: batch.window,
            late_of: c.late_of,
        })
    }

    /// Of the pieces of the track `key` marked to go, only the first `count` do: kept stretch `by` holds the next, or their entry
    /// was not written.
    pub(super) fn unmark(&mut self, key: OwnKey, count: usize, by: Option<FactRef>) {
        let Some(c) = self.chains.get_mut(&key) else { return };
        for p in c.pieces.iter_mut().skip(count) {
            p.going = false;
        }
        if let Some(by) = by.filter(|_| count == 0) {
            c.keeping.hold(by);
        }
    }

    /// The first `count` pieces of the track `key` go: an entry named them.
    pub(super) fn let_go(&mut self, key: OwnKey, count: usize) -> Result<(), StoreError> {
        let Some(c) = self.chains.get_mut(&key) else { return Ok(()) };
        c.keeping.batch_done();
        c.let_go(TrackId(key.1), count).map(|_| ())
    }

    /// What keeps the oldest items of the track `key` whatever a rule set now says: items no rule covers.
    pub(super) fn kept_from_rules(&self, key: OwnKey) -> Option<KeptBy> {
        let c = self.chains.get(&key)?;
        // its open items alone: recorded before the rule that waits for its first one
        let open = || !c.keeping.covers_any() && c.live.upgrade().is_some_and(|l| l.has_open(TrackId(key.1)));
        c.keeping.starts_without_rule(&c.pieces).unwrap_or_else(open).then_some(KeptBy::NoRule)
    }

    /// Each track that holds bytes past its rules: how many, and why.
    pub(super) fn held_past_rule(&self) -> Vec<(OwnKey, Past)> {
        let written = self.chains.iter().filter(|(_, c)| c.writing);
        written.filter_map(|(key, c)| Some((*key, c.keeping.past(&c.pieces, c.bytes, c.newest)?))).collect()
    }

    /// The oldest finished piece at the front of a chain that no rule lets go of now, of a run `may_go` says so of: when it
    /// was finished, and whose it is.
    pub(super) fn oldest(&self, may_go: impl Fn(RunId) -> bool) -> Option<(u64, OwnKey)> {
        if self.pauses > 0 {
            return None;
        }
        let front = |(key, c): (&OwnKey, &OwnChain)| {
            let p = c.pieces.front().filter(|p| !p.going)?;
            Some((p.finished?, *key))
        };
        self.chains.iter().filter(|((run, _), _)| may_go(*run)).filter_map(front).min()
    }

    /// No piece goes, neither for a rule nor for the bound, until [Self::resume].
    pub(super) fn pause(&mut self) {
        self.pauses += 1;
    }

    pub(super) fn resume(&mut self) {
        self.pauses = self.pauses.checked_sub(1).expect("each resume follows its pause");
    }

    /// The tracks in chains of their own.
    pub(super) fn keys(&self) -> Vec<OwnKey> {
        self.chains.keys().copied().collect()
    }

    /// The tracks in chains of their own that the project knows already, not those still being added.
    pub(super) fn keys_added(&self) -> Vec<OwnKey> {
        self.chains.iter().filter(|(_, c)| c.sent_as.is_some()).map(|(k, _)| *k).collect()
    }

    /// Every piece held.
    pub(super) fn pieces(&self) -> Result<Vec<MemPiece>, StoreError> {
        let mut out = Vec::new();
        for c in self.chains.values() {
            for p in &c.pieces {
                for seq in p.seq..=p.last {
                    out.extend(c.home.tapes.memory.get(&seq).map_err(mem_err("listing the pieces"))?);
                }
            }
        }
        Ok(out)
    }

    /// Every chain whose track is in the project: its pieces, how its chunks are sent into the project's chain, its bytes.
    pub(super) fn to_copy(&self) -> Vec<(OwnKey, MemTapes, SentAs, u64)> {
        let of = |(key, c): (&OwnKey, &OwnChain)| Some((*key, c.home.tapes.clone(), c.sent_as?, c.bytes));
        self.chains.iter().filter_map(of).collect()
    }

    /// Track `key` lies in the project's chain now, whole: its own is let go. The run that readers look at.
    pub(super) fn moved(&mut self, key: OwnKey) -> Option<Arc<LiveRun>> {
        let c = self.chains.remove(&key)?;
        *self.moved.entry(key.0).or_default() += c.dropped + 1;
        c.home.first_piece.store(0, Ordering::Release);
        c.live.upgrade()
    }

    /// The first and last starts in each piece held of the late items of run `run`'s tracks, and of those in no piece yet.
    pub(super) fn late_starts(&self, run: RunId) -> BTreeMap<TrackId, Vec<(i64, i64)>> {
        let mut out: BTreeMap<TrackId, Vec<(i64, i64)>> = BTreeMap::new();
        for ((_, track), c) in self.chains.iter().filter(|(_, c)| c.late_of == Some(run)) {
            let open = c.live.upgrade().and_then(|l| l.open_starts(TrackId(*track)));
            let pieces = c.pieces.iter().filter_map(|p| p.items).map(|i| i.starts);
            out.entry(TrackId(*track)).or_default().extend(pieces.chain(open));
        }
        out
    }

    /// Changes with every piece that went from a chain of run `run` and with every chain that moved.
    pub(crate) fn changes_of(&self, run: RunId) -> u64 {
        self.of_run(run).map(|(_, c)| c.dropped).sum::<u64>() + self.moved.get(&run).copied().unwrap_or(0)
    }

    /// Bytes a piece is cut at where no rule says otherwise, from now on.
    pub(super) fn set_piece_bytes(&mut self, bytes: u64) {
        self.piece_bytes = bytes;
        for c in self.chains.values_mut() {
            c.tell(bytes);
        }
    }
}

impl OwnChain {
    /// What a move into the project's chain reads and holds; None for a track not in the project yet.
    pub(super) fn to_move(&self) -> Option<(MemTapes, Arc<OwnTold>, SentAs)> {
        Some((self.home.tapes.clone(), Arc::clone(&self.told), self.sent_as?))
    }

    /// Pieces that went from it, for whatever reason: a reader of its run reads it again when they change.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }

    fn bytes_staying(&self) -> u64 {
        let going: u64 = self.pieces.iter().take_while(|p| p.going).map(|p| p.bytes).sum();
        self.bytes - going
    }

    /// Tell the writer how its pieces are cut: as its rules say, else at `piece_bytes`.
    fn tell(&self, piece_bytes: u64) {
        let (bytes, ticks) = self.keeping.piece_max(piece_bytes);
        self.told.piece_bytes.store(bytes, Ordering::Release);
        self.told.piece_ticks.store(ticks, Ordering::Release);
    }

    /// Its writer wrote into piece `seq`, a chunk of `items` when given; pieces before it are finished, at `stamp`. Whether
    /// one was.
    pub(super) fn wrote(&mut self, seq: u64, items: Option<Items>, stamp: &mut u64) -> Result<bool, StoreError> {
        let cut = self.pieces.back().is_none_or(|p| p.last < seq);
        if cut {
            self.finish_last(stamp)?;
            self.pieces.push_back(OwnPiece {
                seq,
                last: seq,
                finished: None,
                bytes: 0,
                items: None,
                chunks: 0,
                going: false,
            });
        }
        if let Some(new) = items {
            self.newest = self.newest.max(Some(new.starts.1));
        }
        self.size_last()?;
        if let Some((p, new)) = self.pieces.back_mut().zip(items) {
            p.chunks += 1;
            p.items = Some(p.items.map_or(new, |old| Items {
                first: old.first.min(new.first),
                end: old.end.max(new.end),
                starts: (old.starts.0.min(new.starts.0), old.starts.1.max(new.starts.1)),
            }));
        }
        Ok(cut)
    }

    /// Its writer closed it: its newest piece is finished too, at `stamp`.
    pub(super) fn closed(&mut self, stamp: &mut u64) -> Result<(), StoreError> {
        self.writing = false;
        let keys = self.home.tapes.memory.keys().map_err(mem_err("listing the pieces"))?;
        if let Some((p, newest)) = self.pieces.back_mut().zip(keys.last()) {
            p.last = p.last.max(*newest);
        }
        self.finish_last(stamp)
    }

    /// A closed chain is written again by the run `live`, from its last piece on: where its pieces are, what its writer and it
    /// share, the first start in that piece. None for one that the bound left no piece.
    pub(super) fn reopened(&mut self, live: &Arc<LiveRun>) -> Option<(MemoryHome, Arc<OwnTold>, Option<i64>)> {
        let last = self.pieces.back_mut()?;
        last.finished = None;
        let first = last.items.map(|i| i.starts.0);
        self.writing = true;
        self.live = Arc::downgrade(live);
        Some((self.home.clone(), Arc::clone(&self.told), first))
    }

    pub(crate) fn told(&self) -> &Arc<OwnTold> {
        &self.told
    }

    /// Count what the last piece holds now.
    fn size_last(&mut self) -> Result<(), StoreError> {
        let Some(p) = self.pieces.back_mut() else { return Ok(()) };
        let mut bytes = 0;
        for seq in p.seq..=p.last {
            let tape = self.home.tapes.memory.get(&seq).map_err(mem_err("listing the pieces"))?;
            bytes += tape.map_or(Ok(0), |t| t.size()).map_err(mem_err("sizing a piece"))?;
        }
        self.bytes = self.bytes - p.bytes + bytes;
        p.bytes = bytes;
        Ok(())
    }

    fn finish_last(&mut self, stamp: &mut u64) -> Result<(), StoreError> {
        self.size_last()?;
        if let Some(p) = self.pieces.back_mut().filter(|p| p.finished.is_none()) {
            p.finished = Some(*stamp);
            *stamp += 1;
        }
        Ok(())
    }

    /// Let go of its `count` oldest pieces: readers are told first, then the bytes are freed. What went.
    pub(super) fn let_go(&mut self, track: TrackId, count: usize) -> Result<Vec<OwnPiece>, StoreError> {
        let count = count.min(self.pieces.len());
        let gone: Vec<OwnPiece> = self.pieces.drain(..count).collect();
        let Some(last) = gone.last() else { return Ok(gone) };
        self.home.first_piece.fetch_max(last.last + 1, Ordering::AcqRel);
        if let Some(live) = self.live.upgrade() {
            live.drop_own_pieces(track, last.last + 1);
        }
        for p in &gone {
            self.bytes -= p.bytes;
            self.dropped += 1;
            for seq in p.seq..=p.last {
                self.home.tapes.memory.remove(&seq).map_err(mem_err("dropping a piece"))?;
            }
        }
        Ok(gone)
    }

    /// The first start of an item held; None without one.
    pub(super) fn first_tick(&self) -> Option<i64> {
        self.pieces.iter().find_map(|p| p.items).map(|i| i.starts.0)
    }
}
