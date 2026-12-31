//! A signal as a plain list of its ticks: [Model].

use eventfull_signal::{Alphabet, At, Edge, GapCause, Level, Repeats, SignalInfo};
use eventfull_time::{ClockKey, Tick, TickSpan, Ticks};
use exact_units::Count;

/// The levels of a signal's wires, wire 0 first.
pub type Value = Vec<Level>;

/// The levels written as a number, the highest wire first: `"0Z"` is Z on wire 0.
///
/// # Panics
///
/// For a letter that names no level.
pub fn value(text: &str) -> Value {
    let of = |c| Level::ALL.into_iter().find(|l| l.letter() == c).expect("a level's letter");
    text.chars().rev().map(of).collect()
}

/// A signal at one tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    /// Not known.
    Gap {
        /// Why.
        cause: GapCause,
        /// Of a joined signal, the lowest part in a gap here.
        part: usize,
    },
    /// Known: every level it had at the tick, in order. Behind a gap the first is the one stated, elsewhere all are
    /// changes, and there may be none.
    Known(Vec<Value>),
}

/// What a read gives, one change at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(missing_docs, reason = "each is the step of the same name")]
pub enum Event {
    Start {
        at: i64,
        level: Option<Value>,
    },
    Change {
        tick: i64,
        level: Value,
    },
    Gap {
        start: i64,
        end: i64,
        cause: GapCause,
        then: Option<Value>,
    },
    Held(i64),
    End(i64),
}

/// A signal as the list of its ticks from tick 0 on, before which it is not known.
#[derive(Debug, Clone)]
pub struct Model {
    /// What the signal is.
    pub info: SignalInfo,
    /// Its ticks; what is known ends behind them.
    pub slots: Vec<Slot>,
    /// Whether nothing follows.
    pub is_ended: bool,
    /// Changes and starts lie at multiples of it, gaps begin a tick behind one.
    pub step: i64,
    /// Whether a gap may name any of its causes, wherever a range cuts it.
    pub is_any_cause: bool,
    /// Why it is not known before tick 0.
    pub before: GapCause,
    pub(crate) lost: Option<GapCause>,
}

impl Model {
    /// A signal of `width` wires nothing is known of, on clock 1, its times exact.
    pub fn new(width: usize, alphabet: Alphabet) -> Self {
        Self {
            info: SignalInfo {
                width: Count::new(width as u32),
                alphabet,
                clock: ClockKey(1),
                early: Ticks(0),
            },
            slots: Vec::new(),
            is_ended: false,
            step: 1,
            is_any_cause: false,
            before: GapCause::NotStarted,
            lost: Some(GapCause::NotStarted),
        }
    }

    /// A model of the slots `slots`.
    pub fn of_slots(info: SignalInfo, slots: Vec<Slot>, is_ended: bool) -> Self {
        Self {
            info,
            slots,
            is_ended,
            step: 1,
            is_any_cause: false,
            before: GapCause::NotStarted,
            lost: None,
        }
    }

    /// The first tick not known.
    pub fn known_to(&self) -> i64 {
        self.slots.len() as i64
    }

    /// Everything before `at` is told.
    ///
    /// # Panics
    ///
    /// Where the test asks for what the model does not hold.
    pub fn hold_to(&mut self, at: i64) -> &mut Self {
        assert!(at >= self.known_to(), "a model is written forward");
        let slot = self.lost.map_or(Slot::Known(Vec::new()), |cause| Slot::Gap { cause, part: 0 });
        self.slots.resize(at as usize, slot);
        self
    }

    /// The slot of tick `at`, made where it is the next.
    fn slot(&mut self, at: i64) -> &mut Vec<Value> {
        if at >= self.known_to() {
            self.hold_to(at + 1);
        }
        assert_eq!(at + 1, self.known_to(), "a model is written forward");
        match self.slots.last_mut() {
            Some(Slot::Known(values)) => values,
            _ => panic!("tick {at} lies in a gap"),
        }
    }

    /// Known from `at` on, at first with `level`.
    ///
    /// # Panics
    ///
    /// Where the test asks for what the model does not hold.
    pub fn start(&mut self, at: i64, level: Value) -> &mut Self {
        assert_eq!(level.len(), self.info.width.get() as usize, "a level per wire");
        self.hold_to(at);
        assert!(self.lost.take().is_some(), "a start ends a gap");
        self.slot(at).push(level);
        self
    }

    /// Changes to `level` at `at`, where it differs.
    pub fn change(&mut self, at: i64, level: Value) -> &mut Self {
        if level != self.level_now() {
            self.slot(at).push(level);
        }
        self
    }

