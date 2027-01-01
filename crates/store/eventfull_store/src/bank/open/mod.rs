//! The changes of a bank that no chunk holds yet: [OpenBank], shared with the readers of the process.
//!
//! A reader takes the whole of it by one reference count. The writer goes on with a copy of what it changes only while a
//! reader holds it: the list of the signals that changed, and of a signal that changes again its newest changes, at most
//! [RUN_CHANGES]. A signal that did not change costs its level, a place in it and a slot: for one wire 16 bytes, 8 more for
//! each further plane a signal of the bank uses.

use std::sync::Arc;

use ww_tape::levels::{GapCause, LEVELS_CHANGES_MAX, LEVELS_COST_MAX, LEVELS_STRETCHES_MAX, LevelsPushError, Planes, Signal, Strength};

use super::force::{Bits, Force, Places, is_equal, upper, used};
use super::{BankRefused, Instants};

/// Changes of a signal frozen for sharing at once: a push copies at most this many.
const RUN_CHANGES: usize = 1024;

/// No slot: the signal did not change.
const NO_SLOT: u32 = u32::MAX;

/// What a stretch counts of [LEVELS_COST_MAX]: the longest a chunk's directory has for one.
const STRETCH_COST: usize = 33;

/// What of [LEVELS_COST_MAX] and [LEVELS_STRETCHES_MAX] is left to the chunk's own count, which rounds up.
const COST_SPARE: usize = 4 << 10;
const STRETCHES_SPARE: usize = 8;

/// Bytes a signal that changed takes beside its changes: itself and the place that names it, with the counts it is shared by
/// and the room its list grows by.
const SIGNAL_BYTES: usize = size_of::<OpenSignal>() + 4 * size_of::<usize>();

/// Bytes a frozen run takes beside its changes, counted the same way.
const RUN_BYTES: usize = size_of::<BankRun>() + 4 * size_of::<usize>();

/// Changes of one signal in order, with no gap between them.
#[derive(Debug, Clone, Default)]
pub struct BankRun {
    ticks: Vec<i64>,
    value: Vec<u64>,
    /// `other`, `weak`, `special`, each empty or a value per change; None while no level needs one
    upper: Option<Box<[Vec<u64>; 3]>>,
    /// The signal is not known from this tick on, behind the changes
    gap: Option<(i64, GapCause)>,
}

impl BankRun {
    /// The tick of each change, in order.
    pub fn ticks(&self) -> &[i64] {
        &self.ticks
    }

    /// From which tick on the signal is not known behind the changes, and why; None where the next run goes on.
    pub fn gap(&self) -> Option<(i64, GapCause)> {
        self.gap
    }

