//! Reads tracks of one run by item number, and goes on as the run grows: what a feed sends from ([RunCursor]).
//!
//! It takes no lock of the writer for longer than a snapshot does and keeps no item in the store, so a cursor nobody
//! reads costs the writer nothing. [Store::readers] lists it with how far it is. It looks at the run only when the store
//! says that something changed.
//!
//! What it gives is decided from its last look at the run, never from a queue: each track has one piece ahead, a sealed
//! chunk or the open items, and the piece that starts earliest is given.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use eventfull_core::{ChainRef, ProjectState, RunId, RunRecordOwned, TrackId};
use eventfull_time::{At, ClockKey, ClockMap, Ratio64, Rounding, Tick};
use ww_tape::{ItemNum, TrackKindOwned, TrackRepeat};

use crate::clock_graph::{ClockGraph, described_estimates};
use crate::error::{Refused, RunRefused, StoreError};
use crate::files::away::whole;
use crate::layout::{files_dir, stream_file};
use crate::live::{Dropped, LiveRun, LiveTrack, OpenChunk, TrackSnapshot};
use crate::open_series::OpenSeries;
use crate::read::{ChunkRef, ParsedChunk, RunReader};
use crate::readers::{Behind, Pressure, Reader, ReaderStats, TrackLag};
use crate::store::{Change, HeldRun, Inner, Look, Store, Subscription, backfill_of, run_of};
use crate::timeline::NESTED_BACKFILL_DEPTH_MAX;

/// Most times a look begins again because the memory limit of the run dropped a piece while it read: each time the
/// writer has written a piece more, so more than a few in a row is a fault.
const LOOKS_MAX: u32 = 8;

/// Most clocks whose tracks are given in one order through the maps between them. Finding the maps takes a time that
/// grows with the cube of the clocks; tracks of clocks past it take turns.
const JOINED_CLOCKS_MAX: usize = 64;

/// Reads tracks of a run, written now or closed, each item once and in order.
///
/// Only items whose numbers are final are given ([TrackSnapshot::stable_items]). Late items, which went to the run's
/// backfill run, are not of this run and not given: [Self::late_items] counts them.
///
/// Among tracks of one clock the one whose next item starts earliest comes first, a sealed chunk by its first tick, so
/// a reader that merges by time holds little. Clocks that the run's own definitions map to one another count as one;
/// maps that are items of a map track or segments put by hand do not. Tracks of clocks without a map between them take
/// turns.
///
/// Under [Pressure::RealTime] each look decides anew: a track further behind than the reader may be goes on at its newest
/// final item, wherever in a chunk or among the open items that is. So a reader that took all it was given is never
/// further behind. The item it goes on at is given before that track skips again and before items of another track are
/// named as left out. A track that has items and is not too far behind waits while the cursor names left-out items or
/// ends of the others as many times as it reads tracks, then its items come before the next is named, the earliest
/// first of several such tracks. So a reader that never catches up still gets items of every track.
///
/// Items left open with [OpenItems::Leave] count as behind too. A reader that waits for a chunk of them asks
/// [Self::open_items_due] after each call that gave nothing and takes them once it says so. What lay open when the
/// cursor last gave nothing is never left out for what came after: too far behind, those items come first, even with
/// [OpenItems::Leave].
///
/// Where the run is kept in memory, a cursor nobody polls keeps the pieces of its last look from being freed: at most
/// what the memory bound of the project allowed then ([MemoryBound](crate::MemoryBound)), once per such cursor and
/// however long it is stuck.
///
/// A run ends once for a cursor: one reopened after a look saw its end is read on by a new cursor.
///
/// State tracks are refused: their puts are in no chunk and never final.
pub struct RunCursor {
    store: Arc<Store>,
    run: RunId,
    held: HeldRun,
    changes: Subscription,
    pressure: Pressure,
    tracks: Vec<Place>,
    /// Where each track is in `tracks`
    places: BTreeMap<TrackId, usize>,
    /// The clocks of the tracks, each with the order it is in
    clocks: Vec<Joined>,
    /// The order to look at first, so that none waits for another
    turn: usize,
    /// The track to look at first for items nobody gets, so that none waits for another
    gap_turn: usize,
    /// It is a backfill run, whose items come in any order
    unordered: bool,
    /// `clocks` and what each place knows of its track are of the definitions held
    laid_out: bool,
    /// What [RunCursor::definitions] gives, and what the run's definitions counted at the last look
    definitions: (u64, u64),
    /// Where what came late went; empty until the run record is read
    backfills: Vec<Backfill>,
    /// The last look went well
    looked: bool,
    written: Written,
    /// How the run ended, once a look saw it: what that look took of the writer is the last there is
    over: Option<RunEnd>,
    /// What the store's list says of it
    stats: Arc<Reader>,
}

/// Whether the run was written when the cursor looked last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    Still,
    /// What the files hold is all there is
    Ended,
    /// Its writer went without closing it: what the files and the open items hold is all there is
    Cut,
}

/// A run that may hold what came late: the backfill run of the run read, or of the one before it in the list.
#[derive(Debug)]
struct Backfill {
    run: RunId,
    /// The store noted it as such
    noted: bool,
    /// How many items its files hold of each track read, and the state of its files when they were counted: those of one
    /// that nobody writes change with it alone
    in_files: Option<(crate::parts::Stamp, Vec<u64>)>,
}

/// Where a track is read.
#[derive(Debug)]
struct Place {
    track: TrackId,
    next: u64,
    /// A tick `next` does not start before, known without its chunk: its own start after items were left out, that of
    /// the item before it after open items were given
    start: Option<i64>,
    /// The start of `next` itself, read from the chunk it lies within where `start` could not tell how far behind it is
    within: Option<i64>,
    /// Up to where its items are owed, so not skipped: those final and left open when the cursor last gave nothing, and
    /// the one a skip went on at
    left: u64,
    /// How many times another track was named, with no items to give, while this one had some: since it was given last
    passed: usize,
    /// Items that came too late for it, as of the last look
    late: u64,
    /// The writer's side of an events track, kept past the look so that what came late up to the close is counted
    writing: Option<Arc<LiveTrack>>,
    /// Its open items as of the last look
    open: Open,
    ended: bool,
    /// The clock of the track in [RunCursor::clocks]; None when the definitions name none
    clock: Option<usize>,
    /// The period of a series
    period: Option<Ratio64>,
    /// Up to where its writer said that it is written, read before the open items
    covered: Option<i64>,
    /// Every item before this tick is given; only ever moves on
    complete: Option<i64>,
    /// What comes next as of the last look; None when it is to be found
    head: Option<Head>,
}