    /// Not known from `at` on.
    pub fn lose(&mut self, at: i64, cause: GapCause) -> &mut Self {
        self.hold_to(at);
        self.lost = Some(cause);
        self
    }

    /// Ends at `at`.
    pub fn end(&mut self, at: i64) -> &mut Self {
        self.hold_to(at);
        self.is_ended = true;
        self
    }

    /// The level at the end of what is told.
    ///
    /// # Panics
    ///
    /// Where the test asks for what the model does not hold.
    pub fn level_now(&self) -> Value {
        self.level_before(self.known_to()).expect("known here")
    }

    /// The most levels at one tick.
    pub fn several(&self) -> usize {
        let of = |s: &Slot| match s {
            Slot::Known(values) => values.len(),
            Slot::Gap { .. } => 0,
        };
        self.slots.iter().map(of).max().unwrap_or(0)
    }

    /// Whether tick `at` is known.
    pub fn is_known(&self, at: i64) -> bool {
        matches!(usize::try_from(at).ok().and_then(|i| self.slots.get(i)), Some(Slot::Known(_)))
    }

    /// The level just before tick `at`; None where it is not known there.
    pub fn level_before(&self, at: i64) -> Option<Value> {
        (0..at)
            .rev()
            .map_while(|t| match self.slots.get(t as usize)? {
                Slot::Known(values) => Some(values),
                Slot::Gap { .. } => None,
            })
            .find_map(|values| values.last().cloned())
            .filter(|_| self.is_known(at - 1))
    }

    /// The levels at tick `at` as a read gives them: the one stated there and the changes.
    fn at_tick(&self, at: i64, repeats: Repeats) -> (Option<Value>, Vec<Value>) {
        let Slot::Known(values) = &self.slots[at as usize] else {
            return (None, Vec::new());
        };
        let before = self.level_before(at);
        match (before, repeats) {
            (None, Repeats::Last) => (values.last().cloned(), Vec::new()),
            (None, Repeats::All) => (values.first().cloned(), values[1..].to_vec()),
            (Some(before), Repeats::Last) => (None, values.last().filter(|v| **v != before).cloned().into_iter().collect()),
            (Some(_), Repeats::All) => (None, values.clone()),
        }
    }

    /// The cause of the gap at `at`, of a read from `from` on.
    fn cause(&self, at: i64, from: i64) -> GapCause {
        let of = |t: i64| match usize::try_from(t).ok().and_then(|i| self.slots.get(i)) {
            Some(Slot::Gap { cause, part }) => Some((*part, *cause)),
            Some(Slot::Known(_)) => None,
            None => (t < 0).then_some((0, self.before)),
        };
        // a read that begins in a gap knows nothing of where that began
        let before = if at == from { of(at - 1) } else { None };
        let found = [of(at), before].into_iter().flatten().min_by_key(|(part, _)| *part);
        found.expect("a gap here").1
    }

    /// Everything a read of `[from, to)` gives.
    pub fn read(&self, from: i64, to: i64, repeats: Repeats) -> Vec<Event> {
        let level = self.level_before(from).filter(|_| from <= self.known_to());
        let mut is_known = level.is_some();
        let mut out = vec![Event::Start { at: from, level }];
        let limit = to.min(self.known_to());
        let mut at = from;
        while at < limit {
            if is_known && self.is_known(at) {
                let changes = self.at_tick(at, repeats).1;
                out.extend(changes.into_iter().map(|level| Event::Change { tick: at, level }));
                at += 1;
                continue;
            }
            let start = at;
            while at < limit && !self.is_known(at) {
                at += 1;
            }
            let cause = self.cause(start, from);
            let then = if at < limit {
                self.at_tick(at, repeats)
            } else {
                (None, Vec::new())
            };
            is_known = then.0.is_some();
            out.push(Event::Gap { start, end: at, cause, then: then.0 });
            if is_known {
                out.extend(then.1.into_iter().map(|level| Event::Change { tick: at, level }));
                at += 1;
            }
        }
        out.push(if self.is_ended || to <= self.known_to() {
            Event::End(limit)
        } else {
            Event::Held(limit)
        });
        out
    }

    /// The gap that holds `at`, whole.
    fn gap_at(&self, at: i64) -> TickSpan {
        let start = (0..=at).rev().take_while(|t| !self.is_known(*t)).last().unwrap_or(at);
        let end = (at..self.known_to()).find(|t| self.is_known(*t)).unwrap_or(self.known_to());
        let start = if start <= 0 { i64::MIN } else { start };
        TickSpan::new(Tick(start), Tick(end)).expect("in order")
    }

