//! Lineage on the timeline: which current runs read inputs that are no longer current, and the items of one track
//! matched across two runs.
//!
//! A run record lists each track it read, with the run and the range read ([InputRead](eventfull_core::InputRead)).
//! The input is stale where the timeline of that track no longer gives that run over that range: a newer layer owns
//! some of it, or nothing does. The check is exact to the track and the range read, never to the whole run, and it
//! covers direct inputs only: a run whose input is current but itself read a stale input is not flagged; ask
//! [Timeline::stale] of that input's track. A run still written is not stale because its input grows: it reads on.
//!
//! [Timeline::progress] says how far a run being written has come through what it reads: its live edge
//! ([RunWriter::cover_to](crate::RunWriter::cover_to)) against the ticks its input track holds.
//!
//! [Timeline::join] is an overlap join of one track over two runs: each pair of items that share a tick, or are at
//! most `slack` ticks apart, is a match; an item of the first run with no match is dropped, one of the second with
//! none is added. It is a sweep over two cursors and hands out its results in batches. What a match means is the
//! application's.

use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroUsize;
use std::sync::Arc;

use eventfull_core::{RunId, StoreNote, TrackId};
use eventfull_time::{ClockKey, ClockMap, ClockSpan, Tick, TickSpan, Ticks};

use crate::error::{RunRefused, StoreError};
use crate::files::away::whole;
use crate::item_name::ItemName;
use crate::store::{Inner, ReadWhole};
use crate::timeline::{Covered, Cursor, Hole, Missing, Timeline, TimelineItem, TrackState};

/// Items a join takes from either cursor at a time.
const JOIN_PULL_ITEMS: usize = 1024;

/// A current run's input that is not current any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleInput {
    /// The current run that read it.
    pub run: RunId,
    /// The run it read.
    pub input: RunId,
    /// The track it read.
    pub track: TrackId,
    pub why: Stale,
}

/// Why an input is stale, or can't be said to be current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stale {
    /// Over these sub-ranges of the range read, another run owns the track, the input run gives nothing, or no
    /// layer reaches.
    Replaced(Vec<Covered>),
    /// The track read has no current pointer now, and the input is not being written.
    NoPointer,
    /// The range read counts another clock than the track's timeline, and no two-way route of the clock graph joins
    /// the two: not comparable here. With a route the range is compared where it lies on the track's clock.
    OtherClock { clock: ClockKey },
    /// The record names no range, all of the input, and the input took more items after the run ended. An input that
    /// is still open, or closed later, with the items the run read is not stale.
    Grew,
    /// The record names no range and the project doesn't say whether the run read all the input holds now: it was
    /// aborted, or its input was reopened in another open of the project.
    RangeUnknown,
}

/// How far a run being written has come through the ticks it reads (TL-243): a derived run's progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunProgress {
    /// The input track it is furthest behind in.
    pub input: TrackId,
    /// The ticks it reads of that track: the range its record names, else what the input's run holds of it now, which
    /// grows while that run is written too.
    pub reads: ClockSpan,
    /// The tick of [Self::reads]' clock up to which the run has written every track, inclusive, as its writer last
    /// said; none before it said any.
    pub edge: Option<Tick>,
}

impl RunProgress {
    /// The ticks of [Self::reads] written: from its start up to the edge, inclusive.
    pub fn done(&self) -> Ticks {
        let span = self.reads.span;
        let Some(edge) = self.edge else { return Ticks(0) };
        let to = edge.0.saturating_add(1).clamp(span.start().0, span.end().0);
        Ticks(to.saturating_sub(span.start().0))
    }

    /// The share of [Self::reads] written, from 0 to 1; 1 for an instant read once the edge reaches it.
    pub fn fraction(&self) -> f64 {
        let span = self.reads.span;
        match span.len() {
            Some(len) if len.0 > 0 => self.done().0 as f64 / len.0 as f64,
            _ if self.edge.is_some_and(|e| e >= span.start()) => 1.0,
            _ => 0.0,
        }
    }

