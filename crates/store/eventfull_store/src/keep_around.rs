//! What a decoder marks as an error keeps the data around it (CORE-277): flagged items turned into kept stretches of the track
//! they were decoded from, by the margins the track's keep rule names ([KeepRule::around](eventfull_core::KeepRule::around)).
//!
//! The judge is the reader of a decoder's items, not the decoder: its mark must not pass an error that nobody has read yet. So
//! [AroundJudge] names a stretch first and moves its mark after. Stretches that touch are joined. A join is cut at
//! [JOINED_MAX] stretches, so a decoder that calls everything an error holds no more than that back.

use std::collections::{BTreeMap, BTreeSet};
use std::future::poll_fn;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll, ready};

use eventfull_core::{
    AroundWhat, ItemRef, KEEP_NAME_BYTES_MAX, KeepAround, KeepRefusal, NamedByOwned, Refusal, RunId, TrackId, UserRefusal,
};
use eventfull_look::{FLAG_ERROR, FLAG_WARNING};
use eventfull_time::{At, Clock, ClockKey, Tick, TickSpan};
use exact_units::{Exact, Nanos, Rounding};

use crate::clock_graph::Route;
use crate::error::{Refused, RunRefused, StoreError};
use crate::hidden::Hidden;
use crate::judge::{Judge, KeepAsk};
use crate::project::judges::NoJudge;
use crate::read::chunk::ParsedChunk;
use crate::readers::Pressure;
use crate::run_cursor::{CursorHeld, CursorItems, OpenItems, RunCursor, RunEnd};
use crate::store::{Inner, Store};

/// As many stretches as one join may be long; a longer one is cut, the rest joined anew.
pub const JOINED_MAX: i64 = 16;

/// Stretches not named yet, each apart from the others; the oldest is named to make room.
const PENDING_MAX: usize = 16;

/// The names kept of jobs that run without being a judge; the others are counted only.
const WITHOUT_JUDGE_MAX: usize = 16;

/// What came of keeping data around what decoders of a track marked ([KeepNow::around](crate::KeepNow::around)), since the
/// store was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AroundNow {
    /// Stretches named.
    pub named: u64,
    /// Joins that were cut because so many errors touched.
    pub cuts: u64,
    /// Stretches refused: the run has as many as it may.
    pub too_many: u64,
    /// Items that came too late for a decoder's track. Nobody looked at them, so an error among them keeps nothing.
    pub late: u64,
    /// Items that nobody could look at: those whose chunk does not read, and flagged ones whose clock no map joins to the track's.
    pub not_read: u64,
    /// The readers that are no judge, as the track had as many as it may: its rule waits for none of them.
    pub without_judge: BTreeSet<String>,
    /// How many more than [Self::without_judge] names.
    pub without_judge_more: u64,
}

/// Turns the flagged items of a decoder into stretches of the track it read, as a judge of that track ([Store::around_judge]).
///
/// Give it each item ([Self::item]), then say how far the items are complete ([Self::passed]). The data is held until then.
///
/// Dropped it counts as hung, as a [Judge] does: what it did not pass waits for the next reader of its name.
#[derive(Debug)]
pub struct AroundJudge {
    /// The store it was asked of: it knows the decoders' runs, also where the track's run is unsaved
    store: Hidden<Weak<Inner>>,
    at: (RunId, TrackId),
    name: String,
    /// None on a track with as many judges as it may have: stretches are named all the same, but nothing waits for them
    judge: Option<Judge>,
    /// The track's clock; none when the run does not say it
    clock: Option<(ClockKey, Clock)>,
    /// The ways from the clocks of decoders' tracks, None for one on the track's own clock; kept until the mark moves
    routes: BTreeMap<(RunId, TrackId), Option<Route>>,
    /// The clocks of decoders' tracks that the store may not know
    told: BTreeMap<(RunId, TrackId), ClockKey>,
    flags: AroundFlags,
    pending: Pending,
    /// An item whose stretch starts before this was looked at by the reader whose place this one took
    resumed: Option<Tick>,
    /// Late items told, by track
    late: BTreeMap<(RunId, TrackId), u64>,
    /// It runs without being a judge, which the track's state says until it goes
    is_noted: bool,
}

