//! What a bank of digital signals does over a stretch of time.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use eventfull_feed_api::Limits;
use eventfull_signal::{Changes, ChangesBuf, GapCause, Levels, LevelsBuf, Strength};
use eventfull_time::Tick;
use ww_tape::levels::{Alphabet, BankShape, Frame, GapCause as TapeCause, LevelBuf, Planes, Signal, Strength as TapeStrength};
use ww_tape::{ItemNum, TrackNum};

use crate::error::Wrong;
use crate::form::{TrackForm, TrackShape};
use crate::receiver::check;

/// The level of every signal of a bank at one time.
///
/// A copy shares what both have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BankLevels {
    shape: Arc<BankShape>,
    base: Arc<Frame>,
    /// Those that are others than in `base`; None for one that is not known. Shared: a batch taken in many parts copies it
    /// only where a part before is still held
    over: Arc<BTreeMap<u32, Option<LevelsBuf>>>,
}

impl BankLevels {
    /// No signal of a bank of `shape` is known.
    pub fn unknown(shape: Arc<BankShape>) -> Self {
        let base = Arc::new(Frame::unknown(&shape));
        Self::of(shape, base)
    }

    pub(crate) fn of(shape: Arc<BankShape>, base: Arc<Frame>) -> Self {
        Self { shape, base, over: Arc::default() }
    }

    /// The signals of the bank.
    pub fn shape(&self) -> &Arc<BankShape> {
        &self.shape
    }

    /// The level of `signal`, read into `room` where it is not held by itself; None where it is not known.
    pub fn level<'a>(&'a self, signal: u32, room: &'a mut LevelBuf) -> Option<Levels<'a>> {
        match self.over.get(&signal) {
            Some(level) => level.as_ref().map(LevelsBuf::levels),
            None => self.base.level(&self.shape, signal, room).then(|| levels_of(room.planes())),
        }
    }

    /// Sets the level of `signal`; None where it is not known.
    pub fn set(&mut self, signal: u32, level: Option<Levels<'_>>) {
        let held = level.map(|level| {
            let mut held = LevelsBuf::default();
            held.set(level);
            held
        });
        Arc::make_mut(&mut self.over).insert(signal, held);
    }

    /// The bytes that it holds beside what it may share.
    fn size(&self) -> usize {
        let one = |level: &Option<LevelsBuf>| level.as_ref().map_or(0, |l| l.levels().value.len().saturating_mul(PLANE_WORD));
        self.over.values().map(one).fold(frame_size(&self.shape), usize::saturating_add)
    }
}

/// The bytes of a word on all four planes.
const PLANE_WORD: usize = 4 * size_of::<u64>();

/// The bytes that the levels of all signals of `shape` take unpacked.
pub(crate) fn frame_size(shape: &BankShape) -> usize {
    shape.wires().div_ceil(8).saturating_mul(4).saturating_add(shape.signals().len().div_ceil(8))
}

/// The bytes that a change of `signal` takes unpacked.
pub(crate) fn change_size(signal: Signal) -> usize {
    let planes = match signal.alphabet {
        Alphabet::Two => 1,
        Alphabet::Four => 2,
        Alphabet::Nine => 4,
    };
    signal.width.words().saturating_mul(planes * size_of::<u64>()).saturating_add(size_of::<i64>())
}

/// Changes of one signal that follow each other, and why it is not known after them where it is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelsRun {
    /// The number of the signal in its bank.
    pub signal: u32,
    /// Its changes in order of time, maybe none. The first after a gap says what the level is.
    pub changes: ChangesBuf,
    /// From when on it is not known, and why: until the next run of the signal, or to the end of the batch.
    pub gap: Option<(Tick, GapCause)>,
}

impl LevelsRun {
    /// Run `signal` without anything yet, of values of `words` words.
    pub fn new(signal: u32, words: usize) -> Self {
        Self { signal, changes: ChangesBuf::new(words), gap: None }
    }