    /// The levels from each change on.
    pub fn levels(&self) -> Planes<'_> {
        let plane = |i: usize| self.upper.as_ref().and_then(|u| u.get(i)).filter(|p| !p.is_empty()).map(Vec::as_slice);
        Planes {
            value: &self.value,
            other: plane(0),
            strength: plane(1).zip(plane(2)).map(|(weak, special)| Strength { weak, special }),
        }
    }

    fn level(&self, i: usize) -> Option<Planes<'_>> {
        let words = self.value.len().checked_div(self.ticks.len())?;
        self.levels().part(i, 1, words)
    }

    fn last_level(&self) -> Option<Planes<'_>> {
        self.level(self.ticks.len().checked_sub(1)?)
    }

    fn push(&mut self, tick: i64, level: Planes<'_>) {
        let held = self.value.len();
        self.ticks.push(tick);
        self.value.extend_from_slice(level.value);
        let from = upper(level);
        let is_strong = from.iter().skip(1).flatten().any(|p| used(p).is_some());
        let needed = [from.first().copied().flatten().and_then(used).is_some(), is_strong, is_strong];
        if self.upper.is_none() && !needed.contains(&true) {
            return;
        }
        let planes = self.upper.get_or_insert_default();
        for ((plane, from), needed) in planes.iter_mut().zip(from).zip(needed) {
            if needed || !plane.is_empty() {
                plane.resize(held, 0);
                match from {
                    Some(from) => plane.extend_from_slice(from),
                    None => plane.resize(self.value.len(), 0),
                }
            }
        }
    }

    /// Let the last change go.
    fn pop(&mut self, words: usize) {
        self.ticks.pop();
        let len = self.ticks.len() * words;
        self.value.truncate(len);
        for plane in self.upper.iter_mut().flat_map(|u| u.iter_mut()).filter(|p| !p.is_empty()) {
            plane.truncate(len);
        }
    }

    /// The changes from tick `to` on, and the gap where it begins there or later.
    fn after(&self, to: i64, words: usize) -> Self {
        let from = self.ticks.partition_point(|t| *t < to);
        let tail = |plane: &Vec<u64>| plane.get(from * words..).unwrap_or_default().to_vec();
        Self {
            ticks: self.ticks.get(from..).unwrap_or_default().to_vec(),
            value: tail(&self.value),
            upper: self.upper.as_ref().map(|u| Box::new(u.each_ref().map(tail))),
            gap: self.gap.filter(|(at, _)| *at >= to),
        }
    }

    fn is_empty(&self) -> bool {
        self.ticks.is_empty() && self.gap.is_none()
    }

    /// Bytes its changes take, those there is room for included.
    fn bytes(&self) -> usize {
        let upper = self
            .upper
            .as_ref()
            .map_or(0, |u| size_of_val(&**u) + u.iter().map(|p| p.capacity() * size_of::<u64>()).sum::<usize>());
        self.ticks.capacity() * size_of::<i64>() + self.value.capacity() * size_of::<u64>() + upper
    }
}

/// What one signal did since the open chunk's start.
#[derive(Debug, Clone)]
struct OpenSignal {
    signal: u32,
    /// Shared with readers
    frozen: Vec<Arc<BankRun>>,
    tail: BankRun,
}

impl OpenSignal {
    fn runs(&self) -> impl DoubleEndedIterator<Item = &BankRun> {
        self.frozen.iter().map(Arc::as_ref).chain(std::iter::once(&self.tail))
    }

    /// The level behind the runs `runs`, `base` where they hold none.
    fn behind<'r>(mut runs: impl DoubleEndedIterator<Item = &'r BankRun>, base: Option<Planes<'r>>) -> Option<Planes<'r>> {
        match runs.rfind(|r| !r.is_empty()) {
            Some(run) if run.gap.is_some() => None,
            Some(run) => run.last_level(),
            None => base,
        }
    }

    fn level<'a>(&'a self, base: Option<Planes<'a>>) -> Option<Planes<'a>> {
        Self::behind(self.runs(), base)
    }

    /// The tick of its last change or gap.
    fn last(&self) -> Option<i64> {
        let last = |r: &BankRun| r.gap.map(|(at, _)| at).or(r.ticks.last().copied());
        self.runs().rev().find_map(last)
    }

    fn freeze(&mut self) {
        self.frozen.push(Arc::new(std::mem::take(&mut self.tail)));
    }

    /// Take the changes from `from` on that go the short way, where a value is one word of levels 0 and 1; the first
    /// that does not.
    fn take_words(&mut self, (ticks, value): (&[i64], &[u64]), from: usize, instants: Instants) -> usize {
        let tail = &mut self.tail;
        let (Some(mut tick), Some(mut word)) = (tail.ticks.last().copied(), tail.value.last().copied()) else {
            return from;
        };
        if tail.upper.is_some() || tail.gap.is_some() {
            return from;
        }
        let mut at = from;
        for (t, v) in ticks.iter().zip(value).skip(from) {
            if (*t == tick && instants == Instants::Settled) || (tail.ticks.len() >= RUN_CHANGES && *v != word) {
                break;
            }
            if *v != word {
                tail.ticks.push(*t);
                tail.value.push(*v);
                (tick, word) = (*t, *v);
            }
            at += 1;
        }
        at
    }