/// Which bits of an item's flags say that it is an error and a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AroundFlags {
    pub errors: u32,
    pub warnings: u32,
}

impl Default for AroundFlags {
    /// The flags that a look sets ([FLAG_ERROR], [FLAG_WARNING]).
    fn default() -> Self {
        Self { errors: FLAG_ERROR, warnings: FLAG_WARNING }
    }
}

/// An item of a decoder, its times on the clock of its own track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AroundItem {
    pub item: ItemRef,
    /// Its start and end, the same for an instant.
    pub span: TickSpan,
    pub flags: u32,
}

/// Margins in ticks of the track's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Margins {
    before: i64,
    after: i64,
}

/// A stretch not named yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stretch {
    span: TickSpan,
    /// Where the first of its items' stretches starts, also where a cut moved its own start on
    from: Tick,
    item: ItemRef,
}

/// The stretches not named yet, joined where they touch, in order of their starts.
#[derive(Debug, Default)]
struct Pending {
    all: Vec<Stretch>,
    /// The last one cut: what follows it starts at its end
    cut: Option<TickSpan>,
}

impl Margins {
    /// What the entries of `around` that are about `flags` ask for, None where none is.
    fn of(around: &[KeepAround], flags: u32, bits: AroundFlags, clock: Option<&Clock>) -> Option<Self> {
        let asks = |k: &&KeepAround| {
            let bits = match k.what {
                AroundWhat::Errors => bits.errors,
                AroundWhat::Warnings => bits.errors | bits.warnings,
                AroundWhat::Unknown(_) => 0,
            };
            flags & bits != 0
        };
        let margins = around.iter().filter(asks).map(|k| Self {
            before: ticks_of(clock, k.before),
            after: ticks_of(clock, k.after),
        });
        margins.reduce(|a, b| Self { before: a.before.max(b.before), after: a.after.max(b.after) })
    }

    /// The stretch around `item`, on the track's clock: from `before` its start to `after` its end, or to its own length after
    /// it where that is longer. It holds a tick at least.
    fn around(self, item: TickSpan) -> TickSpan {
        let (start, end) = (item.start().0, item.end().0);
        let after = self.after.max(end.saturating_sub(start));
        let from = start.saturating_sub(self.before);
        let to = end.saturating_add(after).max(start.saturating_add(1)).max(from);
        TickSpan::new(Tick(from), Tick(to)).unwrap_or(item)
    }
}

/// `margin` in ticks of `clock`, rounded up; 0 on a clock that counts no time.
fn ticks_of(clock: Option<&Clock>, margin: Nanos<u64>) -> i64 {
    let seconds = Exact::checked_new(i128::from(margin.get()), 1_000_000_000);
    let ticks = clock.zip(seconds).and_then(|(c, s)| c.ticks_in(s, Rounding::Ceil));
    ticks.map_or(0, |t| t.0)
}

fn length(span: TickSpan) -> i64 {
    span.end().0.saturating_sub(span.start().0)
}

fn touch(a: TickSpan, b: TickSpan) -> bool {
    a.start() <= b.end() && b.start() <= a.end()
}

/// What `span` holds past `cut`, where it starts within it; all of it where it does not, None where nothing is left.
fn past(span: TickSpan, cut: TickSpan) -> Option<TickSpan> {
    if cut.start() <= span.start() && span.start() < cut.end() {
        TickSpan::new(cut.end(), span.end()).filter(|rest| !rest.is_instant())
    } else {
        Some(span)
    }
}