    /// The level after it; None where the signal is then not known. `before` is the one before it.
    fn last<'a>(&'a self, before: Option<Levels<'a>>) -> Option<Levels<'a>> {
        if self.gap.is_some() {
            return None;
        }
        self.changes.len().checked_sub(1).and_then(|i| self.changes.level(i)).or(before)
    }
}

/// What a bank of digital signals does over a stretch of time: the level of each signal at its start, and every change in it.
///
/// A batch starts where the one before it ended, or behind a gap or the beginning of the track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelsBatch {
    /// The track.
    pub track: TrackNum,
    /// The number of its first change.
    pub first_item: ItemNum,
    /// Its first tick.
    pub from: Tick,
    /// The tick after its last one: a change there is in a later batch.
    pub to: Tick,
    /// The levels at [from](Self::from), before any change there. A signal that is not wanted is not known.
    pub start: BankLevels,
    /// What the signals do, by signal and for each of them by time. A signal without a change or a gap has none.
    pub runs: Vec<LevelsRun>,
}

impl LevelsBatch {
    /// What the bank of `form` does in `chunk` from tick `from` on, its first change there numbered `first_item`: a sealed chunk,
    /// as a store holds it. The chunk is not trusted.
    pub fn of_chunk(form: &TrackForm, (first_item, from): (ItemNum, Tick), chunk: &[u8]) -> Result<Self, Wrong> {
        let whole = check::whole(chunk)?;
        let read = whole.chunk().ok_or(Wrong::Mismatch("a chunk of levels"))?;
        let head = read.head();
        if head.track_id != form.id || from.0 < head.first_tick || from.0 > head.latest_end {
            return Err(Wrong::Mismatch("the time asked for"));
        }
        let batch = check::levels(&read, form, first_item, &Limits::DEFAULT)?;
        let batch = if from > batch.from { batch.after(from) } else { batch };
        Ok(Self { first_item, ..batch })
    }

    /// How many changes it has.
    pub fn len(&self) -> usize {
        self.runs.iter().map(|r| r.changes.len()).sum()
    }

    /// Whether no signal changes in it. It says the levels all the same.
    pub fn is_empty(&self) -> bool {
        self.runs.iter().all(|r| r.changes.is_empty())
    }

    /// The bytes that it takes in memory, about.
    pub fn size(&self) -> usize {
        let run = |r: &LevelsRun| size_of::<LevelsRun>().saturating_add(self.size_of_changes(r.signal, r.changes.len()));
        self.runs.iter().map(run).fold(self.start.size(), usize::saturating_add)
    }

    /// The bytes that the other side counts for it unpacked, of the signals `wanted`.
    pub(crate) fn unpacked(&self, wanted: Option<&[u32]>) -> usize {
        let runs = self.runs.iter().filter(|r| is_wanted(wanted, r.signal));
        runs.map(|r| self.size_of_changes(r.signal, r.changes.len()))
            .fold(frame_size(&self.start.shape), usize::saturating_add)
    }

    /// The bytes that its changes take unpacked, without the levels at its start.
    pub fn changes_size(&self) -> usize {
        let run = |r: &LevelsRun| self.size_of_changes(r.signal, r.changes.len());
        self.runs.iter().map(run).fold(0, usize::saturating_add)
    }

    fn size_of_changes(&self, signal: u32, count: usize) -> usize {
        self.start.shape.signal(signal).map_or(0, change_size).saturating_mul(count)
    }

    /// The levels at [to](Self::to), after everything that happens in it.
    pub fn levels_at_end(&self) -> BankLevels {
        let mut levels = self.start.clone();
        self.runs.iter().for_each(|run| levels.follow(run));
        levels
    }

    /// What it does before tick `at`, and what from there on. `at` lies inside it, as no part has no ticks.
    pub fn split(self, at: Tick) -> (Self, Self) {
        let (from, to) = (self.from, self.to);
        let mut parts = LevelsParts::new(self);
        (parts.part(from, at), parts.part(at, to))
    }