/// What comes next of a track.
#[derive(Debug, Clone)]
struct Head {
    ahead: Ahead,
    /// The order it is in, and its start there
    order: (usize, i64),
    /// A tick the item after it does not start before, where one is known
    after: Option<i64>,
}

#[derive(Debug, Clone)]
enum Ahead {
    /// Nothing until the run grows
    Nothing,
    /// Items nobody gets, and why: [CursorHeld::Dropped], [CursorHeld::Pruned], [CursorHeld::Skipped] or
    /// [CursorHeld::Missing]
    Gap(Range<u64>, CursorHeld),
    Chunk(ChunkRef),
    /// Open items whose numbers change no more
    Open(Range<u64>),
    /// The same, given though the reader leaves open items: it is too far behind to leave them longer
    Due(Range<u64>),
    End,
}

/// A clock of the tracks and the order its items are put in.
#[derive(Debug)]
struct Joined {
    clock: ClockKey,
    /// The clock, in [RunCursor::clocks], whose ticks the order counts
    root: usize,
    /// The map to that clock; None for the clock itself
    map: Option<ClockMap>,
}

#[derive(Debug)]
enum Open {
    None,
    /// The items up to the number given change their numbers no more
    Events(Box<TrackSnapshot>, u64),
    Series(Box<OpenSeries>),
}

/// Whether [RunCursor::poll_next] gives items that are not in a chunk yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenItems {
    /// They stay until their chunk is sealed or a call takes them. Two kinds are given all the same: those of a writer
    /// that went, as no chunk of them comes, and those that [Pressure::RealTime] would else skip.
    Leave,
    /// Those there are now.
    Take,
}

/// The next items of a track.
#[derive(Debug, Clone)]
pub struct CursorItems {
    /// The track.
    pub track: TrackId,
    /// Their numbers.
    pub items: Range<u64>,
    /// What holds them.
    pub what: CursorHeld,
}

/// What holds the items a [RunCursor] gives.
#[derive(Debug, Clone)]
pub enum CursorHeld {
    /// A sealed chunk as the store holds it, not checked. It may begin before the items: the cursor started within it,
    /// or left out its first items.
    Chunk(Arc<[u8]>),
    /// Items of an events track that no chunk holds yet: these and no others.
    Events(OpenChunk),
    /// Samples that no chunk holds yet: these and perhaps others.
    Samples(Box<OpenSeries>),
    /// Nothing: the reader was too far behind, and the [Pressure] left them out.
    Skipped,
    /// Nothing: the memory limit of the run dropped them.
    Dropped,
    /// Nothing: the track was pruned ([Store::prune_track]), so its items were deleted on purpose.
    Pruned,
    /// Nothing: the files have no chunk of them.
    Missing,
    /// Nothing: the track ended before them. The range is empty.
    End,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    /// Its writer closed it.
    Closed,
    /// Its writer stopped on purpose, and why.
    Aborted(String),
    /// Its writer stopped without closing it.
    Cut,
}

impl Written {
    /// Whether `run` is written now, by `live` where this process does.
    pub(crate) fn of(inner: &Inner, run: RunId, live: Option<&LiveRun>) -> Self {
        match live {
            Some(live) if live.is_left() => Self::Cut,
            Some(_) => Self::Still,
            None if inner.shows_as_written(run) => Self::Still,
            None => Self::Ended,
        }
    }

    /// How `run` ended, as the project says it now; None while it is written.
    pub(crate) fn end(self, inner: &Inner, run: RunId) -> Option<RunEnd> {
        match self {
            Self::Still => return None,
            Self::Cut => return Some(RunEnd::Cut),
            Self::Ended => {}
        }
        let end = inner.with_run_state(run, |r| match &r.abort {
            Some(why) if r.aborted => RunEnd::Aborted(why.clone()),
            _ if r.closes > 0 && !r.recovered => RunEnd::Closed,
            _ => RunEnd::Cut,
        });
        Some(end.unwrap_or(RunEnd::Cut))
    }
}

impl RunCursor {
    /// A cursor over `tracks` of run `run`, each from the item given, that goes on under `pressure` when it is read slowly.
    ///
    /// Refused for a track whose stream file is gone ([RunRefused::NotWhole] names the file) or does not read, for a
    /// track the run does not have ([Refused::UnknownTrackId]), for a state track ([Refused::WrongKind])
    /// and for a track named twice ([Refused::TrackHeld]). The last two name the track by its number in the files, as
    /// [Store::read_run] reads it: not the one its producer gave it, which a closed run no longer has.
    pub fn new(store: Arc<Store>, run: RunId, tracks: &[(TrackId, u64)], pressure: Pressure) -> Result<Self, StoreError> {
        let changes = store.subscribe();
        let mut held = store.read_run(run)?;
        for (track, _) in tracks {
            has_file(&mut held, run, *track)?;
        }
        let mut places = BTreeMap::new();
        for (at, (track, _)) in tracks.iter().enumerate() {
            let Some(def) = held.chain_of(*track).described().track_by_id(*track) else {
                return Err(StoreError::Refused(Refused::UnknownTrackId { id: *track }));
            };
            if def.repeat != TrackRepeat::Stream {
                return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
            }
            if places.insert(*track, at).is_some() {
                return Err(StoreError::Refused(Refused::TrackHeld { number: def.number.get() }));
            }
        }
        let place = |(track, next): &(TrackId, u64)| Place {
            track: *track,
            next: *next,
            start: None,
            within: None,
            left: *next,
            passed: 0,
            late: 0,
            writing: None,
            open: Open::None,
            ended: false,
            clock: None,
            period: None,
            covered: None,
            complete: None,
            head: None,
        };
        let lag = |(track, next): &(TrackId, u64)| TrackLag {
            track: *track,
            next_item: *next,
            final_items: 0,
            skipped: 0,
            dropped: 0,
        };
        let stats = store.inner.cursors.add(ReaderStats { run, pressure, tracks: tracks.iter().map(lag).collect() });
        let mut cursor = Self {
            run,
            held,
            changes,
            pressure,
            tracks: tracks.iter().map(place).collect(),
            places,
            clocks: Vec::new(),
            turn: 0,
            gap_turn: 0,
            unordered: false,
            laid_out: false,
            definitions: (0, 0),
            backfills: Vec::new(),
            looked: false,
            written: Written::Still,
            over: None,
            stats,
            store,
        };
        cursor.look()?;
        Ok(cursor)
    }