impl Pending {
    /// Takes `new` in. Gives what is to be named at once: a join that became too long, or the oldest where there are too many;
    /// and whether it was a cut.
    fn add(&mut self, mut new: Stretch) -> Option<(Stretch, bool)> {
        let length_max = length(new.span).max(1).saturating_mul(JOINED_MAX);
        // what a cut named already is not named again
        if let Some(cut) = self.cut {
            new.span = past(new.span, cut)?;
        }
        let joined = self.all.iter().filter(|p| touch(p.span, new.span)).fold(new, |a, b| Stretch {
            span: a.span.hull(b.span),
            from: a.from.min(b.from),
            item: if b.span.start() <= a.span.start() { b.item } else { a.item },
        });
        let mut named = None;
        if length(joined.span) > length_max
            && let Some(at) = self.all.iter().position(|p| touch(p.span, new.span))
        {
            let old = self.all.remove(at);
            self.cut = Some(old.span);
            named = Some((old, true));
            if let Some(rest) = past(new.span, old.span) {
                new.span = rest;
                self.all.push(new);
            }
        } else {
            self.all.retain(|p| !touch(p.span, new.span));
            self.all.push(joined);
        }
        self.all.sort_by_key(|p| p.span.start());
        if named.is_none() && self.all.len() > PENDING_MAX {
            named = Some((self.all.remove(0), false));
        }
        named
    }

    /// The oldest that no item can join which starts at `tick` or later.
    fn due(&self, tick: Tick) -> Option<Stretch> {
        self.all.iter().find(|p| p.span.end() < tick).copied()
    }

    fn named(&mut self, stretch: &Stretch) {
        self.all.retain(|p| p != stretch);
    }

    /// Where the first of them starts.
    fn from(&self) -> Option<Tick> {
        self.all.iter().map(|p| p.from).min()
    }
}

impl AroundJudge {
    /// Its name as a judge, which is the one asked for or that with a number.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The track it keeps data of.
    pub fn track(&self) -> (RunId, TrackId) {
        self.at
    }

    /// Whether the track's rule waits for it. Not so on a track that had as many judges as it may when this one came.
    pub fn is_judge(&self) -> bool {
        self.judge.is_some()
    }

    /// Its mark ([Judge::mark]).
    pub fn mark(&self) -> Option<Tick> {
        self.judge.as_ref().and_then(Judge::mark)
    }