    /// It in parts of at most `changes_max` changes each, in order of time. Changes at one tick stay together, so a part with
    /// one tick only may have more.
    pub fn in_parts(self, changes_max: usize) -> Vec<Self> {
        if self.len() <= changes_max {
            return vec![self];
        }
        let (mut from, to) = (self.from, self.to);
        let mut parts = LevelsParts::new(self);
        let ends = parts.ends(changes_max);
        let mut all = Vec::with_capacity(ends.len().saturating_add(1));
        for end in ends.into_iter().map(Tick).chain([to]) {
            all.push(parts.part(from, end));
            from = end;
        }
        all
    }

    /// What it has from tick `from` on.
    pub fn after(self, from: Tick) -> Self {
        let to = self.to;
        LevelsParts::new(self).part(from, to)
    }

    /// Takes what happens at the very end of it: a tick whose other changes may be in the block after it.
    pub(crate) fn take_end(&mut self) -> Option<LevelsEnd> {
        let to = self.to.0;
        let mut runs: Vec<LevelsRun> = Vec::new();
        for run in &mut self.runs {
            let kept = run.changes.ticks().partition_point(|t| *t < to);
            let gap = run.gap.take_if(|(at, _)| at.0 >= to);
            if kept == run.changes.len() && gap.is_none() {
                continue;
            }
            let mut end = LevelsRun { signal: run.signal, changes: run.changes.clone(), gap };
            end.changes.clear();
            (kept..run.changes.len())
                .filter_map(|i| run.changes.level(i))
                .for_each(|level| end.changes.push(to, level));
            run.changes.truncate(kept);
            runs.push(end);
        }
        if runs.is_empty() {
            return None;
        }
        self.runs.retain(|r| !r.changes.is_empty() || r.gap.is_some());
        let start = self.levels_at_end();
        Some(LevelsEnd { start, runs })
    }

    /// Puts `end`, what happened at its first tick in the block before it, in front.
    ///
    /// Its own levels at the start are those after `end`. Of a signal where they are others, they hold.
    pub(crate) fn put_front(&mut self, end: LevelsEnd) {
        let LevelsEnd { start: before, runs } = end;
        let mut after = before.clone();
        for run in &runs {
            after.follow(run);
        }
        let (mut room, mut other) = (LevelBuf::default(), LevelBuf::default());
        let signals: BTreeSet<u32> = runs.iter().map(|r| r.signal).collect();
        let same: BTreeSet<u32> = signals
            .into_iter()
            .filter(|s| after.level(*s, &mut room) == self.start.level(*s, &mut other))
            .collect();
        for signal in &same {
            self.start.set(*signal, before.level(*signal, &mut room));
        }
        let rest = std::mem::take(&mut self.runs);
        self.runs = runs.into_iter().filter(|r| same.contains(&r.signal)).chain(rest).collect();
        // stable: those of one signal stay in their order
        self.runs.sort_by_key(|r| r.signal);
    }
}

impl BankLevels {
    /// The levels after `run`.
    fn follow(&mut self, run: &LevelsRun) {
        if run.gap.is_some() {
            self.set(run.signal, None);
        } else if let Some(level) = run.last(None) {
            self.set(run.signal, Some(level));
        }
    }
}

/// What happened at the tick where a block ends, kept until all of that tick came.
#[derive(Debug, Clone)]
pub(crate) struct LevelsEnd {
    /// The levels before it
    start: BankLevels,
    runs: Vec<LevelsRun>,
}

impl LevelsEnd {
    /// The levels at the end of `batch`, where nothing happens.
    pub fn levels_of(batch: &LevelsBatch) -> Self {
        Self { start: batch.levels_at_end(), runs: Vec::new() }
    }

    /// Whether nothing happens there.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.runs.iter().map(|r| r.changes.len()).sum()
    }

    /// The batch of it alone, from its tick `from` to `to`: nothing else happens before that.
    pub fn until(self, (track, first_item): (TrackNum, ItemNum), from: Tick, to: Tick) -> LevelsBatch {
        LevelsBatch { track, first_item, from, to, start: self.start, runs: self.runs }
    }
}

