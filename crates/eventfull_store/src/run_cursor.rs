//! Reads tracks of one run by item number, and goes on as the run grows: what a feed sends from ([RunCursor]).
//!
//! It takes no lock of the writer for longer than a snapshot does and keeps no item in the store, so a cursor nobody
//! reads costs the writer nothing. [Store::readers] lists it with how far it is. It looks at the run only when the store says that something changed.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use eventfull_core::{RunId, TrackId};

use crate::error::{Refused, StoreError};
use crate::live::{OpenChunk, TrackSnapshot};
use crate::open_series::OpenSeries;
use crate::readers::{Pressure, Reader, ReaderStats, TrackLag};
use crate::store::{HeldRun, Look, Store, Subscription};

/// Reads tracks of a run, written now or closed, each item once and in order.
///
/// Only items whose numbers are final are given ([TrackSnapshot::stable_items]). Late items, which went to the run's
/// backfill run, are not of this run and not given: [Self::late_items] counts them.
///
/// Among tracks of one clock the one whose next item starts earliest comes first, a sealed chunk by its first tick.
/// Tracks of clocks without a map between them take turns.
pub struct RunCursor {
    store: Arc<Store>,
    run: RunId,
    held: HeldRun,
    changes: Subscription,
    tracks: Vec<Place>,
    /// The track to look at first, so that none waits for another
    turn: usize,
    written: Written,
    /// What the store's list says of it
    stats: Arc<Reader>,
}

/// Whether the run was written when the cursor looked last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    Still,
    /// What the files hold is all there is
    Ended,
}

/// Where a track is read.
#[derive(Debug)]
struct Place {
    track: TrackId,
    next: u64,
    /// Items that came too late for it, as of the last look at its writer
    late: u64,
    /// Its open items as of the last look
    open: Open,
    ended: bool,
}

#[derive(Debug)]
enum Open {
    None,
    Events(Box<TrackSnapshot>),
    Series(Box<OpenSeries>),
}

/// Whether [RunCursor::poll_next] gives items that are not in a chunk yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenItems {
    /// They stay until their chunk is sealed or a call takes them.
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
    /// A sealed chunk as the store holds it, not checked. It may begin before the items, when the cursor started
    /// within it.
    Chunk(Arc<[u8]>),
    /// Items of an events track that no chunk holds yet: these and no others.
    Events(OpenChunk),
    /// Samples that no chunk holds yet: these and perhaps others.
    Samples(Box<OpenSeries>),
    /// Nothing: the reader was too far behind, and the [Pressure] left them out.
    Skipped,
    /// Nothing: the memory limit of the run dropped them.
    Dropped,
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