    /// Take the level `level` from `tick` on.
    fn take(&mut self, (tick, level): (i64, Planes<'_>), base: Option<Planes<'_>>, instants: Instants) {
        let words = level.value.len();
        let held = self.tail.ticks.len();
        let is_same_tick = instants == Instants::Settled && self.tail.gap.is_none() && self.tail.ticks.last() == Some(&tick);
        if !is_same_tick {
            if self.level(base).is_some_and(|now| is_equal(now, level)) {
                return;
            }
            // only where a tick begins: what the tail holds of an instant may still settle
            if held >= RUN_CHANGES || self.tail.gap.is_some() {
                self.freeze();
            }
            self.tail.push(tick, level);
            return;
        }
        if self.tail.last_level().is_some_and(|now| is_equal(now, level)) {
            return;
        }
        // left and came back within the tick: two changes, the last of them to the level before it
        let is_back = held >= 2 && self.tail.ticks.get(held - 2) == Some(&tick);
        if is_back {
            self.tail.pop(words);
        } else {
            let before = match held.checked_sub(2) {
                Some(i) => self.tail.level(i),
                None => Self::behind(self.frozen.iter().map(Arc::as_ref), base),
            };
            if before.is_some_and(|before| is_equal(before, level)) {
                self.tail.push(tick, level);
                return;
            }
        }
        self.tail.pop(words);
        self.tail.push(tick, level);
    }

    fn changes(&self) -> usize {
        self.runs().map(|r| r.ticks.len()).sum()
    }

    /// Bytes the frozen runs from `from` on and the tail take.
    fn bytes_from(&self, from: usize) -> usize {
        let frozen = self.frozen.get(from..).unwrap_or_default();
        frozen.iter().map(|r| r.bytes() + RUN_BYTES).sum::<usize>() + self.tail.bytes()
    }
}

/// The open part of a bank: the changes since the last chunk, and the levels where they begin.
#[derive(Debug, Clone)]
pub struct OpenBank {
    places: Arc<Places>,
    /// The tick the levels in force are of
    start: i64,
    /// Every change before it is in
    known_to: i64,
    /// The latest tick of a change, gap or level said at the start
    last: Option<i64>,
    base: Arc<Force>,
    /// The signals whose level was said at the start, where it was not known before: no change
    stated: Arc<Bits>,
    /// Each signal's place in `open`, [NO_SLOT] for none
    slots: Arc<Vec<u32>>,
    open: Vec<Arc<OpenSignal>>,
    changes: usize,
    /// Stretches and gaps, as a chunk counts them at most
    stretches: usize,
    /// As a chunk counts [LEVELS_COST_MAX], or more
    cost: usize,
    /// Bytes the signals that changed take
    bytes: usize,
}

/// Signal `signal` as a place in a list.
fn index(signal: u32) -> usize {
    usize::try_from(signal).expect("a bank has at most a Mi signals")
}

/// What one change of `signal` counts of [LEVELS_COST_MAX].
fn change_cost(signal: Signal) -> usize {
    signal.width.bytes() * signal.alphabet.planes() + 10
}

impl OpenBank {
    /// A bank that begins at `start`, no level known.
    pub(crate) fn new(places: Arc<Places>, start: i64) -> Self {
        let signals = places.shape.signals().len();
        Self {
            start,
            known_to: start,
            last: None,
            base: Arc::new(Force::new(Arc::clone(&places))),
            stated: Arc::new(Bits::new(signals)),
            slots: Arc::new(vec![NO_SLOT; signals]),
            open: Vec::new(),
            changes: 0,
            stretches: 0,
            cost: 0,
            bytes: 0,
            places,
        }
    }

    pub(crate) fn places(&self) -> &Arc<Places> {
        &self.places
    }

    /// The tick it begins at: every change before is in the chunks.
    pub fn start(&self) -> i64 {
        self.start
    }

    /// Every change before this tick is in; those it holds of later ticks are not to be told yet.
    pub fn known_to(&self) -> i64 {
        self.known_to
    }

    /// The latest tick anything was said at.
    pub(crate) fn last(&self) -> Option<i64> {
        self.last
    }

    pub(crate) fn changes(&self) -> usize {
        self.changes
    }