    /// Another meaning of the items' flags than the one a look gives them.
    #[must_use]
    pub fn with_flags(mut self, flags: AroundFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Decoder track `of` counts clock `clock`, by its key as the run kept defines it. It holds where the store does not know
    /// the decoder's run, as one in another store. Without it such a track counts the clock of the track kept.
    pub fn on_clock(&mut self, of: (RunId, TrackId), clock: ClockKey) {
        self.told.insert(of, clock);
    }

    /// Its items come again, from before its mark on, as a job does that is started again: one whose stretch starts before the
    /// mark was looked at, and names nothing a second time.
    pub fn resume(&mut self) {
        self.resumed = self.mark().max(self.resumed);
        // they come in another run
        self.told.clear();
        if let Some(judge) = &mut self.judge {
            judge.makes_anew();
        }
    }

    /// The items come from track `of`, which this project's process writes: in a project file the mark counts once they are in
    /// files, so a stop never loses an error whose data went already ([Judge::makes]). A track of another project or of a closed
    /// run changes nothing: its writer brings it to the disk before it says [Self::passed].
    ///
    /// # Errors
    ///
    /// Those of [Judge::makes].
    pub fn makes(&mut self, of: (RunId, TrackId)) -> Result<(), StoreError> {
        match self.judge.as_mut().map_or(Ok(()), |judge| judge.makes(of)) {
            Err(StoreError::Runs(RunRefused::NoTrack { .. })) => Ok(()),
            other => other,
        }
    }

    /// Looks at `item`. One that the rule keeps data around is named at the next [Self::passed] that no other can join it after.
    ///
    /// # Errors
    ///
    /// The store could not write the stretch. A run that has as many as it may is no error: it is counted.
    pub fn item(&mut self, item: AroundItem) -> Result<(), StoreError> {
        if item.flags & (self.flags.errors | self.flags.warnings) == 0 {
            return Ok(());
        }
        let Some(margins) = Margins::of(&self.around()?, item.flags, self.flags, self.clock.as_ref().map(|(_, c)| c)) else {
            return Ok(());
        };
        let of = (item.item.run, item.item.track);
        let (start, end) = match (self.place(of, item.span.start()), self.convert(of, item.span.end(), Rounding::Ceil)) {
            (Ok(start), Ok((end, error))) => (start, Tick(end.0.saturating_add_unsigned(error))),
            (Err(StoreError::NoRoute(_)), _) | (_, Err(StoreError::NoRoute(_))) => {
                self.count(|n| n.not_read += 1);
                return Ok(());
            }
            (Err(e), _) | (_, Err(e)) => return Err(e),
        };
        let span = margins.around(TickSpan::new(start, end.max(start)).unwrap_or(TickSpan::instant(start)));
        if self.resumed.is_some_and(|at| span.start() < at) {
            return Ok(());
        }
        let stretch = Stretch { span, from: span.start(), item: item.item };
        if let Some((due, is_cut)) = self.pending.add(stretch) {
            if is_cut {
                self.count(|n| n.cuts += 1);
            }
            self.name_it(&due)?;
        }
        Ok(())
    }

    /// `items` of its track could not be looked at.
    pub fn not_read(&self, items: u64) {
        self.count(|n| n.not_read = n.not_read.saturating_add(items));
    }

    /// `items` came too late for decoder track `of` so far, and were not looked at.
    pub fn late(&mut self, of: (RunId, TrackId), items: u64) {
        let known = self.late.entry(of).or_default();
        let more = items.saturating_sub(*known);
        *known = items.max(*known);
        if more > 0 {
            self.count(|n| n.late = n.late.saturating_add(more));
        }
    }

    /// Tick `tick` of decoder track `of` on the clock of its track, rounded down by the error of the maps as they are now.
    ///
    /// # Errors
    ///
    /// [StoreError::NoRoute] where no clock map joins the two.
    pub fn place(&mut self, of: (RunId, TrackId), tick: Tick) -> Result<Tick, StoreError> {
        let (at, error) = self.convert(of, tick, Rounding::Floor)?;
        Ok(Tick(at.0.saturating_sub_unsigned(error)))
    }

    /// Every item that starts before `tick`, on the clock of its track, was given: names what no item can join any more, then
    /// lets go of the data before `tick` and the margin before it.
    ///
    /// It reads the rule and, on another clock, the clock graph: call it some times a second, not for each item.
    ///
    /// # Errors
    ///
    /// Those of [Self::item]. The mark stays then.
    pub fn passed(&mut self, tick: Tick) -> Result<(), StoreError> {
        let clock = self.clock.as_ref().map(|(_, c)| c);
        let before = self.around()?.iter().map(|k| ticks_of(clock, k.before)).max().unwrap_or(0);
        let tick = Tick(tick.0.saturating_sub(before));
        while let Some(due) = self.pending.due(tick) {
            self.name_it(&due)?;
        }
        let mark = self.pending.from().map_or(tick, |from| from.min(tick));
        // the maps may have changed since
        self.routes.clear();
        self.judge.as_mut().map_or(Ok(()), |j| j.passed(mark))
    }

    /// Names every stretch it still has; the mark stays.
    ///
    /// # Errors
    ///
    /// Those of [Self::item].
    pub fn name_all(&mut self) -> Result<(), StoreError> {
        while let Some(due) = self.pending.all.first().copied() {
            self.name_it(&due)?;
        }
        Ok(())
    }

    /// No item comes any more: names what is left and holds no data from now on.
    ///
    /// # Errors
    ///
    /// Those of [Self::item]; it counts as hung then.
    pub fn finished(mut self) -> Result<(), StoreError> {
        self.name_all()?;
        if let Some(judge) = self.judge.take() {
            judge.finished();
        }
        Ok(())
    }

    /// Names `stretch`, which is no longer pending then.
    fn name_it(&mut self, stretch: &Stretch) -> Result<(), StoreError> {
        let inner = self.inner()?;
        let by = NamedByOwned::Judge(self.name.clone());
        let ask = KeepAsk { span: stretch.span, by, item: Some(stretch.item), why: None };
        match inner.keep(None, self.at, ask) {
            Ok(_) => self.count(|n| n.named += 1),
            Err(StoreError::Project(Refusal::User(UserRefusal::Keep(KeepRefusal::TooManyKept)))) => self.count(|n| n.too_many += 1),
            Err(e) => return Err(e),
        }
        self.pending.named(stretch);
        Ok(())
    }

    /// What the rule in force keeps data around.
    fn around(&self) -> Result<Vec<KeepAround>, StoreError> {
        let (run, track) = self.at;
        let rule = self
            .inner()?
            .with_run_state(run, |r| r.keep.rule(track).map(|r| r.rule.around.iter().copied().collect()));
        Ok(rule.flatten().unwrap_or_default())
    }

    /// Tick `tick` of track `of` on the track's clock, and the bound of its error.
    fn convert(&mut self, of: (RunId, TrackId), tick: Tick, rounding: Rounding) -> Result<(Tick, u64), StoreError> {
        // a run that does not say its clock has one only
        let Some((own, _)) = self.clock else {
            return Ok((tick, 0));
        };
        if !self.routes.contains_key(&of) {
            let inner = self.inner()?;
            let clock = self.clock_of(&inner, of).unwrap_or(own);
            let route = if clock == own {
                None
            } else {
                Some(inner.clock_graph()?.route_for(self.at.0, clock, own).map_err(StoreError::NoRoute)?)
            };
            self.routes.insert(of, route);
        }
        let Some(Some(route)) = self.routes.get(&of) else {
            return Ok((tick, 0));
        };
        let inner = self.inner()?;
        let clock = self.clock_of(&inner, of).unwrap_or(own);
        let to = route.convert(At { clock, tick }, rounding);
        let to = to.map_err(|e| StoreError::NoRoute(crate::RouteRefused::Convert(e)))?;
        Ok((to.mapped.at.tick, to.mapped.error))
    }

    fn clock_of(&self, inner: &Inner, of: (RunId, TrackId)) -> Option<ClockKey> {
        let told = || self.told.get(&of).map(|key| inner.clock_names().name(self.at.0, *key));
        inner.track_clock(of.0, of.1).or_else(told)
    }

    fn inner(&self) -> Result<Arc<Inner>, StoreError> {
        self.store.upgrade().ok_or(StoreError::Refused(Refused::ProjectClosed))
    }

    fn count(&self, change: impl FnOnce(&mut AroundNow)) {
        if let Some(inner) = self.store.upgrade() {
            inner.count_around(self.at, change);
        }
    }
}

impl Drop for AroundJudge {
    fn drop(&mut self) {
        if self.is_noted
            && let Some(inner) = self.store.upgrade()
            && let Some(mut all) = inner.around.held_unless_poisoned()
            && let Some(n) = all.get_mut(&self.at)
            && !n.without_judge.remove(&self.name)
        {
            n.without_judge_more = n.without_judge_more.saturating_sub(1);
        }
    }
}

impl Inner {
    /// Changes what is counted of track `at`.
    fn count_around(&self, at: (RunId, TrackId), change: impl FnOnce(&mut AroundNow)) {
        change(self.around.held("no panic holds the counts").entry(at).or_default());
    }