impl RunCursor {
    /// A cursor over `tracks` of run `run`, each from the item given, that goes on under `pressure` when it is read slowly.
    // TODO(FEED-4): leave items out under `Pressure::RealTime`
    pub fn new(store: Arc<Store>, run: RunId, tracks: &[(TrackId, u64)], pressure: Pressure) -> Result<Self, StoreError> {
        let changes = store.subscribe();
        let held = store.read_run(run)?;
        for (track, _) in tracks {
            if held.chain_of(*track).described().track_by_id(*track).is_none() {
                return Err(StoreError::Refused(Refused::UnknownTrackId { id: *track }));
            }
        }
        let place = |(track, next): &(TrackId, u64)| Place {
            track: *track,
            next: *next,
            late: 0,
            open: Open::None,
            ended: false,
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
            tracks: tracks.iter().map(place).collect(),
            turn: 0,
            written: Written::Still,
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
        let Some(place) = self.tracks.iter().find(|p| p.track == track) else {
            return Ok(None);
        };
        self.final_of(place).map(Some)
    }

    fn final_of(&self, place: &Place) -> Result<u64, StoreError> {
        let sealed = self.sealed_items(place.track)?;
        Ok(place.open.items().map_or(sealed, |open| sealed.max(open.end)))
    }

    /// How many items of `track` came too late and went to the run's backfill run, as of the last look; None for a
    /// track it does not read. The writer counts them from its start, so a run that no writer of this process has
    /// written since the cursor began has 0.
    pub fn late_items(&self, track: TrackId) -> Option<u64> {
        self.tracks.iter().find(|p| p.track == track).map(|p| p.late)
    }

    /// How the run ended; None while it is written.
    pub fn end(&self) -> Option<RunEnd> {
        if self.written == Written::Still {
            return None;
        }
        let end = self.store.inner.with_run_state(self.run, |r| match &r.abort {
            Some(why) if r.aborted => RunEnd::Aborted(why.clone()),
            _ if r.closes > 0 && !r.recovered => RunEnd::Closed,
            _ => RunEnd::Cut,
        });
        Some(end.unwrap_or(RunEnd::Cut))
    }

    /// Whether items lie open that a call with [OpenItems::Take] would give.
    pub fn has_open(&self) -> bool {
        self.tracks.iter().any(|p| p.open.items().is_some_and(|i| i.end > p.next))
    }

    /// The next items of the track whose turn it is; None once every track has ended. Pending wakes the task when the
    /// store changes.
    pub fn poll_next(&mut self, cx: &mut Context<'_>, open: OpenItems) -> Poll<Result<Option<CursorItems>, StoreError>> {
        loop {
            match self.next_held(open) {
                Ok(Some(items)) => return Poll::Ready(Ok(Some(items))),
                Ok(None) => {}
                // dropped since the last look, which the next one sees
                Err(StoreError::NoLongerHeld { .. }) => {
                    self.look()?;
                    continue;
                }
                Err(e) => return Poll::Ready(Err(e)),
            }
            if self.tracks.iter().all(|p| p.ended) {
                return Poll::Ready(Ok(None));
            }
            // the cursor holds the store, so it is never gone here
            let (Look::Changed(_) | Look::StoreGone) = ready!(self.changes.poll_changed(cx));
            self.look()?;
        }
    }

    /// Reads on what the files hold and takes the open items.
    fn look(&mut self) -> Result<(), StoreError> {
        // the open items before the chains, so a seal between leaves none out; the end before both, so none comes after
        let inner = &self.store.inner;
        let live = inner.live_of(self.run);
        if live.is_none() && !inner.shows_as_written(self.run) {
            self.written = Written::Ended;
        }
        let mut series = live.as_ref().map_or_else(BTreeMap::new, |l| l.series_snapshot());
        for place in &mut self.tracks {
            place.open = if let Some(s) = series.remove(&place.track) {
                Open::Series(Box::new(s))
            } else {
                let events = live.as_ref().and_then(|l| l.track_snapshot(place.track));
                place.late = events.as_ref().map_or(place.late, |s| place.late.max(s.late_items()));
                events.map_or(Open::None, |s| Open::Events(Box::new(s)))
            };
        }
        if let Some(e) = self.store.refresh_held(&mut self.held).failed {
            return Err(e);
        }
        let ends: Vec<u64> = self.tracks.iter().map(|p| self.final_of(p)).collect::<Result<_, _>>()?;
        for (lag, end) in self.stats.lock().tracks.iter_mut().zip(ends) {
            lag.final_items = end;
        }
        Ok(())
    }

    /// The next items that the last look saw.
    // TODO(FEED-4): the earliest next start among tracks of one clock, in place of turns among all
    fn next_held(&mut self, open: OpenItems) -> Result<Option<CursorItems>, StoreError> {
        let count = self.tracks.len();
        for i in 0..count {
            let at = (self.turn + i) % count;
            let Some(items) = self.of_track(at, open)? else { continue };
            let place = self.tracks.get_mut(at).expect("a place below the count");
            place.next = items.items.end;
            place.ended = matches!(items.what, CursorHeld::End);
            self.turn = (at + 1) % count;
            let mut stats = self.stats.lock();
            let lag = stats.tracks.get_mut(at).expect("a lag for each place");
            lag.next_item = items.items.end;
            let count = items.items.end - items.items.start;
            match items.what {
                CursorHeld::Skipped => lag.skipped += count,
                CursorHeld::Dropped => lag.dropped += count,
                _ => {}
            }
            drop(stats);
            return Ok(Some(items));
        }
        Ok(None)
    }

    fn of_track(&self, at: usize, open: OpenItems) -> Result<Option<CursorItems>, StoreError> {
        let place = self.tracks.get(at).expect("a place below the count");
        if place.ended {
            return Ok(None);
        }
        let (track, next) = (place.track, place.next);
        let give = |items, what| Ok(Some(CursorItems { track, items, what }));
        let chain = self.held.chain_of(track);
        if let Some(dropped) = chain.dropped(track)?.filter(|d| next < d.items.end) {
            return give(next..dropped.items.end, CursorHeld::Dropped);
        }
        let sealed = self.sealed_items(track)?;
        if next < sealed {
            let mut chunks = chain.chunks_in(track, next..next + 1)?;
            if chunks.is_empty() {
                chunks = chain.chunks_in(track, next..sealed)?;
            }
            let chunk = chunks.first().expect("the last chunk holds an item of the range");
            if chunk.first_item > next {
                return give(next..chunk.first_item, CursorHeld::Missing);
            }
            let mut bytes = Vec::new();
            chain.chunk_bytes(chunk, &mut bytes)?;
            return give(next..chunk.end_item(), CursorHeld::Chunk(Arc::from(bytes)));
        }
        if open == OpenItems::Take
            && let Some(items) = place.open.items().filter(|i| i.start <= next && next < i.end)
        {
            let items = next..items.end;
            let what = match &place.open {
                Open::Events(s) => {
                    let place = |item: u64| usize::try_from(item - s.sealed_items()).expect("open items are in memory");
                    CursorHeld::Events(s.open.part(place(items.start)..place(items.end)))
                }
                Open::Series(s) => CursorHeld::Samples(s.clone()),
                Open::None => return Ok(None),
            };
            return give(items, what);
        }
        if self.written == Written::Ended {
            return give(next..next, CursorHeld::End);
        }
        Ok(None)
    }

    /// The items of `track` in chunks, as of the last look.
    fn sealed_items(&self, track: TrackId) -> Result<u64, StoreError> {
        let chain = self.held.chain_of(track);
        let dropped = chain.dropped(track)?.map_or(0, |d| d.items.end);
        Ok(chain.last_chunk(track)?.map_or(dropped, |c| c.end_item()))
    }
}

impl Open {
    /// The open items whose numbers are final.
    fn items(&self) -> Option<Range<u64>> {
        match self {
            Self::None => None,
            Self::Events(s) => Some(s.sealed_items()..s.stable_items()),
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