    /// Bytes the signals that changed take, their changes and the room their lists grow by included.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Whether nothing was said since the start.
    pub(crate) fn is_empty(&self) -> bool {
        self.open.is_empty() && self.stated.is_empty()
    }

    pub(crate) fn base(&self) -> &Force {
        &self.base
    }

    /// The signals that changed, each with its changes in order.
    pub(crate) fn signals(&self) -> impl Iterator<Item = (u32, impl Iterator<Item = &BankRun>)> {
        self.open.iter().map(|o| (o.signal, o.runs()))
    }

    fn open_of(&self, signal: usize) -> Option<&Arc<OpenSignal>> {
        self.open.get(index(*self.slots.get(signal)?))
    }

    /// What signal `signal` is at [Self::start], before any change there; None where that is not known.
    pub fn level(&self, signal: u32) -> Option<Planes<'_>> {
        self.base.level(index(signal))
    }

    /// Run `i` of the changes of signal `signal`, in order; None past the last. A run may hold no change.
    pub fn run(&self, signal: u32, i: usize) -> Option<&BankRun> {
        let open = self.open_of(index(signal))?;
        match open.frozen.len() {
            n if i < n => open.frozen.get(i).map(Arc::as_ref),
            n if i == n => Some(&open.tail),
            _ => None,
        }
    }

    /// Everything before `to` is in.
    pub(crate) fn advance(&mut self, to: i64) {
        self.known_to = self.known_to.max(to);
    }

    /// The changes before [Self::known_to].
    pub(crate) fn ready(&self) -> usize {
        let of = |r: &BankRun| r.ticks.partition_point(|t| *t < self.known_to);
        self.open.iter().flat_map(|o| o.runs()).map(of).sum()
    }

    /// Whether a signal changes, or is not known any more, from `from` up to `to`.
    pub(crate) fn is_changed(&self, from: i64, to: i64) -> bool {
        let is_inside = |t: i64| (from..to).contains(&t);
        let of = |r: &BankRun| {
            let next = r.ticks.get(r.ticks.partition_point(|t| *t < from));
            next.is_some_and(|t| is_inside(*t)) || r.gap.is_some_and(|(at, _)| is_inside(at))
        };
        self.open.iter().flat_map(|o| o.runs()).any(of)
    }

    /// How many changes there are from `from` up to [Self::known_to].
    pub(crate) fn changes_from(&self, from: i64) -> usize {
        let upto = |r: &BankRun, tick: i64| r.ticks.partition_point(|t| *t < tick);
        let of = |r: &BankRun| upto(r, self.known_to).saturating_sub(upto(r, from));
        self.open.iter().flat_map(|o| o.runs()).map(of).sum()
    }

    /// Whether signal `signal` may be told of something at `at`.
    fn in_order(&self, signal: u32, at: i64) -> Result<Signal, BankRefused> {
        let s = self.places.signal(signal).ok_or(BankRefused::Push(LevelsPushError::Signal(signal)))?;
        let last = self.open_of(index(signal)).and_then(|o| o.last());
        let after = last.map_or(self.known_to, |last| last.max(self.known_to));
        if at < after {
            return Err(BankRefused::Push(LevelsPushError::Order { at, after }));
        }
        Ok(s)
    }

    /// Whether `changes` more of `signal` and `stretches` more fit a chunk with those held.
    fn has_room(&self, signal: Signal, changes: usize, stretches: usize) -> Result<(), BankRefused> {
        let cost = change_cost(signal).saturating_mul(changes).saturating_add(stretches * STRETCH_COST);
        let fits = |held: usize| {
            held.saturating_add(changes) <= LEVELS_CHANGES_MAX as usize
                && cost.saturating_add(if held == 0 { 0 } else { self.cost }) <= LEVELS_COST_MAX - COST_SPARE
        };
        if !fits(0) {
            return Err(BankRefused::BatchTooLong { changes });
        }
        if !fits(self.changes) || self.stretches + stretches > LEVELS_STRETCHES_MAX - STRETCHES_SPARE {
            return Err(BankRefused::OpenFull { changes: self.changes });
        }
        Ok(())
    }