    /// What the signal is at `at`, and its level.
    pub fn value_at(&self, at: i64) -> (At, Option<Value>) {
        if at >= self.known_to() {
            return (if self.is_ended { At::Ended } else { At::NotYet }, None);
        }
        if !self.is_known(at) {
            return (At::Gap(self.gap_at(at)), None);
        }
        let since = match self.prev_change(at + 1) {
            Edge::Change(t) => Some(t),
            _ => None,
        };
        (At::Level { since }, self.level_before(at + 1))
    }

    /// Whether the signal changed at `at`, a tick it is known at.
    fn is_change(&self, at: i64) -> bool {
        !self.at_tick(at, Repeats::Last).1.is_empty()
    }

    /// The first change or gap after `after`.
    pub fn next_change(&self, after: i64) -> Edge {
        if after < self.known_to() && !self.is_known(after) {
            return Edge::Gap(self.gap_at(after));
        }
        for t in after + 1..self.known_to() {
            if !self.is_known(t) {
                return Edge::Gap(self.gap_at(t));
            }
            if self.is_change(t) {
                return Edge::Change(Tick(t));
            }
        }
        Edge::None { looked_to: Tick(self.known_to()) }
    }

    /// The last change or gap before `before`.
    pub fn prev_change(&self, before: i64) -> Edge {
        for t in (0..before.min(self.known_to())).rev() {
            if !self.is_known(t) {
                return Edge::Gap(self.gap_at(t));
            }
            if self.is_change(t) {
                return Edge::Change(Tick(t));
            }
        }
        Edge::Gap(self.gap_at(-1))
    }

    /// The signal up to `at`, more of it to come.
    #[must_use]
    pub fn cut(&self, at: i64) -> Self {
        let slots = self.slots[..at as usize].to_vec();
        Self { slots, is_ended: false, ..self.clone() }
    }

    /// Wires `wires` of it.
    #[must_use]
    pub fn pick(&self, wires: &[usize]) -> Self {
        let mut slots: Vec<Slot> = Vec::new();
        let mut level: Option<Value> = None;
        for slot in &self.slots {
            slots.push(match slot {
                Slot::Gap { .. } => {
                    level = None;
                    slot.clone()
                }
                Slot::Known(values) => {
                    let mut kept = Vec::new();
                    for v in values {
                        let v: Value = wires.iter().map(|w| v[*w]).collect();
                        if level.as_ref() != Some(&v) {
                            level = Some(v.clone());
                            kept.push(v);
                        }
                    }
                    Slot::Known(kept)
                }
            });
        }
        let info = SignalInfo { width: Count::new(wires.len() as u32), ..self.info };
        Self { info, slots, ..self.clone() }
    }

    /// `parts` as one signal, part 0 on the lowest wires.
    ///
    /// # Panics
    ///
    /// Where the test asks for what the model does not hold.
    pub fn join(parts: &[Self]) -> Self {
        let known_to = parts.iter().map(Self::known_to).min().expect("a part");
        let slots = (0..known_to).map(|t| Self::joined_slot(parts, t)).collect();
        let info = SignalInfo {
            width: Count::new(parts.iter().map(|p| p.info.width.get()).sum()),
            alphabet: parts.iter().map(|p| p.info.alphabet).max().expect("a part"),
            clock: parts[0].info.clock,
            early: parts.iter().map(|p| p.info.early).max().expect("a part"),
        };
        let is_ended = parts.iter().any(|p| p.is_ended && p.known_to() == known_to);
        let is_any_cause = parts.iter().any(|p| p.is_any_cause);
        Self {
            before: parts[0].before,
            is_any_cause,
            ..Self::of_slots(info, slots, is_ended)
        }
    }

    fn joined_slot(parts: &[Self], t: i64) -> Slot {
        for (part, p) in parts.iter().enumerate() {
            if let Slot::Gap { cause, .. } = p.slots[t as usize] {
                return Slot::Gap { cause, part };
            }
        }
        // each part's level before its changes at the tick, and those changes
        let of_part = parts.iter().map(|p| {
            let (stated, changes) = p.at_tick(t, Repeats::All);
            (stated.clone().or_else(|| p.level_before(t)).expect("known"), changes)
        });
        let of_part: Vec<(Value, Vec<Value>)> = of_part.collect();
        let is_stated = parts.iter().any(|p| !p.is_known(t - 1));
        let rounds = of_part.iter().map(|(_, c)| c.len()).max().unwrap_or(0);
        let at_round = |round: usize| -> Value {
            let of = |(first, changes): &(Value, Vec<Value>)| match round.min(changes.len()) {
                0 => first.clone(),
                n => changes[n - 1].clone(),
            };
            of_part.iter().flat_map(of).collect()
        };
        Slot::Known((usize::from(!is_stated)..=rounds).map(at_round).collect())
    }
}