    /// The ticks of [Self::reads] still to write; none once the edge reaches its end.
    pub fn remaining(&self) -> Option<TickSpan> {
        let span = self.reads.span;
        let from = Tick(span.start().0.saturating_add(self.done().0));
        TickSpan::new(from, span.end()).filter(|s| !s.is_instant())
    }
}

/// One step of a [JoinCursor].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JoinBatch {
    /// Pairs of an item of the first run and one of the second that match, found in order of the later start.
    pub matched: Vec<(ItemName, ItemName)>,
    /// Items of the first run that match none of the second.
    pub dropped: Vec<ItemName>,
    /// Items of the second run that match none of the first.
    pub added: Vec<ItemName>,
    /// Holes of either run's read: the join is exact only outside them.
    pub holes: Vec<Hole>,
}

/// An item in a join's reach: its ticks, both ends included, and whether it matched.
struct Active {
    hi: i64,
    r: ItemName,
    hit: bool,
}

/// One side of a join: its cursor, the items pulled and not yet swept, and those still in reach.
struct Side {
    cursor: Cursor,
    pulled: VecDeque<TimelineItem>,
    done: bool,
    active: Vec<Active>,
}

/// The overlap join of one track over two runs, see [Timeline::join].
pub struct JoinCursor {
    track: TrackId,
    slack: i64,
    left: Side,
    right: Side,
    /// Each run's state
    pub states: (TrackState, TrackState),
    finished: bool,
}

impl core::fmt::Debug for JoinCursor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("JoinCursor")
            .field("track", &self.track)
            .field("states", &self.states)
            .finish_non_exhaustive()
    }
}

/// A range read, placed on the clock its track counts now.
struct PlacedRead {
    /// The range as the run's record names it.
    read: TickSpan,
    /// Where it lies on the track's clock.
    on: TickSpan,
    /// From the track's clock to the range's.
    back: Arc<ClockMap>,
}

impl PlacedRead {
    /// `part` of [Self::on] in the ticks of the range read. None for a single tick at an end of it: the ends round
    /// outwards, so a neighbour that only touches the range shares that tick.
    fn back(&self, part: Covered) -> Option<Covered> {
        let at_end = part.span.start() == self.on.start() || part.span.end() == self.on.end();
        let is_rounding = at_end && part.span != self.on && part.span.end().0.saturating_sub(part.span.start().0) <= 1;
        let span = crate::placed::span_on(&self.back, part.span)?.intersect(self.read)?;
        (!is_rounding).then_some(Covered { span, ..part })
    }
}

impl Timeline {
    /// The range `read` of run `run` where it lies on clock `clock`, by the run's two-way route between the two; None
    /// without a route, or where the route places nothing of it.
    fn placed_read(&self, run: RunId, read: ClockSpan, clock: ClockKey) -> Result<Option<PlacedRead>, StoreError> {
        let (Some(to), Some(back)) = (self.route(run, read.clock, clock)?, self.route(run, clock, read.clock)?) else {
            return Ok(None);
        };
        Ok(crate::placed::span_on(&to, read.span).map(|on| PlacedRead { read: read.span, on, back }))
    }

    /// How much each track run `run` read whole holds now, as notes for its close ([StoreNote::ReadUpTo]). An input
    /// that can't be read gets none: a close doesn't fail for it.
    pub(crate) fn reads_now(&self, run: RunId) -> Vec<StoreNote> {
        let Some(record) = self.inner().record_of(run) else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        for input in &record.inputs {
            for read in input.tracks.iter().filter(|t| t.range.is_none()) {
                let track = read.identity.id();
                if let Ok(Some(items)) = self.kept_items(input.run, track) {
                    notes.push(StoreNote::ReadUpTo { run: input.run, track, items });
                }
            }
        }
        notes
    }

    /// The items run `run` noted at its close of each track it read whole; empty for a run without such notes.
    fn noted_reads(&self, run: RunId) -> BTreeMap<(RunId, TrackId), u64> {
        let mut noted = BTreeMap::new();
        let described = self.inner().described(run).ok();
        for note in described.iter().flat_map(|d| &d.notes) {
            if let StoreNote::ReadUpTo { run, track, items } = note {
                let most = noted.entry((*run, *track)).or_insert(0);
                *most = (*items).max(*most);
            }
        }
        noted
    }

