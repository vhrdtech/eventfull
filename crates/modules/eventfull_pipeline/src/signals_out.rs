//! A bank of digital signals that a pipeline puts out.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_feed::{BankLevels, LevelsBatch, LevelsRun, TrackForm, TrackShape};
use eventfull_feed_api::GapCause as FeedCause;
use eventfull_signal::{Alphabet, GapCause, Levels, LevelsBuf};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::levels::{Alphabet as TapeAlphabet, BankShape, LevelBuf};
use ww_tape::{DescribeOwned, ItemNum, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::{Result, failed};

/// A bank that comes out: what was put and is not complete yet.
#[derive(Debug)]
pub(crate) struct BankOut {
    track: TrackNum,
    /// The levels at the end of what was taken
    levels: BankLevels,
    at: At,
    /// What was put after that, by signal
    runs: BTreeMap<u32, Vec<LevelsRun>>,
    /// What each signal is after them, where that is another than in `levels`
    now: BTreeMap<u32, Option<LevelsBuf>>,
    /// The ticks of the last thing put, and of the first one not taken
    last: Option<Tick>,
    first: Option<Tick>,
}

/// How far what was taken of a bank goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// No signal is known: it goes on with the first change
    Unknown,
    /// Everything up to there was taken
    Told(Tick),
    /// The levels are those there, and nobody was told them
    Untold(Tick),
}

/// What comes of a bank next.
#[derive(Debug)]
pub(crate) enum BankPiece {
    Levels(LevelsBatch),
    /// Nothing is known from here to the next levels
    Gap(FeedCause),
}

impl BankOut {
    /// The bank of `shape` that comes out as `track`.
    pub fn new(track: TrackNum, shape: Arc<BankShape>) -> Self {
        Self {
            track,
            levels: BankLevels::unknown(shape),
            at: At::Unknown,
            runs: BTreeMap::new(),
            now: BTreeMap::new(),
            last: None,
            first: None,
        }
    }

    /// The last tick at which something was put, of `signal` or of any.
    pub fn last(&self, signal: Option<u32>) -> Option<Tick> {
        let Some(signal) = signal else { return self.last };
        let run = self.runs.get(&signal)?.last()?;
        run.gap.map(|(at, _)| at).or_else(|| run.changes.ticks().last().copied().map(Tick))
    }

    /// The level of `signal` after all that was put.
    fn level<'a>(&'a self, signal: u32, room: &'a mut LevelBuf) -> Option<Levels<'a>> {
        match self.now.get(&signal) {
            Some(now) => now.as_ref().map(LevelsBuf::levels),
            None => self.levels.level(signal, room),
        }
    }

    /// `signal` is `level` from `at` on. Whether that is new.
    pub fn change(&mut self, signal: u32, at: Tick, level: Levels<'_>) -> Result<bool> {
        let of = self.levels.shape().signal(signal).ok_or_else(|| no_signal(signal))?;
        let alphabet = match of.alphabet {
            TapeAlphabet::Two => Alphabet::Two,
            TapeAlphabet::Four => Alphabet::Four,
            TapeAlphabet::Nine => Alphabet::Nine,
        };
        if !level.are_valid(of.width.get().into(), alphabet) {
            return Err(failed(format!("The module is faulty: these are no levels of signal {signal}.")));
        }
        if self.level(signal, &mut LevelBuf::default()) == Some(level) {
            return Ok(false);
        }
        let runs = self.runs.entry(signal).or_default();
        if runs.last().is_none_or(|run| run.gap.is_some()) {
            runs.push(LevelsRun::new(signal, of.width.words()));
        }
        if let Some(run) = runs.last_mut() {
            run.changes.push(at.0, level);
        }
        let mut now = LevelsBuf::default();
        now.set(level);
        self.now.insert(signal, Some(now));
        self.put(at);
        Ok(true)
    }

