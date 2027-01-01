//! The late items of a producer's input ([LateInput]): those that came past the reorder window, which the store keeps in
//! backfill runs beside the input's own.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, EventItem, JoinedReads, Late, LateRead, PieceSources, Store, StoreError, StoreWriter};
use eventfull_time::{Tick, TickSpan};

/// The late items of a producer's input.
///
/// An input that is closed when the producer begins is read with them in place, so the result is exact. An input still
/// written is read alone, as a result written in order cannot go back: a producer that copies items takes the late ones
/// as they come ([Self::take]), any other counts them ([Self::left]) and says so in its result's run ([Self::note_left]).
#[derive(Debug)]
pub struct LateInput {
    run: RunId,
    track: TrackId,
    /// Whether the input was closed when the producer began
    is_joined: bool,
    /// Whether the late items are copied one by one
    is_copied: bool,
    /// The next item to take of each backfill run
    next: BTreeMap<RunId, u64>,
    /// The late items all taken last
    taken: Option<u64>,
    left: u64,
    /// Items handed to nobody as they did not read
    lost: u64,
}

/// The input's items a call reads: see [LateInput::reads].
#[derive(Debug)]
pub struct InputReads<'r> {
    /// The input's items, by place in order of time.
    pub reads: JoinedReads<'r>,
    /// Past the last place to read.
    pub end: u64,
    /// Past the last place there is, where bytes on another PC keep it from being read yet.
    pub sealed: u64,
}

impl LateInput {
    /// The late items of events track `track` of run `run` of `store`.
    pub fn begin(store: &Store, (run, track): (RunId, TrackId)) -> Self {
        Self {
            run,
            track,
            is_joined: !store.is_written(run),
            is_copied: false,
            next: BTreeMap::new(),
            taken: None,
            left: 0,
            lost: 0,
        }
    }

    /// The late items of events track `track` of run `run` for a reader that takes the run's own items first and the late
    /// ones after them ([Self::take]), whether the run is closed or still written.
    pub fn after((run, track): (RunId, TrackId)) -> Self {
        Self {
            run,
            track,
            is_joined: false,
            is_copied: true,
            next: BTreeMap::new(),
            taken: None,
            left: 0,
            lost: 0,
        }
    }

