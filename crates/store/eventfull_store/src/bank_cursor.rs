//! Reads a bank of digital signals of one run from a tick on, and goes on as the run grows: what a feed sends from
//! ([BankCursor]).
//!
//! It is to a bank what a [RunCursor](crate::RunCursor) is to other tracks, with ticks in place of item numbers: a bank says what its
//! signals are at every tick, and where nothing changes there is no item to count.

use std::sync::Arc;
use std::task::{Context, Poll, ready};

use eventfull_core::{RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::levels::BankShape;

use crate::bank::{BankReader, OpenBank};
use crate::error::{Refused, StoreError};
use crate::read::ChunkRef;
use crate::readers::{Behind, Pressure, Reader, ReaderStats, TrackLag};
use crate::run_cursor::{OpenItems, RunEnd, Written, has_file, too_long};
use crate::store::{Change, HeldRun, Look, Store, Subscription};

/// Reads a bank of digital signals of a run, written now or closed, each stretch of time once and in order.
///
/// It gives the sealed chunks, then what the writer holds open up to where that says every change is in
/// ([BankWriter::advance](crate::BankWriter::advance)). What follows a [BankHeld::Gap], or begins the reading, states the levels anew: both
/// a chunk and the open changes say what every signal is where they start.
///
/// Under [Pressure::RealTime] a reader too far behind goes on right before the newest known tick, and hears of the gap. What lay
/// open when the cursor last gave nothing is never left out for what came after.
pub struct BankCursor {
    store: Arc<Store>,
    run: RunId,
    track: TrackId,
    held: HeldRun,
    changes: Subscription,
    pressure: Pressure,
    /// The bank as of the last look, without the chunks that end before `at`
    bank: BankReader,
    /// Everything before it was given or named as missing; None before anything was
    at: Option<i64>,
    /// The start and the first item of the last chunk given: the next comes after it
    given: Option<(i64, u64)>,
    /// What the signals are at `at` was told: nothing is missing since
    told: bool,
    /// It was too far behind, and what it goes on at is to come before it is left out too
    skipped: bool,
    /// Up to where the changes lay open when it last gave nothing: they are not left out
    owed: i64,
    /// The last look went well
    looked: bool,
    written: Written,
    /// How the run ended, once a look saw it
    over: Option<RunEnd>,
    ended: bool,
    /// What the definitions of the run counted at the last look
    definitions: u64,
    /// What the store's list says of it
    stats: Arc<Reader>,
}

/// What a [BankCursor] gives next.
#[derive(Debug, Clone)]
pub enum BankHeld {
    /// A sealed chunk as the store holds it, not checked. What is before `from` was given already.
    Chunk {
        /// From when on it is to be read: its own start or later.
        from: Tick,
        /// Its end.
        to: Tick,
        /// Its block.
        bytes: Arc<[u8]>,
    },
    /// Changes that no chunk holds yet.
    Open {
        /// From when on they are to be read.
        from: Tick,
        /// Every change before it is in. Those from there on are not to be told yet.
        to: Tick,
        /// The levels and the changes.
        bank: Arc<OpenBank>,
    },
    /// No signal changed up to there since what was given last.
    Quiet(Tick),
    /// Nothing is known from what was given last to the next.
    Gap(BankGap),
    /// The bank ended.
    End,
}

/// Why a stretch of a bank is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankGap {
    /// The reader was too far behind, and the [Pressure] left it out.
    Skipped,
    /// A memory limit or a keep rule dropped it.
    Dropped,
    /// The track was pruned ([Store::prune_track]).
    Pruned,
    /// Its source paused.
    Paused,
    /// The files have no chunk of it.
    Missing,
}

/// What comes next.
enum Ahead {
    Nothing,
    Gap(BankGap, i64),
    Chunk(ChunkRef),
    Open(Arc<OpenBank>),
    End,
}