    /// The inputs of the current runs of `track` that are not current any more, exact to each track and range read
    /// (R7); direct inputs only, see the [module docs](crate::lineage). Inputs naming no track (a backfill run's
    /// mark of its run) are not inputs here.
    pub fn stale(&self, track: TrackId) -> Result<Vec<StaleInput>, StoreError> {
        whole(|| self.stale_as_read(track))
    }

    /// [Self::stale] of what reads, bytes that are away taken for none.
    fn stale_as_read(&self, track: TrackId) -> Result<Vec<StaleInput>, StoreError> {
        let t = self.outline(track)?;
        let mut out = Vec::new();
        for &run in t.current() {
            let Some(record) = t.run(run).filter(|r| r.has_record).and_then(|_| self.inner().record_of(run)) else {
                continue;
            };
            let noted = self.noted_reads(run);
            for input in &record.inputs {
                for read in &input.tracks {
                    let j = read.identity.id();
                    let stale = |why| StaleInput { run, input: input.run, track: j, why };
                    // a run being written shows itself, put or not: nothing lies over what was read of it
                    let shows_itself = self.inner().shows_as_written(input.run) && !self.layers(j).iter().any(|l| l.run == input.run);
                    if self.layers(j).is_empty() && !shows_itself {
                        out.push(stale(Stale::NoPointer));
                        continue;
                    }
                    let tj = self.outline(j)?;
                    let mut placed = None;
                    let range = if let Some(r) = read.range.map(|r| self.names().span(input.run, r)) {
                        if shows_itself {
                            continue;
                        }
                        match tj.clock.filter(|c| *c != r.clock) {
                            Some(clock) => {
                                let Some(place) = self.placed_read(input.run, r, clock)? else {
                                    out.push(stale(Stale::OtherClock { clock }));
                                    continue;
                                };
                                let on = place.on;
                                placed = Some(place);
                                on
                            }
                            None => r.span,
                        }
                    } else {
                        let grew = match noted.get(&(input.run, j)) {
                            Some(read) => self.kept_items(input.run, j)?.map(|now| now > *read),
                            None => None,
                        };
                        match self.inner().read_whole(input.run, run, grew) {
                            ReadWhole::All => {}
                            ReadWhole::Grew => {
                                out.push(stale(Stale::Grew));
                                continue;
                            }
                            ReadWhole::Unknown => {
                                out.push(stale(Stale::RangeUnknown));
                                continue;
                            }
                        }
                        if shows_itself {
                            continue;
                        }
                        let extent = match tj.run(input.run) {
                            Some(a) => a.extent,
                            None => self.run_extent(input.run, j)?.map(|r| r.span),
                        };
                        match extent {
                            Some(span) => span,
                            None => continue,
                        }
                    };
                    // where nothing owns ticks the input run does not reach, there was nothing to read: it may still come
                    let gone = self.inner().run_state(input.run).is_none_or(|r| r.hidden || r.removed);
                    let reach = self.run_extent(input.run, j)?.map(|r| r.span);
                    let read = |span: TickSpan| gone || reach.is_some_and(|r| span.start() < r.end() && r.start() < span.end());
                    let replaced: Vec<Covered> = tj
                        .coverage(range)
                        .into_iter()
                        .filter_map(|c| placed.as_ref().map_or(Some(c), |p| p.back(c)))
                        .filter(|c| match c.owner {
                            Some(o) => o.run != input.run || !o.state.gives(),
                            None => read(c.span),
                        })
                        .collect();
                    if !replaced.is_empty() {
                        out.push(stale(Stale::Replaced(replaced)));
                    }
                }
            }
        }
        Ok(out)
    }