    /// Changes in a run of signal `signal` at most: no more than a stretch of a chunk takes.
    fn run_changes(signal: Signal) -> usize {
        signal.width.stretch_changes_max().min(RUN_CHANGES)
    }

    /// Take `levels` of signal `signal`, one for each of `ticks`; how many of them are changes. Refused, nothing of it
    /// is taken.
    pub(crate) fn push(&mut self, signal: u32, (ticks, levels): (&[i64], Planes<'_>), instants: Instants) -> Result<usize, BankRefused> {
        let Some((first, last)) = ticks.first().zip(ticks.last()) else {
            return Ok(0);
        };
        let s = self.in_order(signal, *first)?;
        if !ticks.is_sorted() {
            return Err(BankRefused::Push(LevelsPushError::Falling));
        }
        let words = s.width.words();
        let seen = levels.check(s.width).map_err(|e| BankRefused::Push(LevelsPushError::Levels(e)))?;
        if levels.value.len() != ticks.len() * words {
            let why = ww_tape::levels::LevelsError::PlaneLength;
            return Err(BankRefused::Push(LevelsPushError::Levels(why)));
        }
        if !seen.is_within(s.alphabet.levels()) {
            return Err(BankRefused::Push(LevelsPushError::Alphabet));
        }
        self.has_room(s, ticks.len(), ticks.len() / Self::run_changes(s) + 3)?;
        self.last = self.last.max(Some(*last));
        let i = index(signal);
        let mut at = self.state(i, (ticks, levels), words, instants);
        let level = |k: usize| levels.part(k, 1, words).expect("the count of the levels was checked");
        if self.open_of(i).is_none() {
            // a signal gets its lists at its first change
            let base = self.base.level(i);
            while at < ticks.len() && base.is_some_and(|base| is_equal(base, level(at))) {
                at += 1;
            }
            if at == ticks.len() {
                return Ok(0);
            }
            self.make_open(signal);
        }
        let base = self.base.level(i);
        let slot = self.slots.get(i).copied().unwrap_or(NO_SLOT);
        let shared = self.open.get_mut(slot as usize).expect("made above");
        let (held, runs) = (shared.tail.ticks.len(), shared.frozen.len());
        self.bytes -= shared.tail.bytes();
        let open = Arc::make_mut(shared);
        let is_short = words == 1 && levels.other.is_none() && levels.strength.is_none();
        while at < ticks.len() {
            if is_short {
                at = open.take_words((ticks, levels.value), at, instants);
            }
            if let Some(tick) = ticks.get(at) {
                open.take((*tick, level(at)), base, instants);
                at += 1;
            }
        }
        // what was frozen before stays as it is
        self.bytes += open.bytes_from(runs);
        let frozen = open.frozen.get(runs..).unwrap_or_default();
        let now = frozen.iter().map(|r| r.ticks.len()).sum::<usize>() + open.tail.ticks.len();
        let runs = frozen.len();
        // an instant that settles may take changes back
        self.changes = self.changes + now - held;
        self.cost = self.cost + now * change_cost(s) - held * change_cost(s);
        self.stretch(runs);
        Ok(now.saturating_sub(held))
    }

    fn stretch(&mut self, n: usize) {
        self.stretches += n;
        self.cost += n * STRETCH_COST;
    }

    fn make_open(&mut self, signal: u32) {
        let slot = u32::try_from(self.open.len()).expect("no more than the signals of the bank");
        if let Some(s) = Arc::make_mut(&mut self.slots).get_mut(index(signal)) {
            *s = slot;
        }
        self.open.push(Arc::new(OpenSignal { signal, frozen: Vec::new(), tail: BankRun::default() }));
        self.bytes += SIGNAL_BYTES;
        self.stretch(1);
    }

    /// The level signal `i` is said to have at the start, where it was not known: how many of `ticks` say it.
    fn state(&mut self, i: usize, (ticks, levels): (&[i64], Planes<'_>), words: usize, instants: Instants) -> usize {
        let is_stated = self.stated.has(i) && instants == Instants::Settled;
        if self.open_of(i).is_some() || (self.base.is_known(i) && !is_stated) {
            return 0;
        }
        let at_start = ticks.partition_point(|t| *t <= self.start);
        let n = match instants {
            Instants::Settled => at_start,
            Instants::Every => at_start.min(1),
        };
        if let Some(last) = n.checked_sub(1) {
            Arc::make_mut(&mut self.base).set(i, levels.part(last, 1, words));
            Arc::make_mut(&mut self.stated).set(i, true);
        }
        n
    }

    /// Signal `signal` is not known from `from` on until its next level.
    pub(crate) fn gap(&mut self, signal: u32, from: i64, cause: GapCause) -> Result<(), BankRefused> {
        let s = self.in_order(signal, from)?;
        let i = index(signal);
        let is_known = match self.open_of(i) {
            Some(open) => open.level(self.base.level(i)).is_some(),
            None => self.base.is_known(i),
        };
        if !is_known {
            return Ok(());
        }
        self.has_room(s, 0, 4)?;
        self.last = self.last.max(Some(from));
        if self.open_of(i).is_none() {
            self.make_open(signal);
        }
        let slot = self.slots.get(i).copied().unwrap_or(NO_SLOT);
        let shared = self.open.get_mut(slot as usize).expect("made above");
        self.bytes -= shared.tail.bytes();
        let runs = shared.frozen.len();
        let open = Arc::make_mut(shared);
        open.tail.gap = Some((from, cause));
        open.freeze();
        self.bytes += open.bytes_from(runs);
        self.stretch(3);
        Ok(())
    }

    /// Let go of what a chunk that ends at `to` holds: the bank begins there, with what is said of `to` and later.
    pub(crate) fn drop_before(&mut self, to: i64) {
        let base = Arc::make_mut(&mut self.base);
        let slots = Arc::make_mut(&mut self.slots);
        let mut kept = Vec::new();
        (self.changes, self.stretches, self.cost, self.bytes) = (0, 0, 0, 0);
        for open in self.open.drain(..) {
            let i = index(open.signal);
            let signal = self.places.signal(open.signal).expect("a signal of the bank");
            let words = signal.width.words();
            for run in open.runs() {
                let n = run.ticks.partition_point(|t| *t < to);
                if let Some(level) = n.checked_sub(1).and_then(|last| run.level(last)) {
                    base.set(i, Some(level));
                }
                if run.gap.is_some_and(|(at, _)| at < to) {
                    base.set(i, None);
                }
            }
            let slot = slots.get_mut(i).expect("a signal of the bank");
            *slot = NO_SLOT;
            let first = |r: &BankRun| r.ticks.first().copied().or(r.gap.map(|(at, _)| at));
            let mut rest = OpenSignal {
                signal: open.signal,
                frozen: Vec::new(),
                tail: open.tail.after(to, words),
            };
            for run in &open.frozen {
                if first(run).is_some_and(|at| at >= to) {
                    rest.frozen.push(Arc::clone(run));
                    continue;
                }
                let run = run.after(to, words);
                if !run.is_empty() {
                    rest.frozen.push(Arc::new(run));
                }
            }
            if rest.frozen.is_empty() && rest.tail.is_empty() {
                continue;
            }
            *slot = u32::try_from(kept.len()).expect("no more than the signals of the bank");
            let changes = rest.changes();
            self.changes += changes;
            let stretches = 1 + rest.frozen.len() + 2 * rest.runs().filter(|r| r.gap.is_some()).count();
            self.stretches += stretches;
            self.cost += changes * change_cost(signal) + stretches * STRETCH_COST;
            self.bytes += SIGNAL_BYTES + rest.bytes_from(0);
            kept.push(Arc::new(rest));
        }
        self.open = kept;
        Arc::make_mut(&mut self.stated).clear();
        self.start = to;
        self.known_to = self.known_to.max(to);
    }
}

#[cfg(test)]
mod tests;
