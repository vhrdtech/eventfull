//! What a bank of digital signals did, the same however its feed was cut.

use std::collections::BTreeMap;

use eventfull_feed::{LevelsBatch, cause_of_gap};
use eventfull_feed_api::GapCause as FeedCause;
use eventfull_signal::{GapCause, Levels, LevelsBuf};
use eventfull_time::Tick;
use ww_tape::levels::LevelBuf;

/// The level of a signal from a tick on, or why it is not known from there on.
pub type Step = (Tick, Result<LevelsBuf, GapCause>);

/// What came of a bank of digital signals.
#[derive(Debug, Clone, Default)]
pub struct RecordedBank {
    /// What each signal did, by its number in the bank. One that never was known is not among them.
    pub signals: BTreeMap<u32, Vec<Step>>,
    /// The stretches of time it came for, each from its first tick up to before its last one.
    pub known: Vec<(Tick, Tick)>,
    /// No gap came after the last stretch
    holds: bool,
}

impl RecordedBank {
    /// Takes `batch`. False where it does not follow what came before.
    pub(crate) fn push(&mut self, batch: &LevelsBatch) -> bool {
        let follows = match self.known.last_mut() {
            Some((_, to)) if self.holds && *to != batch.from => return false,
            Some((_, to)) if *to == batch.from => {
                *to = batch.to;
                self.holds
            }
            _ => {
                self.known.push((batch.from, batch.to));
                false
            }
        };
        self.holds = true;
        let mut room = LevelBuf::default();
        for signal in (0_u32..).take(batch.start.shape().signals().len()) {
            let level = batch.start.level(signal, &mut room);
            if level == self.level(signal) {
                continue;
            }
            // only behind a gap may the levels be others than those before it
            let Some(level) = level.filter(|_| !follows) else { return false };
            self.step(signal, batch.from, Ok(level));
        }
        for run in &batch.runs {
            for (i, tick) in run.changes.ticks().iter().enumerate() {
                let Some(level) = run.changes.level(i) else { return false };
                // a block may say again what its start says
                if self.level(run.signal) != Some(level) {
                    self.step(run.signal, Tick(*tick), Ok(level));
                }
            }
            if let Some((at, cause)) = run.gap.filter(|_| self.level(run.signal).is_some()) {
                self.step(run.signal, at, Err(cause));
            }
        }
        true
    }

    /// Nothing is known from where it came up to.
    pub(crate) fn lose(&mut self, cause: FeedCause) {
        self.holds = false;
        let Some((_, to)) = self.known.last().copied() else { return };
        for steps in self.signals.values_mut() {
            if steps.last().is_some_and(|(_, level)| level.is_ok()) {
                steps.push((to, Err(cause_of_gap(cause))));
            }
        }
    }

    /// Its signals stay as they are up to `until`.
    pub(crate) fn hold(&mut self, until: Tick) {
        if let Some((_, to)) = self.known.last_mut().filter(|_| self.holds) {
            *to = until.max(*to);
        }
    }

    /// The level of `signal` after all that came.
    fn level(&self, signal: u32) -> Option<Levels<'_>> {
        let (_, level) = self.signals.get(&signal)?.last()?;
        level.as_ref().ok().map(LevelsBuf::levels)
    }

    fn step(&mut self, signal: u32, at: Tick, level: Result<Levels<'_>, GapCause>) {
        let level = level.map(|level| {
            let mut held = LevelsBuf::default();
            held.set(level);
            held
        });
        self.signals.entry(signal).or_default().push((at, level));
    }

    /// Whether both did the same.
    ///
    /// # Errors
    ///
    /// The first difference, in words.
    pub(crate) fn same(&self, other: &Self) -> Result<(), String> {
        if self.known != other.known {
            return Err(format!("its signals came for {:?} and {:?}", self.known, other.known));
        }
        if !self.signals.keys().eq(other.signals.keys()) {
            return Err("other signals are known".to_owned());
        }
        for (signal, steps) in &self.signals {
            let others = &other.signals[signal];
            if let Some((a, b)) = steps.iter().zip(others).find(|(a, b)| a != b) {
                return Err(format!("signal {signal} is otherwise: {a:?} and {b:?}"));
            }
            if steps.len() != others.len() {
                return Err(format!("signal {signal} changes {} and {} times", steps.len(), others.len()));
            }
        }
        Ok(())
    }
}