/// A batch that is taken in parts, one after the other in time.
#[derive(Debug)]
pub(crate) struct LevelsParts {
    batch: LevelsBatch,
    /// Everything that happens, by time: the tick, the run, and its change; the count of its changes stands for its gap
    order: Vec<(i64, usize, usize)>,
    /// How many of them were taken
    taken: usize,
    /// The levels after those
    now: BankLevels,
    next_item: ItemNum,
}

impl LevelsParts {
    pub fn new(batch: LevelsBatch) -> Self {
        let mut order = Vec::with_capacity(batch.len());
        for (i, run) in batch.runs.iter().enumerate() {
            order.extend(run.changes.ticks().iter().enumerate().map(|(k, tick)| (*tick, i, k)));
            order.extend(run.gap.map(|(at, _)| (at.0, i, run.changes.len())));
        }
        // stable: those of one signal at one tick stay in their order
        order.sort_by_key(|(tick, ..)| *tick);
        Self {
            now: batch.start.clone(),
            next_item: batch.first_item,
            batch,
            order,
            taken: 0,
        }
    }

    /// The ticks at which something happens, after the first tick of the batch.
    pub fn cuts(&self) -> Vec<i64> {
        let mut ticks: Vec<i64> = self.order.iter().map(|(tick, ..)| *tick).filter(|t| *t > self.batch.from.0).collect();
        ticks.dedup();
        ticks
    }

    /// The ticks to take it apart at for parts of at most `max` things that happen.
    fn ends(&self, max: usize) -> Vec<i64> {
        let (mut ends, mut begun, mut last) = (Vec::new(), 0_usize, None);
        let ticks = self.order.iter().map(|(tick, ..)| *tick);
        let mut before = self.batch.from.0;
        for (i, tick) in ticks.enumerate() {
            if tick > before {
                last = Some((i, tick));
                before = tick;
            }
            if i.saturating_sub(begun) >= max
                && let Some((at, tick)) = last.take()
            {
                ends.push(tick);
                begun = at;
            }
        }
        ends
    }

    /// What is from `from` to `to`, both after the part before. What lies between the two parts is passed over.
    pub fn part(&mut self, from: Tick, to: Tick) -> LevelsBatch {
        let to = to.min(self.batch.to);
        let _passed = self.take(from.0);
        let (start, first_item) = (self.now.clone(), self.next_item);
        // the end of the batch takes what happens right there with it
        let runs = self.take(if to == self.batch.to { i64::MAX } else { to.0 });
        LevelsBatch { track: self.batch.track, first_item, from, to, start, runs }
    }

    /// The runs of what happens before tick `to`, all after that which was taken.
    fn take(&mut self, to: i64) -> Vec<LevelsRun> {
        let rest = self.order.get(self.taken..).unwrap_or_default();
        let count = if to == i64::MAX {
            rest.len()
        } else {
            rest.partition_point(|(tick, ..)| *tick < to)
        };
        let mut runs: BTreeMap<u32, Vec<LevelsRun>> = BTreeMap::new();
        for (tick, i, k) in rest.iter().take(count) {
            let Some(run) = self.batch.runs.get(*i) else { continue };
            let level = run.changes.level(*k);
            let of = runs.entry(run.signal).or_default();
            if of.last().is_none_or(|last| last.gap.is_some()) {
                of.push(LevelsRun {
                    signal: run.signal,
                    changes: ChangesBuf::new(run.changes.words()),
                    gap: None,
                });
            }
            let Some(last) = of.last_mut() else { continue };
            match level {
                Some(level) => {
                    last.changes.push(*tick, level);
                    self.next_item = self.next_item.checked_add(1).unwrap_or(self.next_item);
                }
                None => last.gap = run.gap,
            }
        }
        self.taken = self.taken.saturating_add(count);
        let runs: Vec<LevelsRun> = runs.into_values().flatten().collect();
        for run in &runs {
            self.now.follow(run);
        }
        runs
    }
}