    /// The run.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// How many items of `track` are final as of the last look; None for a track it does not read.
    pub fn final_items(&self, track: TrackId) -> Result<Option<u64>, StoreError> {
        self.place(track).map(|p| self.final_of(p)).transpose()
    }

    fn place(&self, track: TrackId) -> Option<&Place> {
        self.places.get(&track).and_then(|at| self.tracks.get(*at))
    }

    fn final_of(&self, place: &Place) -> Result<u64, StoreError> {
        let sealed = self.sealed_items(place.track)?;
        Ok(place.open.items().map_or(sealed, |open| sealed.max(open.end)))
    }

    /// How many items of `track` came too late and went to the run's backfill run, as of the last look; None for a
    /// track it does not read. It counts those of the whole run, whoever wrote them and when: a cursor on a closed or a
    /// reopened run says no less than one before it did. It never goes back. What a backfill run that does not read
    /// holds is left out.
    pub fn late_items(&self, track: TrackId) -> Option<u64> {
        self.place(track).map(|p| p.late)
    }

    /// How many definitions the run had at the last look, those of a closed run included. It grows with a clock, a map
    /// or a bundle, and such a change wakes a cursor that is pending. A reader that keeps what they say reads them
    /// again when it grew: it may count one more than there are after the run was closed or reopened, never one less.
    pub fn definitions(&self) -> u64 {
        self.definitions.0
    }

    /// The tick of the clock of `track` before which nothing of it is to come: every item that starts earlier is given,
    /// or was named as left out. It only moves on, with the items given and with what the writer says it has written of
    /// this track ([crate::RunWriter::cover_track_to]) or of the whole run on its clock ([crate::RunWriter::cover_to]),
    /// the later of both; what it says of another track counts for nothing here. Late items are not of this run and not
    /// counted.
    ///
    /// None while nothing is known, for a track it does not read and for a backfill run, whose items come in any order.
    pub fn complete_to(&self, track: TrackId) -> Option<Tick> {
        self.place(track).and_then(|p| p.complete).map(Tick)
    }

    /// How the run ended, as the cursor first saw it; None while it is written.
    pub fn end(&self) -> Option<RunEnd> {
        self.over.clone()
    }

    /// How the run ended as the project says it now.
    fn ended_as(&self) -> Option<RunEnd> {
        self.written.end(&self.store.inner, self.run)
    }

    /// Whether items lie open that a call with [OpenItems::Take] would give.
    pub fn has_open(&self) -> bool {
        self.tracks.iter().any(|p| p.to_take().is_some())
    }

    /// Whether the items that lie open use up half of what [Pressure::RealTime] lets the reader be behind, on any track
    /// as of the last look: it is to take them now ([OpenItems::Take]), however long it meant to wait for their chunk.
    /// Never under [Pressure::Everything], and never once a call with [OpenItems::Take] gave nothing. A call that gave
    /// nothing wakes the task when it may have turned true.
    pub fn open_items_due(&self) -> bool {
        let Pressure::RealTime { behind_max } = self.pressure else {
            return false;
        };
        self.tracks.iter().any(|place| {
            let Some(end) = place.to_take() else { return false };
            match behind_max {
                Behind::Items(max) => end - place.next >= max.div_ceil(2),
                Behind::Ticks(max) => {
                    let starts = place.start_of(end - 1).zip(place.start_of(place.next));
                    starts.is_some_and(|(newest, next)| newest.saturating_sub(next) >= max.max(0) / 2)
                }
            }
        })
    }

    /// The next items: of the track whose next item starts earliest, as the type says. None once every track has ended.
    /// Pending wakes the task when the store changes.
    pub fn poll_next(&mut self, cx: &mut Context<'_>, open: OpenItems) -> Poll<Result<Option<CursorItems>, StoreError>> {
        // the item of a track whose piece was gone when it was read
        let mut gone = None;
        loop {
            // in real time an old look decides nothing: a reader that was stuck goes on from what there is now
            let old = self.pressure != Pressure::Everything && self.over.is_none();
            if !self.looked || (old && self.poll_grown(cx).is_ready()) {
                self.look()?;
            }
            match self.next_held(open) {
                Ok(Some(items)) => return Poll::Ready(Ok(Some(items))),
                Ok(None) => {}
                // dropped since the last look, which the next one sees
                Err(NotGiven { at, why }) if matches!(*why, StoreError::NoLongerHeld { .. }) && gone != Some(at) => {
                    gone = Some(at);
                    self.look()?;
                    continue;
                }
                Err(e) => return Poll::Ready(Err(*e.why)),
            }
            if self.tracks.iter().all(|p| p.ended) {
                return Poll::Ready(Ok(None));
            }
            for place in &mut self.tracks {
                place.left = place.open.items().map_or(place.next, |i| i.end);
            }
            ready!(self.poll_grown(cx));
            self.look()?;
        }
    }

    /// Ready once the store says that the run or the project changed, which a look may find something in; a change of
    /// another run is none.
    fn poll_grown(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        loop {
            // the cursor holds the store, so it is never gone here
            let Look::Changed(changes) = ready!(self.changes.poll_changed(cx)) else {
                return Poll::Ready(());
            };
            let here = changes.iter().any(|c| match c {
                // a late item is counted before it is in the backfill run, whose change tells of it
                Change::Run { run, .. } | Change::Track { run, .. } | Change::Covered { run } => {
                    *run == self.run || self.backfills.iter().any(|b| b.run == *run)
                }
                Change::Project { tracks, .. } => self.tracks.iter().any(|p| tracks.has(p.track)),
            });
            if here {
                return Poll::Ready(());
            }
        }
    }

    /// Looks at the run as it is now, again when a piece went while it was read.
    fn look(&mut self) -> Result<(), StoreError> {
        self.looked = false;
        let mut again = 0;
        loop {
            match self.look_once() {
                Err(StoreError::NoLongerHeld { .. }) if again < LOOKS_MAX => again += 1,
                Err(e) => return Err(e),
                Ok(()) => {
                    self.looked = true;
                    self.over = self.over.take().or_else(|| self.ended_as());
                    return Ok(());
                }
            }
        }
    }