    /// How far run `run`, being written in this process, has come through what it reads (TL-243): of the tracks its
    /// record names as read, the one it is furthest behind in. None for a run not being written here, one that read
    /// no track, or one whose writer reads tracks no range of which is known.
    pub fn progress(&self, run: RunId) -> Option<RunProgress> {
        let live = self.inner().live_of(run)?;
        let record = self.inner().record_of(run)?;
        let mut behind: Option<RunProgress> = None;
        for input in &record.inputs {
            for read in &input.tracks {
                let track = read.identity.id();
                let reads = match read.range {
                    Some(r) => self.names().span(input.run, r),
                    None => match self.run_extent(input.run, track) {
                        Ok(Some(r)) => r,
                        _ => continue,
                    },
                };
                let p = RunProgress {
                    input: track,
                    reads,
                    edge: live.covered(self.names().key(reads.clock)).map(Tick),
                };
                if behind.is_none_or(|b| p.fraction() < b.fraction()) {
                    behind = Some(p);
                }
            }
        }
        behind
    }

    /// The overlap join of `track` over run `a` and run `b`, each with its backfill runs, items overlapping `range`
    /// (all for None): two items match when they share a tick or lie at most `slack` ticks apart. Refused when
    /// either run gives no items of the track, when the two count different clocks, and for a series track. The
    /// runs need no pointer; the join holds them.
    pub fn join(&self, track: TrackId, a: RunId, b: RunId, range: Option<TickSpan>, slack: Ticks) -> Result<JoinCursor, StoreError> {
        let ta = self.run_track(a, track)?;
        let tb = self.run_track(b, track)?;
        for (run, t) in [(a, &ta), (b, &tb)] {
            let state = t.layers.first().map_or(TrackState::Missing(Missing::Gone), |l| l.state);
            gives_items(self.inner(), run, track, state)?;
        }
        if let (Some(ca), Some(cb)) = (ta.clock, tb.clock)
            && ca != cb
        {
            return Err(StoreError::Runs(RunRefused::OtherClock { run: b, track, clock: cb }));
        }
        let states = (
            ta.layers.first().map_or(TrackState::Present, |l| l.state),
            tb.layers.first().map_or(TrackState::Present, |l| l.state),
        );
        let side = |c: Cursor| Side {
            cursor: c,
            pulled: VecDeque::new(),
            done: false,
            active: Vec::new(),
        };
        Ok(JoinCursor {
            track,
            slack: slack.0.max(0),
            left: side(ta.cursor(range)?),
            right: side(tb.cursor(range)?),
            states,
            finished: false,
        })
    }
}

/// The refusal of a join of a run that gives nothing.
pub(crate) fn refusal(run: RunId, track: TrackId, m: Missing) -> RunRefused {
    match m {
        Missing::Gone => RunRefused::NotFound { run },
        Missing::NoTrack => RunRefused::NoTrack { run, track },
        Missing::Unreadable | Missing::OtherShape | Missing::Away(_) => RunRefused::Unreadable { run },
        Missing::OtherClock { clock } => RunRefused::OtherClock { run, track, clock },
        Missing::UnknownClock => RunRefused::UnknownClock { run, track },
        Missing::Pruned => RunRefused::Pruned { run, track },
    }
}

/// Whether run `run` of `store`, read in `state`, gives items of `track`: its refusal when it gives nothing or was pruned,
/// and what it waits for when it is on its way.
pub(crate) fn gives_items(store: &Inner, run: RunId, track: TrackId, state: TrackState) -> Result<(), StoreError> {
    match state {
        TrackState::Missing(Missing::Away(_)) => {
            store.run_index(run)?;
            // it came since the state was read
            Err(crate::files::away::opening(run))
        }
        TrackState::Missing(m) => Err(StoreError::Runs(refusal(run, track, m))),
        TrackState::Pruned => Err(StoreError::Runs(RunRefused::Pruned { run, track })),
        TrackState::Present | TrackState::Partial { .. } => Ok(()),
    }
}

