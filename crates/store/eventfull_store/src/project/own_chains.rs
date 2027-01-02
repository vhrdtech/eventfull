//! The tracks in a chain of their own whose pieces may go alone ([SeriesChain::Pieces](crate::SeriesChain::Pieces),
//! [EventsChain::Pieces](crate::EventsChain::Pieces), [BankChain::Pieces](crate::BankChain::Pieces)), CORE-277.
//!
//! The project's pieces hold every track mixed, so none can go for one track alone. A track in a chain of its own has pieces
//! that hold nothing else: its keep rules let go of those past the window ([Keeping]) while every other track stays. What a kept
//! stretch holds stays with pieces gone before and behind it: readers see the hole by the numbers the pieces' heads state. The
//! project's entries name the track as any other.
//!
//! In a memory project the pieces are tapes in memory. In one of a file they are piece files in a folder of the track's own
//! ([super::own_files]): this counts them alike, and hands the numbers of those that go to the track's writer, which names them
//! in its chain before their files are deleted.
//!
//! The bound of the project ([MemoryBound](crate::MemoryBound)) stands above the rules and counts these pieces with its own: it
//! takes the oldest, kept or not.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, MutexGuard, Weak};

use eventfull_core::{DroppedSpan, FactRef, KeepRule, KeptStretchOwned, MarkOfJudgeOwned, NamedByOwned, ProjectModel, RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use ww_tape::sink::{MemPiece, MemPieces};
use ww_tape::{ByteSource, Deleted};

use super::judges::{JudgeMark, Judges, NoJudge};
use super::keep_apply::{Going, dropped_span};
use super::keep_window::{Goes, Held, Keeping, Past, Reached, Why};
use super::memory::{InPiece, mem_err};
use super::overview_make::ToGo;
use super::own_copy::{Moving, SentAs};
use super::run::TrackOut;
use crate::error::{Refused, StoreError};
use crate::held_pieces::HeldPieces;
use crate::judge::{JudgeNotice, JudgeNoticeWhat, Undeleted, Unwritten};
use crate::live::{LiveRun, PieceHome, Stopped};
use crate::marks::Marks;
use crate::sink::{MemTapes, SinkError};
use crate::sync::Mutex;
use crate::syncs::Waits;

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
    /// The rule in force holds the window in memory, and the track's folder only what is kept
    in_memory: AtomicBool,
    /// A rule covers the items written now
    covers: AtomicBool,
    /// Held while a chunk is written: the chain moves into the project's between two
    gate: Mutex<Gate>,
    /// The piece files let go of that no close of the chain names yet; none in memory
    to_name: Mutex<Vec<u64>>,
    /// What came of the files handed out to delete, for the chain
    deleted: Mutex<Vec<Deleted<u64, SinkError>>>,
    /// The files that no try deleted so far, each with why
    undeleted: Mutex<BTreeMap<u64, Arc<str>>>,
    /// The pieces in memory that no try moved to a file so far, each with why
    unmoved: Mutex<BTreeMap<u64, Arc<str>>>,
    /// How the writer waited
    waits: Arc<Waits>,
    /// No item from this number on may be in memory, as an entry on the disk says; 0 for none at all
    said_before: AtomicU64,
    /// A look at what is to go is asked for, and not begun
    is_drop_asked: AtomicBool,
    /// What was written when the oldest look that is not done was asked for
    drop_asked_at: AtomicU64,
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

    pub(crate) fn waits(&self) -> &Arc<Waits> {
        &self.waits
    }

    /// No item from this number on may be in memory, as an entry on the disk says; 0 for none at all.
    pub(crate) fn said_before(&self) -> u64 {
        self.said_before.load(Ordering::Acquire)
    }

    pub(super) fn set_said_before(&self, before: u64) {
        self.said_before.store(before, Ordering::Release);
    }

    /// Ask for a look at what is to go; whether none was asked for that is not begun.
    pub(super) fn ask_drop(&self) -> bool {
        !self.is_drop_asked.swap(true, Ordering::AcqRel)
    }

    /// The look asked for begins: what is written from now on needs another.
    pub(super) fn begin_drop(&self) {
        self.is_drop_asked.store(false, Ordering::Release);
    }

    pub(super) fn drop_asked_at(&self) -> u64 {
        self.drop_asked_at.load(Ordering::Acquire)
    }

    pub(super) fn set_drop_asked_at(&self, written: u64) {
        self.drop_asked_at.store(written, Ordering::Release);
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

    /// Whether the next pieces are to be made in memory, where a rule covers them ([Self::covers]).
    pub(crate) fn in_memory(&self) -> bool {
        self.in_memory.load(Ordering::Acquire)
    }

    /// Whether a rule covers the items written now.
    pub(crate) fn covers(&self) -> bool {
        self.covers.load(Ordering::Acquire)
    }

    /// Piece `seq` is a file, or went.
    pub(crate) fn is_moved(&self, seq: u64) {
        self.unmoved.held("no panic holds the pieces not moved").remove(&seq);
    }

    /// The pieces `seqs` are in memory still, as `why` says.
    pub(crate) fn not_moved(&self, seqs: impl IntoIterator<Item = u64>, why: &Arc<str>) {
        let pieces = seqs.into_iter().map(|seq| (seq, Arc::clone(why)));
        self.unmoved.held("no panic holds the pieces not moved").extend(pieces);
    }

    pub(crate) fn unwritten(&self) -> Option<Unwritten> {
        let unmoved = self.unmoved.held("no panic holds the pieces not moved");
        let (_, why) = unmoved.first_key_value()?;
        Some(Unwritten { pieces: unmoved.keys().copied().collect(), why: why.to_string() })
    }

    /// The pieces `seqs` are let go of: the writer names them in its chain's next close.
    pub(crate) fn let_go(&self, seqs: impl IntoIterator<Item = u64>) {
        self.to_name.held("no panic holds the pieces to name").extend(seqs);
    }

    /// The pieces let go of since the last call.
    pub(crate) fn take_let_go(&self) -> Vec<u64> {
        std::mem::take(&mut *self.to_name.held("no panic holds the pieces to name"))
    }

    /// The file of piece `seq` is gone.
    pub(crate) fn is_deleted(&self, seq: u64) {
        self.undeleted.held("no panic holds the pieces not deleted").remove(&seq);
    }

    /// The files of `deleted` are gone: the chain is told at its next cut.
    pub(crate) fn deleted(&self, deleted: Deleted<u64, SinkError>) {
        self.deleted.held("no panic holds the pieces deleted").push(deleted);
    }

    pub(crate) fn take_deleted(&self) -> Vec<Deleted<u64, SinkError>> {
        std::mem::take(&mut *self.deleted.held("no panic holds the pieces deleted"))
    }

    /// The files of the pieces `seqs` are there still, as `why` says.
    pub(crate) fn not_deleted(&self, seqs: impl IntoIterator<Item = u64>, why: &Arc<str>) {
        let pieces = seqs.into_iter().map(|seq| (seq, Arc::clone(why)));
        self.undeleted.held("no panic holds the pieces not deleted").extend(pieces);
    }

    pub(crate) fn undeleted(&self) -> Option<Undeleted> {
        let undeleted = self.undeleted.held("no panic holds the pieces not deleted");
        let (_, why) = undeleted.first_key_value()?;
        Some(Undeleted {
            pieces: undeleted.keys().copied().collect(),
            why: why.to_string(),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Arc<Self> {
        Self::new(1, Marks::default())
    }

    fn new(piece_bytes: u64, marks: Marks) -> Arc<Self> {
        Arc::new(Self {
            changes: AtomicU64::new(0),
            piece_bytes: AtomicU64::new(piece_bytes),
            piece_ticks: i64::MAX.into(),
            in_memory: AtomicBool::new(false),
            covers: AtomicBool::new(false),
            gate: Mutex::new(marks.lock("own.gate"), Gate::Own),
            to_name: Mutex::new(marks.lock("own.to_name"), Vec::new()),
            deleted: Mutex::new(marks.lock("own.deleted"), Vec::new()),
            undeleted: Mutex::new(marks.lock("own.undeleted"), BTreeMap::new()),
            unmoved: Mutex::new(marks.lock("own.unmoved"), BTreeMap::new()),
            waits: Arc::default(),
            said_before: AtomicU64::new(0),
            is_drop_asked: AtomicBool::new(false),
            drop_asked_at: AtomicU64::new(0),
        })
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

/// Add `span` to `spans`, which are in order and apart.
pub(super) fn join_span(spans: &mut Vec<TickSpan>, span: TickSpan) {
    let at = spans.partition_point(|h| h.end() < span.start());
    let touched = spans.iter().skip(at).take_while(|h| h.start() <= span.end()).count();
    let all = spans.iter().skip(at).take(touched).fold(span, |a, h| a.hull(*h));
    spans.splice(at..at + touched, [all]);
}

/// A piece of a chain that is held, with those after it that hold no item: a close may start one for what it says last.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OwnPiece {
    pub seq: u64,
    /// The seq of the last of them, its own without one
    pub(super) last: u64,
    /// When it was finished, counted over all pieces of the project; none while it is written
    pub finished: Option<u64>,
    pub bytes: u64,
    /// None before its first chunk.
    pub items: Option<Items>,
    /// The first start in the piece written after it, where that one follows it in order of tick; none for late items.
    pub next_start: Option<i64>,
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
    home: PieceHome,
    /// Bytes a piece is cut at where no rule says otherwise; None for what the project says
    piece_bytes: Option<u64>,
    live: Weak<LiveRun>,
    /// In order of seq; the last one is being written while [Self::writing]
    pub(super) pieces: VecDeque<OwnPiece>,
    writing: bool,
    /// Bytes of [Self::pieces]
    bytes: u64,
    dropped: u64,
    /// Bytes of every piece ever, and the latest start of an item written
    reached: Reached,
    told: Arc<OwnTold>,
    /// The run whose late items it holds, its backfill run's track; none for a track of a run itself
    pub(super) late_of: Option<RunId>,
    pub(super) keeping: Keeping,
    /// Of a track of a run itself: its late items have the same
    judges: Arc<Judges>,
    /// What was said of judges behind since they last caught up
    said: BTreeSet<JudgeNoticeWhat>,
    /// The kept stretches that an entry counted as not kept in whole, as what is kept was full
    not_kept: BTreeSet<FactRef>,
    /// Of a track of late items, the rule in force on the run it takes them of
    wanted: Option<KeepRule>,
    /// How its chunks are sent into the project's chain; none before its definition is there
    pub(super) sent_as: Option<SentAs>,
    /// How far a move into the project's chain is that failed
    pub(super) moving: Option<Moving>,
    /// The small values of its overview written in this open, until they are joined: [overview_make](super::overview_make) bounds them
    pub(super) small_values: BTreeMap<eventfull_core::HeadRef, eventfull_core::OverviewNodesOwned>,
    /// Small values asked for to be joined, and those of them read from the file
    #[cfg(test)]
    pub(crate) small_read: (u64, u64),
    /// The pieces in memory asked to become files
    asked: BTreeSet<u64>,
    /// A piece was finished, or what is kept changed, since the last look for those to ask
    is_to_ask: bool,
}

/// What a new chain is made for.
pub(crate) struct OwnAsk<'a> {
    pub key: OwnKey,
    /// Where its pieces go: memory, or a folder.
    pub home: PieceHome,
    /// Bytes a piece is cut at where no rule says otherwise; None for what the project says.
    pub piece_bytes: Option<u64>,
    pub live: &'a Arc<LiveRun>,
    /// The run it takes the late items of.
    pub late_of: Option<RunId>,
    /// The track's clock, for the ages of its rules.
    pub clock: Option<eventfull_time::Clock>,
    pub marks: Marks,
}

/// Pieces of a track's folder to move there from memory.
pub(crate) struct ToWrite {
    pub dir: std::path::PathBuf,
    pub held: HeldPieces,
    pub seqs: Vec<u64>,
    pub told: Arc<OwnTold>,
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
    /// What a person is to be told of judges, oldest first, at most [NOTICES_MAX]
    notices: VecDeque<JudgeNotice>,
}

/// Notices of judges kept for a host that does not take them; past it the oldest goes.
const NOTICES_MAX: usize = 256;

impl OwnChains {
    pub(crate) fn new(piece_bytes: u64) -> Self {
        Self { piece_bytes, ..Self::default() }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chains.is_empty()
    }

    /// A chain for a new track, with no piece yet: what its writer reads of its rules.
    pub(crate) fn add(&mut self, ask: OwnAsk<'_>) -> Result<Arc<OwnTold>, StoreError> {
        let in_files = matches!(ask.home, PieceHome::Folder(_));
        // a folder's track is written again by a run reopened: its judges are those it had
        let judges = match self.chains.remove(&ask.key) {
            Some(c) if !in_files || c.writing => {
                self.chains.insert(ask.key, c);
                return Err(StoreError::Refused(Refused::Exists));
            }
            c => c.map(|c| c.judges).unwrap_or_default(),
        };
        let told = OwnTold::new(ask.piece_bytes.unwrap_or(self.piece_bytes), ask.marks);
        let chain = OwnChain {
            home: ask.home,
            piece_bytes: ask.piece_bytes,
            live: Arc::downgrade(ask.live),
            pieces: VecDeque::new(),
            writing: true,
            bytes: 0,
            dropped: 0,
            reached: Reached::default(),
            told: Arc::clone(&told),
            late_of: ask.late_of,
            keeping: Keeping::new(ask.clock, in_files),
            judges,
            said: BTreeSet::new(),
            not_kept: BTreeSet::new(),
            small_values: BTreeMap::new(),
            #[cfg(test)]
            small_read: (0, 0),
            wanted: None,
            sent_as: None,
            moving: None,
            asked: BTreeSet::new(),
            is_to_ask: false,
        };
        self.chains.insert(ask.key, chain);
        Ok(told)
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

    /// The pieces of each of run `run`'s chains in memory that hold one.
    pub(crate) fn pieces_of(&self, run: RunId) -> Vec<(TrackId, MemPieces)> {
        let chains = self.of_run(run).filter(|(_, c)| !c.pieces.is_empty());
        chains.filter_map(|(track, c)| Some((track, c.home.memory()?.tapes.memory.clone()))).collect()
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

    /// Take the rules and the kept stretches of the track `key` from `model`, or of every track for None: a writer whose track
    /// has others now is told to look.
    pub(super) fn take_rules(&mut self, model: &ProjectModel, key: Option<OwnKey>) {
        let piece_bytes = self.piece_bytes;
        let chains = self.chains.iter_mut().filter(|(k, _)| key.is_none_or(|key| key == **k));
        for ((run, track), c) in chains {
            let track = TrackId(*track);
            let keep = |run: &RunId| model.state.runs.get(run).map(|r| &r.keep);
            let rules = keep(run).and_then(|k| k.rules.get(&track)).map_or(&[][..], Vec::as_slice);
            let of = c.late_of.and_then(|of| keep(&of)?.rule(track).map(|r| r.rule.clone()));
            // a stretch kept of the track's own run holds its late items too
            let mut held = keep(run).map_or_else(Vec::new, |k| k.held(track));
            for span in c.late_of.and_then(|of| keep(&of)).into_iter().flat_map(|k| k.held(track)) {
                join_span(&mut held, span);
            }
            // the piece being written is the next one until it has a chunk
            let next_piece = c.pieces.back().map_or(0, |p| if p.items.is_some() { p.last + 1 } else { p.seq });
            let changed = c.keeping.set(rules, held, next_piece, c.reached) || c.wanted != of;
            c.wanted = of;
            c.is_to_ask = true;
            // from where a rule covers is told too
            c.tell(piece_bytes);
            if changed {
                c.told.changes.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    /// [Self::take_rules] for the track `key`, whose chain is written again after the project was opened: the stretches that were let
    /// go before count as let go now, as no entry says how far the track was written then.
    pub(super) fn take_rules_again(&mut self, model: &ProjectModel, key: OwnKey) {
        let Some(c) = self.chains.get_mut(&key) else { return };
        let runs = [Some(key.0), c.late_of].into_iter().flatten();
        let keeps = runs.filter_map(|run| model.state.runs.get(&run)).map(|r| &r.keep);
        let let_go = keeps.flat_map(|k| k.kept.values()).filter(|k| !k.held).flat_map(|k| &k.spans);
        c.keeping.let_go_before(let_go.filter(|s| s.track.0 == key.1).map(|s| s.span), c.reached);
        if let Some(judges) = model.state.runs.get(&key.0).and_then(|r| r.keep.judges.get(&TrackId(key.1))) {
            Arc::make_mut(&mut c.judges).take_up(judges);
        }
        self.take_rules(model, Some(key));
    }

    /// The stretch `kept` keeps its ticks from now on, its late items too. False when the stretches are to be taken anew
    /// ([Self::take_rules]).
    pub(super) fn keep(&mut self, kept: &KeptStretchOwned) -> bool {
        let mut room = true;
        for ((run, track), c) in &mut self.chains {
            if *run == kept.run || c.late_of == Some(kept.run) {
                for s in kept.spans.iter().filter(|s| s.track.0 == *track) {
                    room &= c.keeping.keep(s.span);
                    c.is_to_ask = true;
                }
            }
        }
        room
    }

    /// The pieces in memory of the track `key` that are to be files now and were not asked for yet.
    pub(super) fn take_to_write(&mut self, key: OwnKey) -> Result<Option<ToWrite>, StoreError> {
        self.chains.get_mut(&key).map_or(Ok(None), OwnChain::take_to_write)
    }

    /// Whether pieces of the track `key` are to go now ([Keeping::batch]); false for a chain no longer written.
    /// Whether the track `key` needs a look at what is to go: a batch is due, or a mark of a judge waits for what it made.
    pub(super) fn needs_drop(&mut self, key: OwnKey, now: Tick) -> bool {
        self.change_judges(key, |j| !j.waiting().is_empty()).unwrap_or(false) || self.has_batch(key, now)
    }

    /// Bytes written to the track `key` in this open, and the window of the rule in force.
    pub(super) fn written(&self, key: OwnKey) -> (u64, Option<u64>) {
        let window = |c: &OwnChain| c.keeping.in_force().and_then(|r| r.window.bytes).map(Bytes::get);
        self.chains.get(&key).map_or((0, None), |c| (c.reached.written, window(c)))
    }

    pub(super) fn has_batch(&mut self, key: OwnKey, now: Tick) -> bool {
        let Some(reached) = self.reached(key) else { return false };
        let judges = self.judges_of(key);
        let Some(c) = self.chains.get_mut(&key) else { return false };
        let has_batch = !c.batch(reached, &judges, now).is_empty();
        self.look_at_waits(key, &judges);
        has_batch
    }

    /// The track whose judges the track `key` has: of late items that of the run they came late to.
    pub(super) fn judged_as(&self, (run, track): OwnKey) -> OwnKey {
        let late_of = self.chains.get(&(run, track)).and_then(|c| c.late_of);
        (late_of.unwrap_or(run), track)
    }

    fn judges_of(&self, key: OwnKey) -> Arc<Judges> {
        self.chains.get(&self.judged_as(key)).map(|c| Arc::clone(&c.judges)).unwrap_or_default()
    }

    /// Say that judges are behind when half of what may wait for them does, and stop the run where its rule says so.
    fn look_at_waits(&mut self, key: OwnKey, judges: &Judges) {
        let of = self.judged_as(key);
        let Some(c) = self.chains.get_mut(&key) else { return };
        let Some(waits) = c.keeping.waits_now() else { return };
        if waits.bytes <= waits.max / 4 {
            // they caught up
            c.said.clear();
        }
        if waits.bytes > waits.max / 2 {
            self.say(key, self.behind(key, judges), JudgeNoticeWhat::HalfWaits);
        }
        if waits.stops {
            let behind = self.behind(key, judges);
            self.say(key, behind.clone(), JudgeNoticeWhat::Stopped);
            if let Some(live) = self.chains.get(&of).and_then(|c| c.live.upgrade()) {
                live.stop(Stopped { track: TrackId(key.1), judges: behind, wait_max: waits.max });
            }
        }
    }

    /// The judges that the oldest piece waiting of the track `key` waits for.
    fn behind(&self, key: OwnKey, judges: &Judges) -> Vec<String> {
        let Some(c) = self.chains.get(&key) else { return Vec::new() };
        let spans = c.pieces.iter().filter(|p| !p.going).filter_map(|p| dropped_span(p.items?, p.bytes, p.next_start));
        spans.map(|s| judges.behind(s.span.end())).find(|b| !b.is_empty()).unwrap_or_default()
    }

    /// Say `what` of the judges `behind` of the track `key`, once until they caught up.
    pub(super) fn say(&mut self, key: OwnKey, behind: Vec<String>, what: JudgeNoticeWhat) {
        let Some(c) = self.chains.get_mut(&key) else { return };
        let Some(waits) = c.keeping.waits_now() else { return };
        if !c.said.insert(what) {
            return;
        }
        if self.notices.len() >= NOTICES_MAX {
            self.notices.pop_front();
        }
        self.notices.push_back(JudgeNotice {
            run: key.0,
            track: TrackId(key.1),
            judges: behind,
            waiting: Bytes::new(waits.bytes),
            wait_max: Bytes::new(waits.max),
            what,
        });
    }

    /// Whether the run of the track `key` stopped as a judge was behind.
    pub(super) fn is_stopped(&self, key: OwnKey) -> bool {
        let live = self.chains.get(&self.judged_as(key)).and_then(|c| c.live.upgrade());
        live.is_some_and(|l| l.stopped().is_some())
    }

    pub(super) fn take_notices(&mut self) -> Vec<JudgeNotice> {
        self.notices.drain(..).collect()
    }

    /// A judge `name` of the track `key` begins ([Judges::join]); None for a track in no chain of its own.
    pub(super) fn add_judge(&mut self, key: OwnKey, name: &str) -> Option<Result<(u64, Option<Tick>), NoJudge>> {
        let of = self.judged_as(key);
        self.chains.get_mut(&of).map(|c| Arc::make_mut(&mut c.judges).join(name))
    }

    /// Change the judges of the track `key` by `change`; None for a track in no chain of its own.
    pub(super) fn change_judges<R>(&mut self, key: OwnKey, change: impl FnOnce(&mut Judges) -> R) -> Option<R> {
        let of = self.judged_as(key);
        self.chains.get_mut(&of).map(|c| change(Arc::make_mut(&mut c.judges)))
    }

    /// The tracks with a judge whose mark waits for what run `run` was handed.
    pub(super) fn judges_waiting_for(&self, run: RunId) -> Vec<OwnKey> {
        self.chains.iter().filter(|(_, c)| c.judges.wait_for(run)).map(|(key, _)| *key).collect()
    }

    /// The judges of the track `key` as they may be written down; None for a track in no chain of its own.
    pub(super) fn judges_to_write(&self, key: OwnKey) -> Option<Vec<MarkOfJudgeOwned>> {
        self.chains.get(&self.judged_as(key)).map(|c| c.judges.to_write())
    }

    /// The judges of the track `key`, the one furthest behind first.
    pub(super) fn judge_marks(&self, key: OwnKey) -> Vec<JudgeMark> {
        self.judges_of(key).marks()
    }

    /// What the track `key` holds: all its bytes, and those past the window of its rule; None for one in no chain of its own.
    pub(super) fn holds(&self, key: OwnKey) -> Option<(u64, Past)> {
        let c = self.chains.get(&key)?;
        let judges = self.judges_of(key);
        let reached = self.reached(key).unwrap_or(c.reached);
        Some((c.bytes_staying(), c.keeping.past(&c.held(reached, &judges)).unwrap_or_default()))
    }

    /// How far the track `key` is written, late items being as old as the newest of their track says, in whichever run that
    /// is; None while no piece of it may go: its rule changed on the run it takes late items of, and its writer did not take
    /// that one yet.
    fn reached(&self, key: OwnKey) -> Option<Reached> {
        let has_its_rule = |c: &OwnChain| c.late_of.is_none() || c.wanted == c.keeping.in_force();
        let c = self.chains.get(&key).filter(|c| c.writing && self.pauses == 0 && has_its_rule(c))?;
        let of = c.late_of.and_then(|of| self.chains.get(&(of, key.1))?.reached.newest);
        Some(Reached { newest: c.reached.newest.max(of), ..c.reached })
    }

    /// The pieces of the track `key` that [Self::mark] would mark now, for what is made of them first.
    pub(super) fn going(&mut self, key: OwnKey, now: Tick) -> Vec<ToGo> {
        let (reached, judges) = (self.reached(key), self.judges_of(key));
        let Some((reached, c)) = reached.zip(self.chains.get_mut(&key)) else {
            return Vec::new();
        };
        let (home, is_late) = (c.home.clone(), c.late_of.is_some());
        let going: Vec<_> = c.batch(reached, &judges, now).into_iter().map(|g| (*g.piece, g.rule.rule.clone())).collect();
        let to_go = going.into_iter().filter_map(|(p, rule)| {
            Some(ToGo {
                seq: p.seq,
                home: home.clone(),
                gone: dropped_span(p.items?, p.bytes, p.next_start)?,
                age: c.keeping.age_ticks(&rule.window),
                rule,
                is_late,
            })
        });
        to_go.collect()
    }

    /// Mark the pieces of the track `key` to go now that `is_ready` says so of, if any: what entries are to say of them, the pieces
    /// of one rule and reason together. Another goes with a later batch.
    pub(super) fn mark(&mut self, key: OwnKey, now: Tick, is_ready: impl Fn(u64) -> bool) -> Vec<Going> {
        let (reached, judges) = (self.reached(key), self.judges_of(key));
        let in_files = self.chains.get(&key).is_some_and(|c| matches!(c.home, PieceHome::Folder(_)));
        let judges = if in_files { Arc::new(judges.as_synced()) } else { judges };
        let Some((reached, c)) = reached.zip(self.chains.get_mut(&key)) else {
            return Vec::new();
        };
        let mut going: Vec<Going> = Vec::new();
        for g in c.batch(reached, &judges, now).into_iter().filter(|g| is_ready(g.piece.seq)) {
            // a piece without items is in no batch
            let Some(span) = g.piece.items.and_then(|items| dropped_span(items, g.piece.bytes, g.piece.next_start)) else {
                continue;
            };
            let behind = if g.why == Why::Unjudged {
                judges.behind(span.span.end())
            } else {
                Vec::new()
            };
            if let Some(e) = going.iter_mut().find(|e| e.rule.by == g.rule.by && e.why == g.why && e.behind == behind) {
                e.spans.push(span);
                e.seqs.push(g.piece.seq);
            } else {
                going.push(Going {
                    spans: vec![span],
                    seqs: vec![g.piece.seq],
                    rule: g.rule.clone(),
                    why: g.why,
                    behind,
                });
            }
        }
        for p in c.pieces.iter_mut().filter(|p| going.iter().any(|g| g.seqs.contains(&p.seq))) {
            p.going = true;
        }
        going
    }

    /// The stretches of `held` that lose a part of what the track `key` holds as `spans` go and that [Self::told_not_kept] does not
    /// name yet.
    pub(super) fn not_told<'a>(
        &self,
        key: OwnKey,
        spans: &[DroppedSpan],
        held: impl Iterator<Item = (FactRef, TickSpan, &'a NamedByOwned)>,
    ) -> Vec<(FactRef, TickSpan, &'a NamedByOwned)> {
        let Some(c) = self.chains.get(&key) else { return Vec::new() };
        let is_new = |at: &FactRef, span: &TickSpan| !c.not_kept.contains(at) && spans.iter().any(|s| s.span.overlaps(*span));
        held.filter(|(at, span, _)| is_new(at, span)).collect()
    }

    /// Entries counted the stretches `told` as not kept in whole; those that `is_there` is false of are forgotten.
    pub(super) fn told_not_kept(&mut self, key: OwnKey, told: impl IntoIterator<Item = FactRef>, is_there: impl Fn(&FactRef) -> bool) {
        if let Some(c) = self.chains.get_mut(&key) {
            c.not_kept.extend(told);
            c.not_kept.retain(is_there);
        }
    }

    /// The pieces `seqs` of the track `key`, marked to go, stay: their entry was not written.
    pub(super) fn unmark(&mut self, key: OwnKey, seqs: &[u64]) {
        let pieces = self.chains.get_mut(&key).into_iter().flat_map(|c| &mut c.pieces);
        for p in pieces.filter(|p| seqs.contains(&p.seq)) {
            p.going = false;
        }
    }

    /// The pieces `seqs` of the track `key` go: an entry named them.
    pub(super) fn let_go(&mut self, key: OwnKey, seqs: &[u64]) -> Result<(), StoreError> {
        let Some(c) = self.chains.get_mut(&key) else { return Ok(()) };
        c.keeping.batch_done();
        c.let_go(TrackId(key.1), |p| seqs.contains(&p.seq)).map(|_| ())
    }

    /// Whether the track `key` holds items that no rule covers: recorded before the one set now, they stay whatever it says.
    pub(super) fn has_items_without_rule(&self, key: OwnKey) -> bool {
        let Some(c) = self.chains.get(&key) else { return false };
        // its open items alone: recorded before the rule that waits for its first one
        let open = || !c.keeping.covers_any() && c.live.upgrade().is_some_and(|l| l.has_open(TrackId(key.1)));
        c.keeping.starts_without_rule(&c.pieces).unwrap_or_else(open)
    }

    /// Each track that holds bytes past the window of its rule: how many, and what keeps them.
    pub(super) fn held_past_rule(&self) -> Vec<(OwnKey, Past)> {
        let of = |(key, c): (&OwnKey, &OwnChain)| {
            let reached = self.reached(*key).unwrap_or(c.reached);
            let judges = self.judges_of(*key);
            let past = c.keeping.past(&c.held(reached, &judges))?;
            (past.kept > 0 || past.without_rule > 0 || past.waiting > 0).then_some((*key, past))
        };
        self.chains.iter().filter(|(_, c)| c.writing).filter_map(of).collect()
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

    /// Every piece held in memory.
    pub(super) fn pieces(&self) -> Result<Vec<MemPiece>, StoreError> {
        let mut out = Vec::new();
        for (c, home) in self.chains.values().filter_map(|c| Some((c, c.home.memory()?))) {
            for p in &c.pieces {
                for seq in p.seq..=p.last {
                    out.extend(home.tapes.memory.get(&seq).map_err(mem_err("listing the pieces"))?);
                }
            }
        }
        Ok(out)
    }

    /// Every chain in memory whose track is in the project: its pieces, how its chunks are sent into the project's chain, its bytes.
    pub(super) fn to_copy(&self) -> Vec<(OwnKey, MemTapes, SentAs, u64)> {
        let of = |(key, c): (&OwnKey, &OwnChain)| Some((*key, c.home.memory()?.tapes.clone(), c.sent_as?, c.bytes));
        self.chains.iter().filter_map(of).collect()
    }

    /// Track `key` lies in the project's chain now, whole: its own is let go. The run that readers look at.
    pub(super) fn moved(&mut self, key: OwnKey) -> Option<Arc<LiveRun>> {
        let c = self.chains.remove(&key)?;
        *self.moved.entry(key.0).or_default() += c.dropped + 1;
        c.home.gone().clear();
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
    /// What a move into the project's chain reads and holds; None for a track not in the project yet, and for one in files.
    pub(super) fn to_move(&self) -> Option<(MemTapes, Arc<OwnTold>, SentAs)> {
        Some((self.home.memory()?.tapes.clone(), Arc::clone(&self.told), self.sent_as?))
    }

    /// Its folder, the pieces of it that are in memory, and what its writer and it share; None for a chain in memory.
    pub(super) fn folder(&self) -> Option<ToWrite> {
        let PieceHome::Folder(folder) = &self.home else { return None };
        Some(ToWrite {
            dir: folder.dir().to_path_buf(),
            held: folder.held().clone(),
            seqs: Vec::new(),
            told: Arc::clone(&self.told),
        })
    }

    /// The pieces in memory that are to be files now, those asked for before left out; they count as asked for from now on.
    fn take_to_write(&mut self) -> Result<Option<ToWrite>, StoreError> {
        if !std::mem::take(&mut self.is_to_ask) {
            return Ok(None);
        }
        let Some(mut to) = self.folder() else { return Ok(None) };
        let here = to.held.seqs()?;
        self.asked.retain(|seq| here.binary_search(seq).is_ok());
        let pieces = self.pieces.iter().filter(|p| p.finished.is_some() && !p.going && self.keeping.is_for_disk(p));
        let seqs = pieces.flat_map(|p| p.seq..=p.last);
        to.seqs = seqs.filter(|seq| here.binary_search(seq).is_ok() && !self.asked.contains(seq)).collect();
        self.asked.extend(&to.seqs);
        Ok((!to.seqs.is_empty()).then_some(to))
    }

    /// The numbers of the pieces in memory only: those that a kept stretch names, and the others, each oldest first.
    pub(super) fn left(&self) -> Result<(Vec<u64>, Vec<u64>), StoreError> {
        let here = self.folder().map_or(Ok(Vec::new()), |to| to.held.only_here())?;
        let named = self.pieces.iter().filter(|p| self.keeping.is_named(p));
        let named: BTreeSet<u64> = named.flat_map(|p| p.seq..=p.last).collect();
        Ok(here.into_iter().partition(|seq| named.contains(seq)))
    }

    /// The numbers of the pieces in memory only, and those of them with items as they go by `rule`, oldest first.
    pub(super) fn in_memory_only(&self, rule: &KeepRule) -> Result<(Vec<u64>, Vec<ToGo>), StoreError> {
        let Some(to) = self.folder() else {
            return Ok((Vec::new(), Vec::new()));
        };
        let here = to.held.only_here()?;
        let held = self.pieces.iter().filter(|p| here.binary_search(&p.seq).is_ok());
        let held: Vec<OwnPiece> = held.copied().collect();
        let to_go = held.iter().filter_map(|p| {
            Some(ToGo {
                seq: p.seq,
                home: self.home.clone(),
                gone: dropped_span(p.items?, p.bytes, p.next_start)?,
                age: self.keeping.age_ticks(&rule.window),
                rule: rule.clone(),
                is_late: self.late_of.is_some(),
            })
        });
        Ok((held.iter().map(|p| p.seq).collect(), to_go.collect()))
    }

    /// Whether a writer adds to it.
    pub(crate) fn is_written(&self) -> bool {
        self.writing
    }

    /// Pieces that went from it, for whatever reason: a reader of its run reads it again when they change.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }

    fn bytes_staying(&self) -> u64 {
        let going: u64 = self.pieces.iter().filter(|p| p.going).map(|p| p.bytes).sum();
        self.bytes - going
    }

    fn held<'a>(&'a self, reached: Reached, judges: &'a Judges) -> Held<'a> {
        Held { pieces: &self.pieces, bytes: self.bytes, reached, judges }
    }

    /// The pieces to go now, the track being written up to `reached` and the wall time `now`.
    fn batch<'a>(&'a mut self, reached: Reached, judges: &'a Judges, now: Tick) -> Vec<Goes<'a>> {
        let held = Held { pieces: &self.pieces, bytes: self.bytes, reached, judges };
        self.keeping.batch(&held, now)
    }

    /// Tell the writer how its pieces are cut: as its rules say, else at `piece_bytes`.
    fn tell(&self, piece_bytes: u64) {
        let (bytes, ticks) = self.keeping.piece_max(self.piece_bytes.unwrap_or(piece_bytes));
        self.told.piece_bytes.store(bytes, Ordering::Release);
        self.told.piece_ticks.store(ticks, Ordering::Release);
        self.told.in_memory.store(self.keeping.holds_in_memory(), Ordering::Release);
        self.told.covers.store(self.keeping.covers_any(), Ordering::Release);
    }

    /// Its writer wrote into piece `seq`, a chunk of `items` when given; pieces before it are finished, at `stamp`. Whether
    /// one was.
    pub(super) fn wrote(&mut self, seq: u64, items: Option<Items>, stamp: &mut u64) -> Result<bool, StoreError> {
        let cut = self.pieces.back().is_none_or(|p| p.last < seq);
        if cut {
            self.is_to_ask = true;
            self.finish_last(stamp)?;
            self.pieces.push_back(OwnPiece {
                seq,
                last: seq,
                finished: None,
                bytes: 0,
                items: None,
                next_start: None,
                chunks: 0,
                going: false,
            });
        }
        if let Some(new) = items {
            self.reached.newest = self.reached.newest.max(Some(new.starts.1));
            // late items lie in any order: what one piece holds says nothing of the ticks up to the next one's
            let is_first = self.late_of.is_none() && self.pieces.back().is_some_and(|p| p.items.is_none());
            let before = self.pieces.len().checked_sub(2).and_then(|i| self.pieces.get_mut(i));
            if let Some(before) = before.filter(|p| is_first && p.items.is_some()) {
                before.next_start = Some(new.starts.0);
            }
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
        let newest = self.newest()?;
        if let Some((p, newest)) = self.pieces.back_mut().zip(newest) {
            p.last = p.last.max(newest);
        }
        self.finish_last(stamp)
    }

    /// A closed chain is written again by the run `live`, from its last piece on: where its pieces are, what its writer and it
    /// share, the first start in that piece. None for one that the bound left no piece.
    pub(super) fn reopened(&mut self, live: &Arc<LiveRun>) -> Option<(PieceHome, Arc<OwnTold>, Option<i64>)> {
        let last = self.pieces.back_mut()?;
        last.finished = None;
        let first = last.items.map(|i| i.starts.0);
        self.writing = true;
        self.live = Arc::downgrade(live);
        self.said.clear();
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
            bytes += size_of(&self.home, seq)?;
        }
        self.bytes = self.bytes - p.bytes + bytes;
        self.reached.written += bytes.saturating_sub(p.bytes);
        p.bytes = bytes;
        Ok(())
    }

    /// The number of the newest piece there is; None without one.
    fn newest(&self) -> Result<Option<u64>, StoreError> {
        match &self.home {
            PieceHome::Memory(home) => Ok(home.tapes.memory.keys().map_err(mem_err("listing the pieces"))?.last().copied()),
            PieceHome::Folder(folder) => folder.newest(),
            PieceHome::File(_) => Ok(None),
        }
    }

    fn finish_last(&mut self, stamp: &mut u64) -> Result<(), StoreError> {
        self.size_last()?;
        if let Some(p) = self.pieces.back_mut().filter(|p| p.finished.is_none()) {
            p.finished = Some(*stamp);
            *stamp += 1;
        }
        Ok(())
    }

    /// Let go of the pieces `goes` is true of: readers are told first, then the bytes are freed, those of a file once the chain's
    /// writer named it. What went.
    pub(super) fn let_go(&mut self, track: TrackId, goes: impl Fn(&OwnPiece) -> bool) -> Result<Vec<OwnPiece>, StoreError> {
        let (gone, held): (VecDeque<OwnPiece>, VecDeque<OwnPiece>) = std::mem::take(&mut self.pieces).into_iter().partition(goes);
        self.pieces = held;
        let Some(last) = gone.back() else { return Ok(Vec::new()) };
        self.keeping.went();
        let first = self.pieces.front().map_or(last.last + 1, |p| p.seq);
        // what lay before the first piece held went with the pieces that held something
        let told = self.home.gone();
        if gone.iter().any(|p| p.seq < first) {
            told.drop_before(first);
        }
        if last.seq > first {
            told.drop_between(gone.iter().filter(|p| p.seq > first).map(|p| p.seq..p.last + 1));
        }
        if let Some(live) = self.live.upgrade() {
            live.drop_own_pieces(track);
        }
        for p in &gone {
            self.bytes -= p.bytes;
            self.dropped += 1;
            match &self.home {
                PieceHome::Memory(home) => {
                    for seq in p.seq..=p.last {
                        home.tapes.memory.remove(&seq).map_err(mem_err("dropping a piece"))?;
                    }
                }
                PieceHome::Folder(folder) => {
                    for seq in p.seq..=p.last {
                        folder.held().remove(seq)?;
                        self.told.is_moved(seq);
                    }
                    self.told.let_go(p.seq..=p.last);
                }
                PieceHome::File(_) => {}
            }
        }
        Ok(gone.into())
    }

    /// The first start of an item held; None without one.
    pub(super) fn first_tick(&self) -> Option<i64> {
        self.pieces.iter().find_map(|p| p.items).map(|i| i.starts.0)
    }
}

/// Bytes of piece `seq` at `home`; 0 for one that is not there.
fn size_of(home: &PieceHome, seq: u64) -> Result<u64, StoreError> {
    match home {
        PieceHome::Memory(home) => {
            let tape = home.tapes.memory.get(&seq).map_err(mem_err("listing the pieces"))?;
            tape.map_or(Ok(0), |t| t.size()).map_err(mem_err("sizing a piece"))
        }
        PieceHome::Folder(folder) => folder.size_of(seq),
        PieceHome::File(_) => Ok(0),
    }
}