    /// Reads on what the files hold, takes the open items and finds what comes next of each track.
    fn look_once(&mut self) -> Result<(), StoreError> {
        if !self.laid_out {
            self.lay_out();
        }
        // once the end was seen, the open items taken then are the last: a writer that reopened the run is not followed
        let counted = self.over.is_none() && self.look_at_writer()?;
        let refreshed = self.store.refresh_chains(&mut self.held);
        if refreshed.shared_stale || !refreshed.stale.is_empty() {
            self.laid_out = false;
        }
        if let Some(e) = refreshed.failed {
            return Err(e);
        }
        if !counted {
            self.count_definitions(self.held.events.described().changes());
        }
        if !self.laid_out {
            self.lay_out();
        }
        for at in 0..self.tracks.len() {
            self.find_head(at)?;
        }
        let ends: Vec<u64> = self.tracks.iter().map(|p| self.final_of(p)).collect::<Result<_, _>>()?;
        for (lag, end) in self.stats.lock().tracks.iter_mut().zip(ends) {
            lag.final_items = end;
        }
        Ok(())
    }

    /// Sees whether the run is written and what its writer holds that no chunk does; whether it told the definitions.
    fn look_at_writer(&mut self) -> Result<bool, StoreError> {
        // the open items before the chains, so a seal between leaves none out; the end before both, so none comes after
        let inner = &self.store.inner;
        let live = inner.live_of(self.run);
        self.written = Written::of(inner, self.run, live.as_deref());
        self.take_open(live.as_deref());
        self.count_late();
        self.stats.follow(live.as_ref());
        // a writer that went tells only those read before: its files have them all
        let Some(live) = live.filter(|_| self.written == Written::Still) else {
            return Ok(false);
        };
        let counted = live.described()?.changes();
        self.count_definitions(counted);
        Ok(true)
    }

    /// The run's definitions count `counted` now, as its writer or its files count them.
    fn count_definitions(&mut self, counted: u64) {
        let (told, last) = self.definitions;
        if counted != last {
            // the two may count differently, so a definition added in between still makes it grow
            self.definitions = (counted.max(told + 1), counted);
        }
    }

    /// The open items of each track, and before them up to where the writer said it has written.
    /// Only the frames of the series read are taken.
    fn take_open(&mut self, live: Option<&LiveRun>) {
        let cut = self.written == Written::Cut;
        for place in &mut self.tracks {
            let clock = place.clock.and_then(|c| self.clocks.get(c));
            // the writer says it after it wrote the items, so what is taken after it holds them all
            place.covered = clock.and_then(|c| live.and_then(|l| l.covered_of(place.track, c.clock)));
        }
        for place in &mut self.tracks {
            place.head = None;
            place.follow(live.and_then(|l| l.track(place.track)));
            place.open = if let Some(track) = &place.writing {
                let s = track.snapshot();
                // nothing comes any more that could move an item
                let end = if cut { s.len() } else { s.stable_items() };
                Open::Events(Box::new(s), end)
            } else {
                let frames = live.and_then(|l| l.series_open_of(place.track));
                frames.map_or(Open::None, |s| Open::Series(Box::new(s)))
            };
        }
    }

    /// Counts what came late: in the backfill runs, which hold it for good, and what the writer said of its own.
    fn count_late(&mut self) {
        let inner = &self.store.inner;
        if self.backfills.is_empty() {
            let record = run_of(&self.held).cloned().map(Arc::new).or_else(|| inner.record_of(self.run));
            self.backfills = record.map_or_else(Vec::new, |record| backfills_of(self.run, Arc::unwrap_or_clone(record)));
        }
        let tracks: Vec<TrackId> = self.tracks.iter().map(|p| p.track).collect();
        let mut late = vec![0_u64; tracks.len()];
        let mut of = self.run;
        for backfill in &mut self.backfills {
            if !backfill.is_noted(inner, of) {
                break;
            }
            for (sum, n) in late.iter_mut().zip(backfill.items(inner, &tracks)) {
                *sum = sum.saturating_add(n);
            }
            of = backfill.run;
        }
        for (place, late) in self.tracks.iter_mut().zip(late) {
            place.late = place.late.max(late);
        }
    }

    /// What the definitions held say of the tracks, their clocks and the maps between these.
    fn lay_out(&mut self) {
        self.unordered = backfill_of(&self.held).is_some();
        let names = self.store.inner.clock_names();
        let mut keys: Vec<ClockKey> = Vec::new();
        for place in &mut self.tracks {
            let described = self.held.chain_of(place.track).described();
            let Some(def) = described.track_by_id(place.track) else { continue };
            place.period = match &def.kind {
                TrackKindOwned::Series(s) => Some(s.period),
                _ => None,
            };
            place.clock = described.clocks.get(&def.clock.get()).map(|clock| {
                let key = names.name(self.run, clock.key());
                keys.iter().position(|k| *k == key).unwrap_or_else(|| {
                    keys.push(key);
                    keys.len() - 1
                })
            });
        }
        let chains = std::iter::once(&self.held.events).chain(self.held.streams.values());
        let given: Vec<_> = chains.map(|c| (self.run, c.described())).collect();
        // a module's run is laid out as the store's clock graph takes its maps
        let modules = self.store.inner.modules(&given, BTreeSet::new(), &names);
        let estimates = described_estimates(given.into_iter(), &names);
        let graph = ClockGraph::build_with(estimates, &ProjectState::default(), keys.iter().copied(), &modules, names);
        self.clocks = joined(&graph, &keys);
        self.laid_out = true;
    }

    /// Gives the piece that starts earliest, of those the last look saw.
    fn next_held(&mut self, open: OpenItems) -> Result<Option<CursorItems>, NotGiven> {
        for at in 0..self.tracks.len() {
            if self.tracks.get(at).is_some_and(|p| p.head.is_none()) {
                self.find_head(at).map_err(|why| self.not_given(at, why))?;
            }
        }
        let Some(at) = self.earliest(open) else { return Ok(None) };
        let given = self.read_head(at).map_err(|why| self.not_given(at, why))?;
        let Some((items, order)) = given else { return Ok(None) };
        if let Some(order) = order {
            self.turn = order + 1;
        }
        self.went_on(at, &items);
        // the items are given whatever comes next: a failure here is met again, and said, by the next call
        if self.find_head(at).is_err()
            && let Some(place) = self.tracks.get_mut(at)
        {
            place.head = None;
        }
        Ok(Some(items))
    }