    /// The run read.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// The input's sealed items in `reader`, with its late items in place where it was closed when the producer began.
    /// `result` is the producer's run in the input's store.
    ///
    /// # Errors
    ///
    /// The store's when the input does not read.
    pub fn reads<'r, P: PieceSources + Sync>(
        &mut self,
        result: &StoreWriter,
        reader: &'r ChainReader<P>,
    ) -> Result<InputReads<'r>, StoreError> {
        let sealed = reader.sealed_end(self.track)?.items;
        let own = reader.event_reads(self.track)?;
        if !self.is_joined {
            return Ok(InputReads {
                reads: JoinedReads::new(self.run, own, None),
                end: sealed,
                sealed,
            });
        }
        let late = result.late(self.run, self.track, LateRead::Whole)?;
        self.left = late.as_ref().map_or(0, |l| left_of(l));
        if let Some(late) = late.as_ref().filter(|l| l.is_away()) {
            // a place read now would be another's once the rest is here
            let sealed = sealed.saturating_add(late.count());
            return Ok(InputReads { reads: JoinedReads::new(self.run, own, None), end: 0, sealed });
        }
        let reads = JoinedReads::new(self.run, own, late);
        let end = if reads.has_late() { reads.end() } else { sealed };
        Ok(InputReads { reads, end, sealed: end })
    }

    /// All late items of an input that is not read with them in place, for [Self::take].
    ///
    /// # Errors
    ///
    /// The store's when the input does not read.
    pub fn late(&self, result: &StoreWriter) -> Result<Option<Arc<Late>>, StoreError> {
        if self.is_joined {
            return Ok(None);
        }
        result.late(self.run, self.track, LateRead::Whole)
    }

    /// Hands `f` the late items of an input that is not read with them in place, each once with the run and the ordinal it
    /// has, at most `max` in the order they came; how many are left. `late` are all of them as they are now
    /// ([LateRead::Whole]), `own` the input's reads this call.
    ///
    /// # Errors
    ///
    /// The store's when they do not read, or those of `f`.
    pub fn take<E: From<StoreError>>(
        &mut self,
        late: Option<Arc<Late>>,
        own: JoinedReads<'_>,
        max: u64,
        mut f: impl FnMut((RunId, u64), EventItem) -> Result<(), E>,
    ) -> Result<u64, E> {
        if self.is_joined {
            return Ok(0);
        }
        self.is_copied = true;
        let Some(late) = late else {
            return Ok(0);
        };
        // those on their way are left for the next call, not left out
        self.left = left_of(&late).saturating_sub(late.unread());
        let from = self.new_from(&late);
        let mut sealed = 0;
        let mut new: Vec<(RunId, u64, u64)> = late
            .sealed(from..late.len())
            .inspect(|_| sealed += 1)
            .filter(|(_, run, ordinal)| !self.is_taken(*run, *ordinal))
            .map(|(rank, run, ordinal)| (run, ordinal, rank))
            .collect();
        new.sort_unstable();
        let reads = JoinedReads::new(self.run, own.into_own(), Some(late.clone()));
        let now = usize::try_from(max).unwrap_or(usize::MAX).min(new.len());
        for (run, ordinal, rank) in new.iter().take(now).copied() {
            if let Some(place) = reads.place_of_late(rank)? {
                match reads.get(place) {
                    Ok(Some(item)) => f((run, ordinal), item)?,
                    Ok(None) => {}
                    // said as left out; the others are taken
                    Err(StoreError::Damaged(_)) => self.lost += 1,
                    Err(e) => return Err(e.into()),
                }
            }
            self.next.insert(run, ordinal + 1);
        }
        let more = (new.len() - now) as u64;
        // a seal is no change of what is joined: those still open are looked at again
        if more == 0 && sealed == late.len() - from {
            self.taken = Some(late.version());
        }
        Ok(more.saturating_add(late.unread()))
    }

    /// The rank in `late` from which on items may be new since the last [Self::take].
    fn new_from(&self, late: &Late) -> u64 {
        self.taken
            .map_or(0, |version| late.changed_since(version).map_or(late.len(), |tick| late.rank_from(tick)))
    }

    /// Whether item `ordinal` of backfill run `run` was handed out.
    fn is_taken(&self, run: RunId, ordinal: u64) -> bool {
        self.next.get(&run).is_some_and(|next| ordinal < *next)
    }

    /// How many of `late` [Self::take] has still to hand out, the ones on their way with them.
    pub fn waiting(&self, late: &Late) -> u64 {
        let new = late
            .sealed(self.new_from(late)..late.len())
            .filter(|(_, run, ordinal)| !self.is_taken(*run, *ordinal));
        (new.count() as u64).saturating_add(late.unread())
    }

    /// Counts the late items of an input still written when the producer began, none of which it takes.
    ///
    /// # Errors
    ///
    /// The store's when the input does not read.
    pub fn count(&mut self, result: &StoreWriter) -> Result<(), StoreError> {
        if !self.is_joined {
            let none = LateRead::Chunks { max: 0, first: at(0, 0) };
            self.left = result.late(self.run, self.track, none)?.map_or(0, |l| l.count());
        }
        Ok(())
    }

    /// Late items of the input the result leaves out, as far as they are known.
    pub fn left(&self) -> u64 {
        self.left + self.lost
    }

    /// Notes on `track` of the result's run how many late items it leaves out and what makes a whole result; nothing
    /// where it leaves out none.
    ///
    /// # Errors
    ///
    /// The store's when the note is not written.
    pub fn note_left(&self, result: &StoreWriter, track: TrackId) -> Result<(), StoreError> {
        let left = self.left();
        if left == 0 {
            return Ok(());
        }
        let late = result.late(self.run, self.track, LateRead::Whole)?;
        let span = late.as_ref().and_then(|l| extent(l)).unwrap_or_else(|| at(i64::MIN, i64::MAX));
        let items = if left == 1 { "1 late item" } else { &format!("{left} late items") };
        let why = if self.is_joined || self.is_copied {
            "it does not read, or is too many to sort"
        } else {
            "it came past the input's reorder window while this was made; made again over the closed input, it is whole"
        };
        result.note(track, span, &format!("{items} of the input left out: {why}"))
    }
}

/// The late items not joined.
fn left_of(late: &Late) -> u64 {
    late.count().saturating_sub(late.len())
}

/// From the first late item to past the start of the last.
fn extent(late: &Late) -> Option<TickSpan> {
    let start = |rank: u64| {
        let (run, ordinal) = late.named(rank)?;
        late.start_of(run, ordinal).ok()?
    };
    let (first, last) = (start(0)?, start(late.len().checked_sub(1)?)?);
    Some(at(first, last.saturating_add(1)))
}

/// From `start` to `end`, which is not before it.
fn at(start: i64, end: i64) -> TickSpan {
    TickSpan::new(Tick(start), Tick(end)).expect("it does not end before it starts")
}