/// Whether `signal` is among those `wanted`, which ascend; None wants all.
pub(crate) fn is_wanted(wanted: Option<&[u32]>, signal: u32) -> bool {
    wanted.is_none_or(|wanted| wanted.binary_search(&signal).is_ok())
}

/// Why the signals wanted of a track cannot be picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WantedError {
    /// Signals are wanted of a track that is no bank of digital signals.
    NoBank(TrackNum),
    /// The bank has no such signal.
    NoSignal {
        /// The bank.
        track: TrackNum,
        /// The signal wanted.
        signal: u32,
        /// How many signals the bank has.
        signals: usize,
    },
}

impl fmt::Display for WantedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoBank(track) => write!(f, "track {}: signals are wanted of it, and it is no bank of signals", track.get()),
            Self::NoSignal { track, signal, signals } => {
                write!(f, "track {}: signal {signal} is wanted of a bank of {signals}", track.get())
            }
        }
    }
}

impl Error for WantedError {}

impl TrackForm {
    /// Checks that `signals`, which ascend, can be picked from the track.
    pub fn check_wanted(&self, signals: &[u32]) -> Result<(), WantedError> {
        let TrackShape::Levels(shape) = &self.shape else {
            return Err(WantedError::NoBank(self.number));
        };
        match signals.last().filter(|last| shape.signal(**last).is_none()) {
            Some(signal) => Err(WantedError::NoSignal {
                track: self.number,
                signal: *signal,
                signals: shape.signals().len(),
            }),
            None => Ok(()),
        }
    }
}

/// `planes` of a tape as levels.
pub fn levels_of(planes: Planes<'_>) -> Levels<'_> {
    let used = |plane: &&[u64]| plane.iter().any(|w| *w != 0);
    Levels {
        value: planes.value,
        other: planes.other.filter(used),
        strength: planes
            .strength
            .filter(|s| used(&s.weak) || used(&s.special))
            .map(|s| Strength { weak: s.weak, special: s.special }),
    }
}

/// `levels` as a tape has them.
pub fn planes_of(levels: Levels<'_>) -> Planes<'_> {
    Planes {
        value: levels.value,
        other: levels.other,
        strength: levels.strength.map(|s| TapeStrength { weak: s.weak, special: s.special }),
    }
}

/// The levels of `changes` as a tape has them.
pub fn planes_of_changes(changes: Changes<'_>) -> Planes<'_> {
    Planes {
        value: changes.value,
        other: changes.other,
        strength: changes.strength.map(|s| TapeStrength { weak: s.weak, special: s.special }),
    }
}

/// Why a signal is not known, from what a tape says.
pub fn cause_of(cause: TapeCause) -> GapCause {
    match cause {
        TapeCause::NOT_RECORDED => GapCause::NotRecorded,
        TapeCause::DROPPED => GapCause::Dropped,
        // one of a newer writer too
        _ => GapCause::Lost,
    }
}

/// `cause` as a tape says it.
pub fn tape_cause_of(cause: GapCause) -> TapeCause {
    match cause {
        GapCause::NotRecorded => TapeCause::NOT_RECORDED,
        GapCause::Dropped => TapeCause::DROPPED,
        GapCause::NotStarted => TapeCause::NOT_KNOWN,
        _ => TapeCause::LOST,
    }
}

/// Why the signals of a bank are not known in a gap of the feed.
pub fn cause_of_gap(cause: eventfull_feed_api::GapCause) -> GapCause {
    use eventfull_feed_api::GapCause as Feed;
    match cause {
        Feed::MemoryLimit | Feed::Removed => GapCause::Dropped,
        Feed::NotRecorded => GapCause::NotRecorded,
        Feed::Damaged => GapCause::Damaged,
        Feed::FellBehind | Feed::TooLarge | Feed::SourceLost | Feed::SourceLostUncounted | Feed::Unknown(_) => GapCause::Lost,
    }
}