    fn not_given(&self, at: usize, why: StoreError) -> NotGiven {
        let next = self.tracks.get(at).map_or(0, |p| p.next);
        NotGiven { at: (at, next), why: Box::new(why) }
    }

    /// The track to give from: first any with something to say that holds no items, each in turn, but after the items
    /// that are owed and those of tracks that were passed over as often as there are tracks; then the earliest start in
    /// the order whose turn it is.
    fn earliest(&self, open: OpenItems) -> Option<usize> {
        let (orders, tracks) = (self.orders(), self.tracks.len().max(1));
        let mut gap: Option<(usize, usize)> = None;
        let mut owed: Option<((usize, i64), usize)> = None;
        let mut overdue = owed;
        let mut best = owed;
        for (at, place) in self.tracks.iter().enumerate() {
            let Some(head) = &place.head else { continue };
            let held = match head.ahead {
                Ahead::Gap(..) | Ahead::End => {
                    let this = ((at + tracks - self.gap_turn % tracks) % tracks, at);
                    gap = Some(gap.map_or(this, |g| g.min(this)));
                    false
                }
                Ahead::Nothing => false,
                Ahead::Open(_) => open == OpenItems::Take || self.written == Written::Cut,
                Ahead::Chunk(_) | Ahead::Due(_) => true,
            };
            if !held {
                continue;
            }
            let (order, start) = head.order;
            // how long until its turn
            let this = (((order + orders - self.turn % orders) % orders, start), at);
            best = Some(best.map_or(this, |b| b.min(this)));
            if place.left > place.next {
                owed = Some(owed.map_or(this, |o| o.min(this)));
            }
            if place.passed >= tracks {
                overdue = Some(overdue.map_or(this, |o| o.min(this)));
            }
        }
        match gap {
            Some((_, at)) => Some(owed.or(overdue).map_or(at, |(_, first)| first)),
            None => best.map(|(_, at)| at),
        }
    }

    /// How many orders there may be: one per clock, and one per track for those without a clock. At least 1.
    fn orders(&self) -> usize {
        (self.clocks.len() + self.tracks.len()).max(1)
    }

    /// The items at the head of track `at` and, for items that are held, the order they were in.
    fn read_head(&self, at: usize) -> Result<Option<(CursorItems, Option<usize>)>, StoreError> {
        let Some(place) = self.tracks.get(at) else { return Ok(None) };
        let Some(head) = &place.head else { return Ok(None) };
        let give = |items, what| CursorItems { track: place.track, items, what };
        let order = Some(head.order.0);
        Ok(match &head.ahead {
            Ahead::Nothing => None,
            Ahead::Gap(items, why) => Some((give(items.clone(), why.clone()), None)),
            Ahead::End => Some((give(place.next..place.next, CursorHeld::End), None)),
            Ahead::Chunk(chunk) => {
                let mut bytes = Vec::new();
                self.held.chain_of(place.track).chunk_bytes(chunk, &mut bytes)?;
                Some((give(place.next..chunk.end_item(), CursorHeld::Chunk(Arc::from(bytes))), order))
            }
            Ahead::Open(items) | Ahead::Due(items) => {
                let what = match &place.open {
                    Open::Events(s, _) => {
                        let index = |item: u64| usize::try_from(item - s.sealed_items()).expect("open items are in memory");
                        CursorHeld::Events(s.open.part(index(items.start)..index(items.end)))
                    }
                    Open::Series(s) => CursorHeld::Samples(s.clone()),
                    Open::None => return Ok(None),
                };
                Some((give(items.clone(), what), order))
            }
        })
    }

    /// Track `at` goes on after `items`, and the store's list says so.
    fn went_on(&mut self, at: usize, items: &CursorItems) {
        if let Some(place) = self.tracks.get_mut(at) {
            place.next = items.items.end;
            place.start = place.head.as_ref().and_then(|h| h.after);
            place.within = None;
            place.ended = matches!(items.what, CursorHeld::End);
            place.head = None;
            place.passed = 0;
            if matches!(items.what, CursorHeld::Skipped) {
                place.left = place.next + 1;
            }
        }
        if !matches!(items.what, CursorHeld::Chunk(_) | CursorHeld::Events(_) | CursorHeld::Samples(_)) {
            self.gap_turn = at + 1;
            // the head of this track is gone, so it does not count itself
            for place in &mut self.tracks {
                let has_items = |h: &Head| matches!(h.ahead, Ahead::Chunk(_) | Ahead::Open(_) | Ahead::Due(_));
                if place.head.as_ref().is_some_and(has_items) {
                    place.passed = place.passed.saturating_add(1);
                }
            }
        }
        if let Some(lag) = self.stats.lock().tracks.get_mut(at) {
            lag.next_item = items.items.end;
            let count = items.items.end - items.items.start;
            match items.what {
                CursorHeld::Skipped => lag.skipped += count,
                CursorHeld::Dropped => lag.dropped += count,
                CursorHeld::Pruned
                | CursorHeld::Missing
                | CursorHeld::End
                | CursorHeld::Chunk(_)
                | CursorHeld::Events(_)
                | CursorHeld::Samples(_) => {}
            }
        }
    }

    /// Finds what comes next of track `at`, and up to where it is complete.
    fn find_head(&mut self, at: usize) -> Result<(), StoreError> {
        let Some(place) = self.tracks.get(at) else { return Ok(()) };
        let within = self.start_within(place)?;
        let Some(place) = self.tracks.get_mut(at) else { return Ok(()) };
        place.within = within;
        let Some(place) = self.tracks.get(at) else { return Ok(()) };
        let Next { ahead, start, complete, after } = self.ahead(place)?;
        let head = Head { ahead, order: self.order_of(at, place.clock, start), after };
        let complete = complete.filter(|_| !self.unordered);
        if let Some(place) = self.tracks.get_mut(at) {
            place.head = Some(head);
            place.complete = place.complete.max(complete);
        }
        Ok(())
    }