    /// `signal` is not known from `at` on. Whether that is new.
    pub fn lose(&mut self, signal: u32, at: Tick, cause: GapCause) -> Result<bool> {
        let of = self.levels.shape().signal(signal).ok_or_else(|| no_signal(signal))?;
        if self.level(signal, &mut LevelBuf::default()).is_none() {
            return Ok(false);
        }
        let runs = self.runs.entry(signal).or_default();
        if runs.is_empty() {
            runs.push(LevelsRun::new(signal, of.width.words()));
        }
        if let Some(run) = runs.last_mut() {
            run.gap = Some((at, cause));
        }
        self.now.insert(signal, None);
        self.put(at);
        Ok(true)
    }

    fn put(&mut self, at: Tick) {
        self.last = self.last.max(Some(at));
        self.first = Some(self.first.map_or(at, |first| first.min(at)));
    }

    /// Takes what it does before `until`, where nothing earlier follows. None where nothing is to be told but the time.
    pub fn take(&mut self, until: Tick) -> Option<LevelsBatch> {
        let from = match self.at {
            At::Unknown => self.first?,
            At::Told(at) | At::Untold(at) => at,
        };
        if until <= from {
            return None;
        }
        let is_quiet = self.first.is_none_or(|first| first >= until);
        let is_told = matches!(self.at, At::Told(_));
        self.at = At::Told(until);
        if is_quiet && is_told {
            return None;
        }
        let to = self.last.and_then(|last| last.0.checked_add(1)).map_or(until, |end| until.max(Tick(end)));
        let all = LevelsBatch {
            track: self.track,
            first_item: ItemNum::ZERO,
            from,
            to,
            start: self.levels.clone(),
            runs: std::mem::take(&mut self.runs).into_values().flatten().collect(),
        };
        if until == to {
            self.levels = all.levels_at_end();
            self.now.clear();
            self.first = None;
            return Some(all);
        }
        let (taken, rest) = all.split(until);
        let begins = |run: &LevelsRun| run.changes.ticks().first().copied().map(Tick).or(run.gap.map(|(at, _)| at));
        self.first = rest.runs.iter().filter_map(begins).min();
        self.levels = rest.start;
        for run in rest.runs {
            self.runs.entry(run.signal).or_default().push(run);
        }
        let still = &self.runs;
        self.now.retain(|signal, _| still.contains_key(signal));
        Some(taken)
    }

    /// Takes all of it, known up to `until` at least.
    pub fn take_all(&mut self, until: Option<Tick>) -> Option<LevelsBatch> {
        let end = self.first.and(self.last).and_then(|last| last.0.checked_add(1)).map(Tick);
        self.take(until.max(end)?)
    }

    /// Nothing is known from `until` on, or from the last thing that was put: what comes of it. Nothing of a bank of which
    /// nothing is known.
    pub fn stop(&mut self, until: Option<Tick>, cause: FeedCause) -> [Option<BankPiece>; 2] {
        let taken = self.take_all(until).map(BankPiece::Levels);
        let was_known = matches!(self.at, At::Told(_));
        self.at = At::Unknown;
        self.levels = BankLevels::unknown(Arc::clone(self.levels.shape()));
        [taken, was_known.then_some(BankPiece::Gap(cause))]
    }

    /// The output is off: what was put up to `until` is not told, and its levels are kept. Whether the bank was known before.
    pub fn pass(&mut self, until: Tick) -> bool {
        let was_told = matches!(self.at, At::Told(_));
        self.take(until);
        if let At::Told(at) = self.at {
            self.at = At::Untold(at);
        }
        was_told
    }
}

/// The signals of the bank `def`; None for a track of another kind.
///
/// # Errors
///
/// They make no bank.
pub(crate) fn shape_of(def: &TrackDefOwned) -> Result<Option<Arc<BankShape>>> {
    if !matches!(def.kind, TrackKindOwned::Levels(_)) {
        return Ok(None);
    }
    let record = DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(|e| failed(format!("{e:?}")))?;
    match TrackForm::read(&record).map_err(failed)?.shape {
        TrackShape::Levels(shape) => Ok(Some(shape)),
        _ => Ok(None),
    }
}

fn no_signal(signal: u32) -> crate::Error {
    failed(format!("The module is faulty: it puts signal {signal}, which its bank does not have."))
}