impl BankCursor {
    /// A cursor over bank `track` of run `run` from tick `at` on, or from its beginning, that goes on under `pressure` when it is
    /// read slowly.
    ///
    /// # Errors
    ///
    /// For a track that is no bank ([Refused::WrongKind]), one the run does not have or whose stream file is gone.
    pub fn new(store: Arc<Store>, (run, track): (RunId, TrackId), at: Option<Tick>, pressure: Pressure) -> Result<Self, StoreError> {
        let changes = store.subscribe();
        let mut held = store.read_run(run)?;
        has_file(&mut held, run, track)?;
        if held.chain_of(track).described().track_by_id(track).is_none() {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: track }));
        }
        let at = at.map(|t| t.0);
        let bank = held.bank_from(track, at.unwrap_or(i64::MIN))?;
        let lag = TrackLag { track, next_item: 0, final_items: 0, skipped: 0, dropped: 0 };
        let stats = store.inner.cursors.add(ReaderStats { run, pressure, tracks: vec![lag] });
        let mut cursor = Self {
            store,
            run,
            track,
            held,
            changes,
            pressure,
            bank,
            at,
            given: None,
            told: false,
            skipped: false,
            owed: i64::MIN,
            looked: false,
            written: Written::Still,
            over: None,
            ended: false,
            definitions: 0,
            stats,
        };
        cursor.look()?;
        Ok(cursor)
    }

    /// Each signal's width and levels.
    pub fn shape(&self) -> &BankShape {
        self.bank.shape()
    }

    /// The first tick not known yet as of the last look; None while nothing is known.
    pub fn known_to(&self) -> Option<Tick> {
        Some(self.bank.known_to()).filter(|t| *t > i64::MIN).map(Tick)
    }

    /// How many definitions the run had at the last look ([RunCursor::definitions](crate::RunCursor::definitions)).
    pub fn definitions(&self) -> u64 {
        self.definitions
    }

    /// How the run ended, as the cursor first saw it; None while it is written.
    pub fn end(&self) -> Option<RunEnd> {
        self.over.clone()
    }

    /// Whether something lies open that a call with [OpenItems::Take] would give.
    pub fn has_open(&self) -> bool {
        matches!(self.ahead(), Ahead::Open(_))
    }

    /// Whether what lies open uses up half of what [Pressure::RealTime] lets the reader be behind: it is to take that now.
    pub fn open_due(&self) -> bool {
        let Ahead::Open(_) = self.ahead() else { return false };
        match self.pressure {
            Pressure::Everything => false,
            Pressure::RealTime { behind_max: Behind::Items(max) } => self.items_behind() >= max.div_ceil(2),
            Pressure::RealTime { behind_max: Behind::Ticks(max) } => self.ticks_behind() >= max.max(0) / 2,
        }
    }

    /// What was given last could not be used: the next says what every signal is, as after a gap.
    pub fn restate(&mut self) {
        self.told = false;
    }

    /// What comes next, as the type says; None once the bank ended. Pending wakes the task when the store changes.
    pub fn poll_next(&mut self, cx: &mut Context<'_>, open: OpenItems) -> Poll<Result<Option<BankHeld>, StoreError>> {
        // the chunk whose piece was gone when it was read
        let mut gone = None;
        loop {
            if self.ended {
                return Poll::Ready(Ok(None));
            }
            // in real time an old look decides nothing
            let old = self.pressure != Pressure::Everything && self.over.is_none();
            if !self.looked || (old && self.poll_grown(cx).is_ready()) {
                self.look()?;
            }
            match self.take(open) {
                Ok(Some(held)) => return Poll::Ready(Ok(Some(held))),
                Ok(None) => {}
                // dropped since the last look, which the next one sees
                Err(StoreError::NoLongerHeld { .. }) if gone != Some(self.given) => {
                    gone = Some(self.given);
                    self.look()?;
                    continue;
                }
                Err(e) => return Poll::Ready(Err(e)),
            }
            self.owed = self.bank.known_to();
            ready!(self.poll_grown(cx));
            self.look()?;
        }
    }

    /// Ready once the store says that the run or the project changed.
    fn poll_grown(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        loop {
            // the cursor holds the store, so it is never gone here
            let Look::Changed(changes) = ready!(self.changes.poll_changed(cx)) else {
                return Poll::Ready(());
            };
            let here = changes.iter().any(|c| match c {
                Change::Track { run, track, .. } => *run == self.run && *track == self.track,
                Change::Run { run, .. } | Change::Covered { run } => *run == self.run,
                Change::Project { tracks, .. } => tracks.has(self.track),
            });
            if here {
                return Poll::Ready(());
            }
        }
    }

    /// Looks at the run as it is now.
    fn look(&mut self) -> Result<(), StoreError> {
        self.looked = false;
        // once the end was seen, what was open then is the last: a writer that reopened the run is not followed
        if self.over.is_some() {
            self.looked = true;
            return Ok(());
        }
        let inner = &self.store.inner;
        // the end before the open changes, so none comes after it, and these before the chunks, so a seal leaves none out
        let live = inner.live_of(self.run);
        self.written = Written::of(inner, self.run, live.as_deref());
        self.stats.follow(live.as_ref());
        let open = live.as_ref().map(|l| l.banks_open()).unwrap_or_default();
        if let Some(e) = self.store.refresh_chains(&mut self.held).failed {
            return Err(e);
        }
        self.held.set_open_banks(open);
        let counted = match live.filter(|_| self.written == Written::Still) {
            Some(live) => live.described()?.changes(),
            None => self.held.events.described().changes(),
        };
        // a writer and its files may count differently: what differs is read again, and never goes back
        if counted != self.definitions {
            self.definitions = counted.max(self.definitions + 1);
        }
        let mut bank = self.held.bank_from(self.track, self.at.unwrap_or(i64::MIN))?;
        bank.leave_out(&self.store.dropped_by_rules(self.run, self.track));
        self.bank = bank;
        self.over = self.written.end(&self.store.inner, self.run);
        if let Some(lag) = self.stats.lock().tracks.first_mut() {
            lag.final_items = self.items_end();
        }
        self.looked = true;
        Ok(())
    }

    /// The changes known as of the last look, from the bank's first one on.
    fn items_end(&self) -> u64 {
        let sealed = self.bank.chunks().last().map_or(0, ChunkRef::end_item);
        sealed.saturating_add(self.bank.open().map_or(0, |o| wide(o.ready())))
    }

    /// The first chunk that was not given.
    fn chunk(&self) -> Option<&ChunkRef> {
        self.bank.chunks().iter().find(|c| {
            let is_next = self.given.is_none_or(|given| (c.first_tick, c.first_item) > given);
            // one that ends where the reading is may hold changes of that very tick
            is_next
                && self
                    .at
                    .is_none_or(|at| c.latest_end > at || (c.latest_end == at && c.count > 0 && c.last_tick >= at))
        })
    }

    /// What is open and known, where something is.
    fn open(&self) -> Option<&Arc<OpenBank>> {
        let open = self.bank.open_shared()?;
        let from = self.at.map_or(open.start(), |at| at.max(open.start()));
        (open.known_to() > from).then_some(open)
    }

    fn ahead(&self) -> Ahead {
        let (start, ahead) = match (self.chunk(), self.open()) {
            (Some(chunk), _) => (chunk.first_tick, Ahead::Chunk(*chunk)),
            (None, Some(open)) => (open.start(), Ahead::Open(Arc::clone(open))),
            (None, None) if self.over.is_some() => return Ahead::End,
            (None, None) => return Ahead::Nothing,
        };
        if matches!(ahead, Ahead::Chunk(_)) && self.held.chain_of(self.track).is_pruned() {
            let sealed = self.bank.chunks().last().map_or(start, |c| c.latest_end);
            return Ahead::Gap(BankGap::Pruned, sealed);
        }
        match self.at {
            Some(at) if start > at => return Ahead::Gap(self.cause(at, start), start),
            None if self.is_dropped(i64::MIN, start) => return Ahead::Gap(BankGap::Dropped, start),
            _ => {}
        }
        match self.goes_on_at(start) {
            Some(newest) => Ahead::Gap(BankGap::Skipped, newest),
            None => ahead,
        }
    }

    /// Where a reader goes on that is too far behind: right before the newest known tick.
    fn goes_on_at(&self, start: i64) -> Option<i64> {
        let Pressure::RealTime { behind_max } = self.pressure else {
            return None;
        };
        let from = self.at.unwrap_or(start);
        let newest = self.bank.known_to().saturating_sub(1);
        if self.skipped || from < self.owed || newest <= from {
            return None;
        }
        let too_far = match behind_max {
            Behind::Items(max) => self.items_behind() > max,
            Behind::Ticks(max) => too_long(newest, from, max),
        };
        too_far.then_some(newest)
    }

    /// How many changes were not given yet; those of a chunk given in part count whole.
    fn items_behind(&self) -> u64 {
        let Some(chunk) = self.chunk() else {
            return self.open().map_or(0, |open| wide(open.changes_from(self.at.unwrap_or(i64::MIN))));
        };
        self.items_end().saturating_sub(chunk.first_item)
    }

    fn ticks_behind(&self) -> i64 {
        self.at.map_or(0, |at| self.bank.known_to().saturating_sub(at))
    }

    /// Why nothing is known from `from` to `to`.
    fn cause(&self, from: i64, to: i64) -> BankGap {
        if self.is_dropped(from, to) {
            BankGap::Dropped
        } else if TickSpan::new(Tick(from), Tick(to)).is_some_and(|missing| {
            let paused = self.store.gaps(self.run, self.track);
            paused.iter().any(|span| span.overlaps(missing))
        }) {
            BankGap::Paused
        } else {
            BankGap::Missing
        }
    }

    /// Whether a memory limit or a keep rule dropped something from `from` to `to`.
    fn is_dropped(&self, from: i64, to: i64) -> bool {
        let Some(missing) = TickSpan::new(Tick(from), Tick(to)) else {
            return false;
        };
        let evicted = self.store.evicted(self.run, self.track).into_iter().map(|e| e.span);
        let ruled = self.store.dropped_by_rules(self.run, self.track).into_iter().map(|h| h.span);
        evicted.chain(ruled).any(|span| span.overlaps(missing))
    }

    /// Takes what comes next.
    fn take(&mut self, leave: OpenItems) -> Result<Option<BankHeld>, StoreError> {
        let held = match self.ahead() {
            Ahead::Nothing => return Ok(None),
            Ahead::End => {
                self.ended = true;
                return Ok(Some(BankHeld::End));
            }
            Ahead::Gap(why, to) => {
                self.at = Some(to);
                self.told = false;
                self.skipped = why == BankGap::Skipped;
                self.went_on(Some(why));
                return Ok(Some(BankHeld::Gap(why)));
            }
            Ahead::Chunk(chunk) => {
                let mut bytes = Vec::new();
                self.held.chain_of(self.track).chunk_bytes(&chunk, &mut bytes)?;
                let from = self.at.map_or(chunk.first_tick, |at| at.max(chunk.first_tick));
                self.given = Some((chunk.first_tick, chunk.first_item));
                self.at = Some(chunk.latest_end);
                BankHeld::Chunk {
                    from: Tick(from),
                    to: Tick(chunk.latest_end),
                    bytes: Arc::from(bytes),
                }
            }
            // no chunk comes any more of what a writer that went left open
            Ahead::Open(_) if leave == OpenItems::Leave && self.written != Written::Cut => return Ok(None),
            Ahead::Open(bank) => {
                let (from, to) = (self.at.map_or(bank.start(), |at| at.max(bank.start())), bank.known_to());
                self.at = Some(to);
                if self.told && !bank.is_changed(from, to) {
                    BankHeld::Quiet(Tick(to))
                } else {
                    BankHeld::Open { from: Tick(from), to: Tick(to), bank }
                }
            }
        };
        self.told = true;
        self.skipped = false;
        self.went_on(None);
        Ok(Some(held))
    }

    /// Says in the store's list how far it is, `gap` the reason for what it did not give.
    fn went_on(&self, gap: Option<BankGap>) {
        let left = if self.chunk().is_none() && self.open().is_none() {
            0
        } else {
            self.items_behind()
        };
        if let Some(lag) = self.stats.lock().tracks.first_mut() {
            let next = lag.final_items.saturating_sub(left).max(lag.next_item);
            let count = next - lag.next_item;
            match gap {
                Some(BankGap::Skipped) => lag.skipped += count,
                Some(BankGap::Dropped) => lag.dropped += count,
                Some(BankGap::Pruned | BankGap::Paused | BankGap::Missing) | None => {}
            }
            lag.next_item = next;
        }
    }
}

fn wide(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

impl core::fmt::Debug for BankCursor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BankCursor")
            .field("run", &self.run)
            .field("track", &self.track)
            .field("at", &self.at)
            .field("written", &self.written)
            .finish_non_exhaustive()
    }
}