    /// The order an item of track `at` that starts at `start` of its clock is in, and its start there.
    fn order_of(&self, at: usize, clock: Option<usize>, start: Option<i64>) -> (usize, i64) {
        let known = clock.and_then(|c| self.clocks.get(c).map(|joined| (c, joined))).zip(start);
        let Some(((own, joined), start)) = known else {
            return (self.clocks.len() + at, start.unwrap_or(i64::MIN));
        };
        let Some(map) = &joined.map else { return (joined.root, start) };
        // a tick the map does not reach has no place in the common order: its clock takes turns with it then
        map.convert(At::new(joined.clock, Tick(start)), Rounding::Floor)
            .map_or((own, start), |m| (joined.root, m.at.tick.0))
    }

    fn ahead(&self, place: &Place) -> Result<Next, StoreError> {
        let (track, next) = (place.track, place.next);
        if place.ended {
            return Ok(Next::of(Ahead::Nothing));
        }
        let chain = self.held.chain_of(track);
        if let Some(Dropped { items, .. }) = chain.dropped(track)?.filter(|d| next < d.items.end) {
            return Ok(Next::of(Ahead::Gap(next..items.end, CursorHeld::Dropped)));
        }
        let sealed = self.sealed_items(track)?;
        if chain.is_pruned() && next < sealed {
            // its stream file is gone, and with it whatever its chunks were
            return Ok(Next::of(Ahead::Gap(next..sealed, CursorHeld::Pruned)));
        }
        let mut first = None;
        if next < sealed {
            first = chain.chunks_in(track, next..next + 1)?.first().copied();
            if first.is_none() {
                first = chain.chunks_in(track, next..sealed)?.first().copied();
            }
        }
        // of an item within a chunk the start is not known without decoding it ([Self::start_within]): the first of the
        // chunk is not after it, nor is the item given last
        let in_chunk = first.filter(|c| c.first_item <= next).map(|c| c.first_tick);
        let known = if next < sealed { place.within } else { place.start_of(next) };
        let start = known.or(place.start.max(in_chunk));
        let skips = self.goes_on_at(place, start)?;
        if let Some((newest, after)) = skips
            && place.left <= next
        {
            let ahead = Ahead::Gap(next..newest, CursorHeld::Skipped);
            return Ok(Next { ahead, start, complete: start, after });
        }
        if next < sealed {
            let missing = |to| {
                // what a keep rule let go of between two chunks is not missing
                let hole = chain.holes(track).part_of((next, to)).next();
                Ok(Next::of(match hole {
                    Some((first, end)) if first <= next => Ahead::Gap(next..end, CursorHeld::Dropped),
                    Some((first, _)) => Ahead::Gap(next..first, CursorHeld::Missing),
                    None => Ahead::Gap(next..to, CursorHeld::Missing),
                }))
            };
            return match first {
                None => missing(sealed),
                Some(chunk) if chunk.first_item > next => missing(chunk.first_item),
                Some(chunk) => Ok(Next { ahead: Ahead::Chunk(chunk), start, complete: start, after: None }),
            };
        }
        if let Some(items) = place.open.items().filter(|i| next < i.end) {
            if next < items.start {
                // a chunk is placed in its file before its items leave the open ones, and the files are read after
                // these are taken: what no chunk holds now is lost, but while the run is written a look may still find
                // it
                return Ok(Next::of(if self.written == Written::Still {
                    Ahead::Nothing
                } else {
                    Ahead::Gap(next..items.start, CursorHeld::Missing)
                }));
            }
            let end = if skips.is_some() { items.end.min(place.left) } else { items.end };
            let ahead = if skips.is_some() {
                Ahead::Due(next..end)
            } else {
                Ahead::Open(next..end)
            };
            let after = place.start_of(end - 1);
            return Ok(Next { ahead, start, complete: start, after });
        }
        let ahead = if self.written == Written::Still {
            Ahead::Nothing
        } else {
            Ahead::End
        };
        Ok(Next {
            ahead,
            start: None,
            complete: self.nothing_before(place)?,
            after: None,
        })
    }

    /// The start of the next item of a track, read from the chunk it lies within: only under [Behind::Ticks], and only
    /// where the first item of the chunk or the one given last started so long ago that the reader would count as too
    /// far behind. None elsewhere, and for a chunk that does not read, whose reader finds that out.
    fn start_within(&self, place: &Place) -> Result<Option<i64>, StoreError> {
        let Pressure::RealTime { behind_max: Behind::Ticks(max) } = self.pressure else {
            return Ok(None);
        };
        if place.ended || place.within.is_some() {
            return Ok(place.within);
        }
        let (chain, next) = (self.held.chain_of(place.track), place.next);
        let chunks = chain.chunks_in(place.track, next..next.saturating_add(1))?;
        let Some(chunk) = chunks.first().filter(|c| c.first_item < next && next < c.end_item()) else {
            return Ok(None);
        };
        let known = place.start.map_or(chunk.first_tick, |s| s.max(chunk.first_tick));
        if !self.newest(place)?.is_some_and(|newest| too_long(newest, known, max)) {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        match chain.chunk_bytes(chunk, &mut bytes) {
            Ok(()) => {}
            Err(gone @ StoreError::NoLongerHeld { .. }) => return Err(gone),
            Err(_unread) => return Ok(None),
        }
        Ok(ParsedChunk::parse(Arc::from(bytes), (false, chain.marks())).and_then(|parsed| {
            if let Some(period) = place.period {
                return parsed.head()?.grid?.tick(period, ItemNum::new(next));
            }
            let times = parsed.times()?.ok()?;
            let index = usize::try_from(next - chunk.first_item).ok().filter(|i| *i < times.len())?;
            Some(times.start(index))
        }))
    }

    /// The newest final item and its start, when the reader is too far behind it and goes on there; `start` is that of
    /// the next item.
    fn goes_on_at(&self, place: &Place, start: Option<i64>) -> Result<Option<(u64, Option<i64>)>, StoreError> {
        let Pressure::RealTime { behind_max } = self.pressure else {
            return Ok(None);
        };
        let Some(newest) = self.final_of(place)?.checked_sub(1).filter(|n| *n > place.next) else {
            return Ok(None);
        };
        let newest_start = self.newest(place)?;
        let too_far = match behind_max {
            // the newest is to be given too, so there is one item more to give than lies between
            Behind::Items(max) => newest - place.next >= max,
            Behind::Ticks(max) => newest_start.zip(start).is_some_and(|(n, s)| too_long(n, s, max)),
        };
        Ok(too_far.then_some((newest, newest_start)))
    }

    /// The start of the newest final item of a track.
    fn newest(&self, place: &Place) -> Result<Option<i64>, StoreError> {
        let last = self.held.chain_of(place.track).last_chunk(place.track)?;
        let sealed = last.as_ref().map_or(0, ChunkRef::end_item);
        match place.open.items() {
            Some(open) if open.end > sealed && open.end > open.start => Ok(place.start_of(open.end - 1)),
            _ => Ok(last.map(|c| c.last_tick)),
        }
    }

    /// The tick before which nothing starts that is still to come, once every final item is given.
    fn nothing_before(&self, place: &Place) -> Result<Option<i64>, StoreError> {
        // an item that started before the newest final one would be late and go to another run
        let newest = self.newest(place)?;
        // samples are at least a period apart
        let apart = place.period.is_some_and(|p| p.parts().0 >= p.parts().1);
        let newest = if apart { newest.map(|t| t.saturating_add(1)) } else { newest };
        // an item that is there but not final yet is still to be given
        let covered = place.covered.map(|c| place.open.first_not_final().map_or(c, |f| c.min(f)));
        Ok(newest.max(covered))
    }

    /// The items of `track` in chunks, as of the last look.
    fn sealed_items(&self, track: TrackId) -> Result<u64, StoreError> {
        sealed_items(&self.held, track)
    }
}

/// Which item of a track is its newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Upto {
    /// The last that nothing still to come is put before.
    Final,
    /// The last there is.
    Newest,
}