    /// What is counted of track `at`.
    pub(crate) fn around_now(&self, at: (RunId, TrackId)) -> AroundNow {
        self.around.held("no panic holds the counts").get(&at).cloned().unwrap_or_default()
    }
}

impl Store {
    /// A judge `name` of track `track` of run `run` that keeps the data around the flagged items of its decoders, by the margins
    /// of the track's rule as it is at each item. A rule without any keeps nothing around them; the judge holds data all the same
    /// until it passed it.
    ///
    /// A name that a judge at work has gets a number. One whose reader went gives its place and its mark. On a track without a
    /// rule that has as many judges as it may, it is none ([AroundJudge::is_judge]), which [Store::keep_now] says.
    ///
    /// # Errors
    ///
    /// [Refused::NoJudge] for a track with a rule and as many judges as it may have; else those of [Store::add_judge].
    pub fn around_judge(&self, (run, track): (RunId, TrackId), name: &str) -> Result<AroundJudge, StoreError> {
        let (name, judge) = self.named_judge((run, track), name)?;
        let clock = self.inner.track_clock(run, track).zip(self.clock_of_track(run, track)?);
        let resumed = judge.as_ref().and_then(Judge::mark);
        let is_noted = judge.is_none();
        if is_noted {
            self.inner.count_around((run, track), |n| {
                if n.without_judge.len() >= WITHOUT_JUDGE_MAX || !n.without_judge.insert(name.clone()) {
                    n.without_judge_more += 1;
                }
            });
        }
        Ok(AroundJudge {
            store: Arc::downgrade(&self.inner).into(),
            at: (run, track),
            name,
            judge,
            clock,
            routes: BTreeMap::new(),
            told: BTreeMap::new(),
            flags: AroundFlags::default(),
            pending: Pending::default(),
            resumed,
            late: BTreeMap::new(),
            is_noted,
        })
    }