impl Side {
    /// The next item's start, pulling from the cursor when needed; holes found on the way go to `holes`.
    fn head(&mut self, holes: &mut Vec<Hole>) -> Result<Option<i64>, StoreError> {
        while self.pulled.is_empty() && !self.done {
            match self.cursor.next_batch(NonZeroUsize::new(JOIN_PULL_ITEMS).expect("not zero"))? {
                Some(b) => {
                    holes.extend(b.holes);
                    self.pulled.extend(b.items);
                }
                None => self.done = true,
            }
        }
        Ok(self.pulled.front().map(|i| i.start))
    }
}

/// The ticks an item takes, both ends included: an instant its own, a span `[start, end)` up to `end - 1`.
fn ticks(i: &TimelineItem) -> (i64, i64) {
    let last = if i.end > i.start { i.end - 1 } else { i.start };
    (i.start, last)
}

impl JoinCursor {
    /// The next results, at most about `max` pairs and unmatched items together; None once the join is done.
    /// Holds only the items still in reach of the other side. A side's read failing ends the batch as in
    /// [Cursor::next_batch].
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the head found an item, so the pulled queue holds it.
    pub fn next_batch(&mut self, max: NonZeroUsize) -> Result<Option<JoinBatch>, StoreError> {
        let mut b = JoinBatch::default();
        while !self.finished && b.matched.len() + b.dropped.len() + b.added.len() < max.get() {
            // a side failing ends the batch: what was found comes first, the next call tries the side again
            let heads = self.left.head(&mut b.holes).and_then(|l| Ok((l, self.right.head(&mut b.holes)?)));
            let (hl, hr) = match heads {
                Ok(h) => h,
                Err(e) if b.matched.is_empty() && b.dropped.is_empty() && b.added.is_empty() && b.holes.is_empty() => {
                    return Err(e);
                }
                Err(_) => break,
            };
            let take_left = match (hl, hr) {
                (Some(x), Some(y)) => x <= y,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => {
                    prune(&mut self.left.active, i64::MAX, &mut b.dropped, None);
                    prune(&mut self.right.active, i64::MAX, &mut b.added, None);
                    self.finished = true;
                    break;
                }
            };
            let (mine, theirs) = if take_left {
                (&mut self.left, &mut self.right)
            } else {
                (&mut self.right, &mut self.left)
            };
            let item = mine.pulled.pop_front().expect("head found an item");
            let (lo, hi) = ticks(&item);
            // an item ends its reach once no later start can come within slack of it
            let (out_mine, out_theirs) = if take_left {
                (&mut b.dropped, &mut b.added)
            } else {
                (&mut b.added, &mut b.dropped)
            };
            prune(&mut mine.active, lo, out_mine, Some(self.slack));
            prune(&mut theirs.active, lo, out_theirs, Some(self.slack));
            let me = item.name;
            let mut hit = false;
            for o in &mut theirs.active {
                o.hit = true;
                hit = true;
                b.matched.push(if take_left { (me, o.r) } else { (o.r, me) });
            }
            mine.active.push(Active { hi, r: me, hit });
        }
        let empty = b.matched.is_empty() && b.dropped.is_empty() && b.added.is_empty() && b.holes.is_empty();
        Ok((!empty).then_some(b))
    }
}

impl JoinCursor {
    /// Every result left, collected: for a bounded join.
    pub fn collect(mut self) -> Result<JoinBatch, StoreError> {
        let mut all = JoinBatch::default();
        while let Some(b) = self.next_batch(const { NonZeroUsize::new(4096).expect("not zero") })? {
            all.matched.extend(b.matched);
            all.dropped.extend(b.dropped);
            all.added.extend(b.added);
            all.holes.extend(b.holes);
        }
        Ok(all)
    }
}

/// Let go of the items whose reach ends before `at` (all for `slack` None), the unmatched ones into `out`.
fn prune(active: &mut Vec<Active>, at: i64, out: &mut Vec<ItemName>, slack: Option<i64>) {
    active.retain(|a| {
        let keep = slack.is_some_and(|s| a.hi.saturating_add(s) >= at);
        if !keep && !a.hit {
            out.push(a.r);
        }
        keep
    });
}