impl Store {
    /// The start of the newest final item of `track` of run `run`, written now or closed; None while it has none.
    ///
    /// It is what a [RunCursor] would give last of all there is now, without a cursor: a display may ask often. Of a run
    /// being written the open items answer from memory; the files are read only for samples whose last chunk was sealed a
    /// moment ago, and once for a closed run.
    ///
    /// # Errors
    ///
    /// The run is not in the store or does not read, or it does not define the track.
    pub fn newest_final(&self, run: RunId, track: TrackId) -> Result<Option<Tick>, StoreError> {
        self.newest_of(run, track, Upto::Final)
    }

    /// The start of the newest item of `track` of run `run`, as [Self::newest_final], an item that one still to come may be
    /// put before counted too: how far a display shows the track. None while it has none.
    ///
    /// # Errors
    ///
    /// Those of [Self::newest_final].
    pub fn newest_start(&self, run: RunId, track: TrackId) -> Result<Option<Tick>, StoreError> {
        self.newest_of(run, track, Upto::Newest)
    }

    fn newest_of(&self, run: RunId, track: TrackId, upto: Upto) -> Result<Option<Tick>, StoreError> {
        // the open items before the files, so a seal between leaves none out
        if let Some(live) = self.inner.live_of(run) {
            if let Some(events) = live.track(track) {
                // nothing comes any more that could move an item once the writer went
                let all = upto == Upto::Newest || live.is_left();
                let now = events.snapshot();
                let end = if all { now.len() } else { now.stable_items() };
                let open = end.checked_sub(now.sealed_items()).and_then(|open| open.checked_sub(1));
                let start = match open {
                    Some(at) => usize::try_from(at).ok().and_then(|at| now.open.starts.get(at).copied()),
                    None => now.sealed.last_tick(),
                };
                return Ok(start.map(Tick));
            }
            if let Some(known) = live.bank_ticks(track) {
                return Ok(Some(Tick(known.end().0.saturating_sub(1))));
            }
            if let Some(open) = live.series_open_of(track)
                && let Some(TrackKindOwned::Series(series)) = live.described()?.track_by_id(track).map(|def| &def.kind)
            {
                let last = ItemNum::new(open.samples().end.saturating_sub(1));
                return Ok(open.grid().tick(series.period, last).map(Tick));
            }
        }
        let index = self.inner.run_index(run)?;
        let chain = index.reader.chain_of(track);
        if chain.described().track_by_id(track).is_none() {
            return Err(StoreError::Refused(Refused::UnknownTrackId { id: track }));
        }
        Ok(chain.last_chunk(track)?.map(|chunk| Tick(chunk.last_tick)))
    }
}

/// Refused when `track` of `held`, run `run`, has a stream file of its own that is gone or does not read.
pub(crate) fn has_file(held: &mut RunReader, run: RunId, track: TrackId) -> Result<(), StoreError> {
    let chain = ChainRef::Stream(track);
    if let Some(at) = held.failed.iter().position(|(c, _)| *c == chain) {
        return Err(held.failed.swap_remove(at).1);
    }
    if !held.missing.contains(&chain) {
        return Ok(());
    }
    let project = held.events.sources().paths().first().cloned().unwrap_or_default();
    let path = stream_file(&files_dir(&project), run, track);
    Err(StoreError::Runs(RunRefused::NotWhole { run, path }))
}

/// The items of `track` that `run` holds in chunks, those a memory limit dropped included.
fn sealed_items(run: &RunReader, track: TrackId) -> Result<u64, StoreError> {
    let chain = run.chain_of(track);
    let dropped = chain.dropped(track)?.map_or(0, |d| d.items.end);
    Ok(chain.last_chunk(track)?.map_or(dropped, |c| c.end_item()))
}

/// The backfill run of run `run`, whose run record is `record`, that one's backfill run and so on, begun or not.
fn backfills_of(run: RunId, mut record: RunRecordOwned) -> Vec<Backfill> {
    let mut of = run;
    let next = |_| {
        record = crate::write::backfill_run(&record, of);
        of = crate::write::run_id(&record, run.nonce)?;
        Some(Backfill { run: of, noted: false, in_files: None })
    };
    (0..NESTED_BACKFILL_DEPTH_MAX).map_while(next).collect()
}

impl Backfill {
    /// Whether the run is begun and is the backfill run of `of`. The store's note decides: a producer may have written
    /// a run under the same id.
    fn is_noted(&mut self, inner: &Inner, of: RunId) -> bool {
        if self.noted {
            return true;
        }
        if inner.live_of(self.run).is_none() && inner.with_run_state(self.run, |_| ()).is_none() {
            return false;
        }
        let known = inner.lock_backfills().get(&self.run).copied();
        self.noted = known == Some(of) || inner.run_index(self.run).is_ok_and(|i| backfill_of(&i.reader) == Some(of));
        self.noted
    }