    /// A judge of a name that is free, `name` or that with a number; none where the track takes no more and has no rule.
    fn named_judge(&self, at: (RunId, TrackId), name: &str) -> Result<(String, Option<Judge>), StoreError> {
        for n in 1u64.. {
            let number = if n == 1 { String::new() } else { format!(" {n}") };
            let room = name.floor_char_boundary(KEEP_NAME_BYTES_MAX - number.len());
            let called = format!("{}{number}", name.get(..room).unwrap_or_default());
            match self.add_judge(at, &called) {
                Ok(judge) => return Ok((called, Some(judge))),
                Err(StoreError::Refused(Refused::NoJudge { why: NoJudge::NameTaken, .. })) => {}
                Err(StoreError::Refused(Refused::NoJudge { why: NoJudge::TooMany { .. }, .. }))
                    if self.inner.with_run_state(at.0, |r| r.keep.rule(at.1).is_none()) == Some(true) =>
                {
                    return Ok((called, None));
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!("a track has fewer judges than there are numbers")
    }

    /// The clock that track `track` of run `run` counts, as the run defines it.
    fn clock_of_track(&self, run: RunId, track: TrackId) -> Result<Option<Clock>, StoreError> {
        let described = self.described(run)?;
        let def = described.track_by_id(track);
        Ok(def.and_then(|def| described.clocks.get(&def.clock.get()).cloned()))
    }
}

/// The reader of a decoder's events track that keeps the data around what the decoder marked: a future to spawn on any
/// executor.
///
/// A job of a pipeline needs none: its app makes the job itself a judge of its inputs. This is for a decoder that a host runs by
/// itself. Start it before the decoder, and one under the same name after a restart: it goes on at the mark it had.
pub struct AroundItems {
    marks: crate::Marks,
    cursor: RunCursor,
    of: (RunId, TrackId),
    judge: AroundJudge,
}

impl core::fmt::Debug for AroundItems {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AroundItems")
            .field("of", &self.of)
            .field("judge", &self.judge)
            .finish_non_exhaustive()
    }
}

impl AroundItems {
    /// Reads events track `of`, the decoder's, for `judge`, which is of the track it decodes ([Store::around_judge]).
    ///
    /// # Errors
    ///
    /// Those of [RunCursor::new].
    pub fn new(store: &Arc<Store>, of: (RunId, TrackId), mut judge: AroundJudge) -> Result<Self, StoreError> {
        judge.makes(of)?;
        let cursor = RunCursor::new(Arc::clone(store), of.0, &[(of.1, 0)], Pressure::Everything)?;
        Ok(Self { marks: store.inner.marks(), cursor, of, judge })
    }

    /// Looks at each item until the decoder's run ends, and gives how it did. A run that was closed ends the judge; after any
    /// other end the judge counts as hung, and the next reader of its name goes on at its mark.
    ///
    /// # Errors
    ///
    /// The items do not read, or a stretch could not be written. The judge counts as hung.
    pub async fn run(mut self) -> Result<RunEnd, StoreError> {
        let end = poll_fn(|cx| self.poll_end(cx)).await?;
        if end == RunEnd::Closed {
            self.judge.finished()?;
        } else {
            self.judge.name_all()?;
        }
        Ok(end)
    }

    /// Ready once every item was looked at and the run ended.
    fn poll_end(&mut self, cx: &mut Context<'_>) -> Poll<Result<RunEnd, StoreError>> {
        loop {
            let next = self.cursor.poll_next(cx, OpenItems::Take);
            if let Poll::Ready(Ok(Some(items))) = &next {
                self.look_at(items)?;
            }
            // the items before the mark
            if let Some(until) = self.cursor.complete_to(self.of.1) {
                match self.judge.place(self.of, until) {
                    Ok(until) => self.judge.passed(until)?,
                    // a map may come yet; the data waits for it
                    Err(StoreError::NoRoute(_)) => {}
                    Err(e) => return Poll::Ready(Err(e)),
                }
            }
            self.judge.late(self.of, self.cursor.late_items(self.of.1).unwrap_or_default());
            if ready!(next)?.is_none() {
                return Poll::Ready(Ok(self.cursor.end().unwrap_or(RunEnd::Cut)));
            }
        }
    }

    fn look_at(&mut self, items: &CursorItems) -> Result<(), StoreError> {
        let count = items.items.end.saturating_sub(items.items.start);
        let (run, track) = self.of;
        let item = |ordinal: u64, start: i64, end: i64, flags: u32| AroundItem {
            item: ItemRef { run, track, ordinal },
            span: TickSpan::new(Tick(start), Tick(end.max(start))).unwrap_or(TickSpan::instant(Tick(start))),
            flags,
        };
        match &items.what {
            CursorHeld::Events(open) => {
                for (at, ((start, end), flags)) in (items.items.start..).zip(open.starts.iter().zip(&open.ends).zip(&open.flags)) {
                    self.judge.item(item(at, *start, *end, *flags))?;
                }
            }
            CursorHeld::Chunk(bytes) => {
                let bits = self.judge.flags.errors | self.judge.flags.warnings;
                let chunk = ParsedChunk::parse(Arc::clone(bytes), (false, self.marks));
                let Some(flagged) = chunk.and_then(|c| c.flagged(items.items.start, bits)) else {
                    self.judge.not_read(count);
                    return Ok(());
                };
                for (ordinal, start, end, flags) in flagged {
                    self.judge.item(item(ordinal, start, end, flags))?;
                }
            }
            CursorHeld::Skipped | CursorHeld::Dropped | CursorHeld::Pruned | CursorHeld::Missing => self.judge.not_read(count),
            CursorHeld::Samples(_) | CursorHeld::End => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockOrigin, Rate};
    use exact_units::Magnitude;

    use super::*;

    fn span(from: i64, to: i64) -> TickSpan {
        TickSpan::new(Tick(from), Tick(to)).expect("a span")
    }

    fn stretch(from: i64, to: i64) -> Stretch {
        let item = ItemRef {
            run: RunId { record: [0; 16], nonce: 0 },
            track: TrackId(1),
            ordinal: u64::try_from(from.max(0)).expect("positive"),
        };
        Stretch { span: span(from, to), from: Tick(from), item }
    }

    fn spans(p: &Pending) -> Vec<(i64, i64)> {
        p.all.iter().map(|s| (s.span.start().0, s.span.end().0)).collect()
    }

    #[test]
    fn a_stretch_reaches_an_items_length_past_it() {
        let m = Margins { before: 10, after: 20 };
        assert_eq!(m.around(span(100, 105)), span(90, 125), "the margin is longer");
        assert_eq!(m.around(span(100, 200)), span(90, 300), "the item is longer");
        assert_eq!(Margins { before: 0, after: 0 }.around(span(7, 7)), span(7, 8), "a tick at least");
        assert_eq!(m.around(span(i64::MIN, i64::MIN + 1)), span(i64::MIN, i64::MIN + 21), "no tick before the first");
        assert_eq!(m.around(span(i64::MAX, i64::MAX)), span(i64::MAX - 10, i64::MAX), "none after the last");
    }

    #[test]
    fn stretches_that_touch_join_in_any_order() {
        let mut p = Pending::default();
        for s in [stretch(0, 10), stretch(30, 40), stretch(10, 20), stretch(50, 60)] {
            assert_eq!(p.add(s), None);
        }
        assert_eq!(spans(&p), [(0, 20), (30, 40), (50, 60)], "one that ends where the next starts is one with it");
        assert_eq!(p.add(stretch(15, 32)), None);
        assert_eq!(spans(&p), [(0, 40), (50, 60)], "it joins both");
        assert_eq!(p.all.first().map(|s| s.item.ordinal), Some(0), "kept for its first item");
        assert_eq!(p.due(Tick(40)), None, "one at tick 40 would touch it");
        assert_eq!(p.due(Tick(41)).map(|s| s.span), Some(span(0, 40)));
        assert_eq!(p.from(), Some(Tick(0)));
    }

    /// A storm: each cut is as long as it may be, they follow each other without a gap, and the mark is held by one at most.
    #[test]
    fn a_join_that_gets_too_long_is_cut_without_a_gap() {
        let mut p = Pending::default();
        let mut named = Vec::new();
        for at in 0..1000 {
            if let Some((s, is_cut)) = p.add(stretch(at, at + 20)) {
                assert!(is_cut, "nothing is named for another reason");
                named.push(s.span);
            }
            let held = length(p.all.iter().map(|s| s.span).reduce(TickSpan::hull).expect("one"));
            assert!(held <= 20 * JOINED_MAX, "{held} at {at}");
            assert!(p.from().expect("one") >= Tick(at - 20 * JOINED_MAX), "at {at}");
        }
        named.extend(p.all.iter().map(|s| s.span));
        assert!(named.len() > 3, "{named:?}");
        assert_eq!(named.first().map(|s| s.start()), Some(Tick(0)));
        assert!(named.iter().zip(named.iter().skip(1)).all(|(a, b)| a.end() == b.start()), "{named:?}");
        assert_eq!(named.last().map(|s| s.end()), Some(Tick(1019)));
    }

    #[test]
    fn the_oldest_makes_room() {
        let mut p = Pending::default();
        let room = i64::try_from(PENDING_MAX).expect("small");
        for at in 0..room {
            assert_eq!(p.add(stretch(100 * at, 100 * at + 10)), None);
        }
        let (oldest, is_cut) = p.add(stretch(100 * room, 100 * room + 10)).expect("one too many");
        assert_eq!((oldest.span, is_cut), (span(0, 10), false));
        assert_eq!(p.all.len(), PENDING_MAX);
    }

    #[test]
    fn a_stretch_is_the_union_of_what_the_entries_ask_for() {
        let bits = AroundFlags::default();
        let rate = Rate::new(Magnitude::pow10(9));
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "ns".into()).expect("a clock");
        let ns = Nanos::new;
        let around = [
            KeepAround { what: AroundWhat::Errors, before: ns(5), after: ns(50) },
            KeepAround { what: AroundWhat::Warnings, before: ns(9), after: ns(7) },
        ];
        let of = |flags| Margins::of(&around, flags, bits, Some(&clock)).map(|m| (m.before, m.after));
        assert_eq!(of(FLAG_ERROR), Some((9, 50)), "an error is a warning too");
        assert_eq!(of(FLAG_WARNING), Some((9, 7)));
        assert_eq!(of(0), None);
        assert_eq!(
            Margins::of(&around, FLAG_ERROR, bits, None),
            Some(Margins { before: 0, after: 0 }),
            "no clock, no margin"
        );
    }
}