    /// How many items it holds of each of `tracks`, those still open included; of one that nobody writes and that
    /// does not read, what it held when it last did.
    fn items(&mut self, inner: &Inner, tracks: &[TrackId]) -> Vec<u64> {
        if let Some(live) = inner.live_of(self.run) {
            let held = |t: &LiveTrack| t.counts().sealed + t.with_open(OpenChunk::len) as u64;
            return tracks.iter().map(|t| live.track(*t).map_or(0, |t| held(&t))).collect();
        }
        if let Some(followed) = inner.followed_of(self.run) {
            return tracks.iter().map(|t| followed.tracks.get(t).map_or(0, TrackSnapshot::len)).collect();
        }
        let stamp = inner.run_stamp(self.run);
        if self.in_files.as_ref().is_none_or(|(counted, _)| *counted != stamp)
            // bytes that are away are counted once they came
            && let Ok(held) = whole(|| {
                let index = inner.run_index(self.run)?;
                // a stream file that is gone holds nothing to count
                Ok(tracks.iter().map(|t| sealed_items(&index.reader, *t).unwrap_or_default()).collect())
            })
        {
            self.in_files = Some((stamp, held));
        }
        self.in_files.as_ref().map_or_else(Vec::new, |(_, held)| held.clone())
    }
}

/// Whether a reader whose next item starts at `start` is further behind an item at `newest` than `max` ticks.
pub(crate) fn too_long(newest: i64, start: i64, max: i64) -> bool {
    newest.saturating_sub(start) > max.max(0)
}

/// What a look finds next of a track.
struct Next {
    ahead: Ahead,
    /// Its start on the clock of the track
    start: Option<i64>,
    /// Nothing before this tick is to come; None when that is not known from what comes next
    complete: Option<i64>,
    /// A tick the item after it does not start before, where one is known
    after: Option<i64>,
}

impl Next {
    const fn of(ahead: Ahead) -> Self {
        Self { ahead, start: None, complete: None, after: None }
    }
}

/// Why nothing was given, and of which track and item.
struct NotGiven {
    at: (usize, u64),
    why: Box<StoreError>,
}

/// The order each of `keys` is in: clocks that maps join are in one, that of the clock most of them have a map to.
fn joined(graph: &ClockGraph, keys: &[ClockKey]) -> Vec<Joined> {
    let mut all: Vec<Joined> = keys.iter().enumerate().map(|(root, clock)| Joined { clock: *clock, root, map: None }).collect();
    let mut left: Vec<usize> = (0..keys.len().min(JOINED_CLOCKS_MAX)).collect();
    loop {
        let mut best: Option<(usize, Vec<(usize, ClockMap)>)> = None;
        for &root in &left {
            let Some(to) = keys.get(root) else { continue };
            let others = left.iter().filter(|c| **c != root).filter_map(|c| keys.get(*c).map(|from| (*c, *from)));
            let reach: Vec<(usize, ClockMap)> = others.filter_map(|(c, from)| Some((c, graph.route(from, *to).ok()?.map))).collect();
            if best.as_ref().is_none_or(|(_, most)| reach.len() > most.len()) {
                best = Some((root, reach));
            }
        }
        // no two clocks left are joined: each keeps its own order
        let Some((root, reach)) = best.filter(|(_, reach)| !reach.is_empty()) else {
            return all;
        };
        left.retain(|c| *c != root && reach.iter().all(|(r, _)| r != c));
        for (clock, map) in reach {
            if let Some(joined) = all.get_mut(clock) {
                joined.root = root;
                joined.map = Some(map);
            }
        }
    }
}

impl Place {
    /// Takes what the writer it followed counted as late, then follows `now`.
    fn follow(&mut self, now: Option<Arc<LiveTrack>>) {
        for track in self.writing.iter().chain(&now) {
            self.late = self.late.max(track.late_items());
        }
        self.writing = now;
    }

    /// The end of the open items a call with [OpenItems::Take] would give; None while there are none, or while a chunk
    /// before them is not listed yet.
    fn to_take(&self) -> Option<u64> {
        self.open.items().filter(|i| i.start <= self.next && self.next < i.end).map(|i| i.end)
    }

    /// The start of open item `item`; None when it is not open.
    fn start_of(&self, item: u64) -> Option<i64> {
        match &self.open {
            Open::None => None,
            Open::Events(s, _) => s.open.starts.get(usize::try_from(item.checked_sub(s.sealed_items())?).ok()?).copied(),
            Open::Series(s) => s.grid().tick(self.period?, ItemNum::new(item)),
        }
    }
}

impl Open {
    /// The start of the first open item whose number may still change.
    fn first_not_final(&self) -> Option<i64> {
        let Self::Events(s, end) = self else { return None };
        let first = end.checked_sub(s.sealed_items())?;
        s.open.starts.get(usize::try_from(first).ok()?).copied()
    }

    /// The open items whose numbers change no more.
    fn items(&self) -> Option<Range<u64>> {
        match self {
            Self::None => None,
            Self::Events(s, end) => Some(s.sealed_items()..*end),
            Self::Series(s) => Some(s.samples()),
        }
    }
}

impl OpenChunk {
    /// A copy of the items `range`, which it holds.
    fn part(&self, range: Range<usize>) -> Self {
        fn cut<T: Copy>(column: &[T], range: &Range<usize>) -> Vec<T> {
            column.get(range.clone()).expect("the range is within the items").to_vec()
        }
        let bytes = |lengths: &[u32]| lengths.iter().map(|l| *l as usize).sum::<usize>();
        let lengths = cut(&self.lengths, &range);
        let from = bytes(self.lengths.get(..range.start).expect("the range is within the items"));
        Self {
            starts: cut(&self.starts, &range),
            ends: cut(&self.ends, &range),
            flags: cut(&self.flags, &range),
            payload: cut(&self.payload, &(from..from + bytes(&lengths))),
            lengths,
            relations: self.relations.iter().map(|r| cut(r, &range)).collect(),
        }
    }
}

impl core::fmt::Debug for RunCursor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RunCursor")
            .field("run", &self.run)
            .field("tracks", &self.tracks)
            .field("written", &self.written)
            .finish_non_exhaustive()
    }
}
