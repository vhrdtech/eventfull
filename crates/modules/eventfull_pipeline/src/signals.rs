//! The signals of a bank as a pipeline gets them.

use std::collections::BTreeMap;

use eventfull_feed::{BankLevels, LevelsBatch, cause_of_gap};
use eventfull_signal::{Alphabet, GapCause, MemorySignal, SignalInfo};
use eventfull_time::{ClockKey, Tick, TickSpan, Ticks};
use exact_units::Count;
use ww_tape::levels::{Alphabet as TapeAlphabet, LevelBuf};
use ww_tape::{ItemNum, TrackNum};

use crate::{Result, Track, failed};

/// The most changes of one part of a bank, over all its signals. Changes at one tick are never taken apart.
pub const CHANGES_MAX: usize = 1 << 16;

/// What the signals of a bank do over a stretch of time.
///
/// The parts of a bank follow each other without a break: each begins where the one before ended. Where something is missing
/// the signals are not known, and the part after it covers that time too, with a gap. So a signal read over the span of each
/// part gives the steps that one read over the whole bank gives.
#[derive(Debug, Clone, Copy)]
pub struct Signals<'a> {
    input: &'a BankInput,
    batch: &'a LevelsBatch,
}

/// A bank that goes in, as it goes on.
#[derive(Debug)]
pub(crate) struct BankInput {
    /// The signals picked, which ascend; None for all
    wanted: Option<Vec<u32>>,
    clock: ClockKey,
    early: Ticks,
    /// Up to where it came, and the levels there; None before anything did
    before: Option<(Tick, BankLevels)>,
    /// Why signals are not known there, of those that are not
    causes: BTreeMap<u32, GapCause>,
    /// What was told to be missing since
    gap: Option<GapCause>,
}

impl BankInput {
    /// The bank `track` with the signals `wanted`. None for a track of another kind.
    pub(crate) fn of(track: &Track<'_>, wanted: Option<Vec<u32>>) -> Option<Self> {
        let bank = track.bank().ok()?;
        Some(Self {
            wanted,
            clock: ClockKey(track.offered().clock.key.get()),
            early: Ticks(i64::try_from(bank.early).unwrap_or(i64::MAX)),
            before: None,
            causes: BTreeMap::new(),
            gap: None,
        })
    }

    /// Checks that `batch` can come next.
    pub(crate) fn check(&self, batch: &LevelsBatch) -> Result<()> {
        if batch.from < batch.to && self.before.as_ref().is_none_or(|(known_to, _)| *known_to <= batch.from) {
            return Ok(());
        }
        Err(crate::Error::BadCall {
            reason: "The app sends digital signals that go back in time.".to_owned(),
        })
    }

    /// The signals in `batch`, which was checked.
    pub(crate) fn part<'a>(&'a self, batch: &'a LevelsBatch) -> Signals<'a> {
        Signals { input: self, batch }
    }

    /// `batch` was worked off.
    pub(crate) fn went(&mut self, batch: &LevelsBatch) {
        if let Some(cause) = self.missing(batch) {
            let (signals, mut room) = (batch.start.shape().signals().len(), LevelBuf::default());
            for signal in (0..).take(signals) {
                if batch.start.level(signal, &mut room).is_none() {
                    self.causes.entry(signal).or_insert(cause);
                } else {
                    self.causes.remove(&signal);
                }
            }
        }
        for run in &batch.runs {
            match run.gap {
                Some((_, cause)) => self.causes.insert(run.signal, cause),
                None => self.causes.remove(&run.signal),
            };
        }
        self.before = Some((batch.to, batch.levels_at_end()));
        self.gap = None;
    }

    /// Something is missing here.
    pub(crate) fn lost(&mut self, cause: eventfull_feed_api::GapCause) {
        self.gap.get_or_insert(cause_of_gap(cause));
    }

    /// Another run begins: nothing before counts.
    pub(crate) fn restart(&mut self) {
        (self.before, self.gap) = (None, None);
        self.causes.clear();
    }

    /// That the levels hold up to `until`, where they were known and that is news.
    pub(crate) fn quiet(&self, track: TrackNum, first_item: ItemNum, until: Tick) -> Option<LevelsBatch> {
        let (from, start) = self.before.clone().filter(|(from, _)| self.gap.is_none() && *from < until)?;
        Some(LevelsBatch { track, first_item, from, to: until, start, runs: Vec::new() })
    }

    /// Why nothing is known between what came before and `batch`; None where they meet.
    fn missing(&self, batch: &LevelsBatch) -> Option<GapCause> {
        let (known_to, _) = self.before.as_ref()?;
        (*known_to < batch.from).then(|| self.gap.unwrap_or(GapCause::Lost))
    }

    fn is_picked(&self, signal: u32) -> bool {
        self.wanted.as_ref().is_none_or(|wanted| wanted.binary_search(&signal).is_ok())
    }
}

impl Signals<'_> {
    /// The track, where an input takes several.
    pub fn track(&self) -> TrackNum {
        self.batch.track
    }

    /// The ticks it tells of: from where the part before ended up to where every change is in. A first part begins where the
    /// bank does, or where the job goes on.
    #[expect(clippy::missing_panics_doc, reason = "BankInput::check refuses a batch that goes back")]
    pub fn span(&self) -> TickSpan {
        let from = self.input.before.as_ref().map_or(self.batch.from, |(known_to, _)| *known_to);
        TickSpan::new(from, self.batch.to).expect("the batch does not go back, which was checked")
    }

    /// The signals that come, by their numbers in the bank: those picked, else all.
    pub fn signals(&self) -> impl Iterator<Item = u32> {
        let count = self.batch.start.shape().signals().len();
        (0..).take(count).filter(|signal| self.input.is_picked(*signal))
    }

    /// Those of them that change in this part or cease to be known. Of the others nothing is new but the time, unless
    /// something was missing before the part.
    pub fn changed(&self) -> impl Iterator<Item = u32> {
        let mut last = None;
        let signals = self.batch.runs.iter().map(|run| run.signal);
        // those of one signal are together
        signals.filter(move |signal| last.replace(*signal) != Some(*signal) && self.input.is_picked(*signal))
    }

    /// The signal `signal`, to read over [span](Self::span). It knows nothing of the time before, but for the level that the
    /// signal had there.
    ///
    /// # Errors
    ///
    /// The bank has no such signal, or [Planning::only](crate::Planning::only) left it out.
    pub fn read(&self, signal: u32) -> Result<MemorySignal> {
        let of = self.batch.start.shape().signal(signal).filter(|_| self.input.is_picked(signal));
        let of = of.ok_or_else(|| failed(format!("The module is faulty: it reads signal {signal}, which does not come.")))?;
        let info = SignalInfo {
            width: Count::new(of.width.get().into()),
            alphabet: match of.alphabet {
                TapeAlphabet::Two => Alphabet::Two,
                TapeAlphabet::Four => Alphabet::Four,
                TapeAlphabet::Nine => Alphabet::Nine,
            },
            clock: self.input.clock,
            early: self.input.early,
        };
        let mut told = self.begun(signal, info)?;
        let mut runs = self.batch.runs.iter().filter(|run| run.signal == signal).peekable();
        while let Some(run) = runs.next() {
            for (tick, level) in run.changes.changes().iter() {
                told.change(Tick(tick), level)?;
            }
            let Some((at, cause)) = run.gap else { continue };
            let again = runs.peek().and_then(|next| next.changes.ticks().first());
            // a gap without a tick is none
            if again != Some(&at.0) {
                told.lose(at, cause)?;
            }
        }
        told.signal.hold_to(self.batch.to).map_err(failed)?;
        Ok(told.signal)
    }

    /// `signal` up to the first tick of the batch, before any change there.
    fn begun(&self, signal: u32, info: SignalInfo) -> Result<Told> {
        let (mut room, mut room_before) = (LevelBuf::default(), LevelBuf::default());
        let level = self.batch.start.level(signal, &mut room);
        let Some((known_to, levels)) = &self.input.before else {
            let mut told = Told {
                signal: MemorySignal::new(info).map_err(failed)?,
                is_known: false,
            };
            return match level {
                Some(level) => told.change(self.batch.from, level).map(|()| told),
                None => Ok(told),
            };
        };
        let missing = self.input.missing(self.batch);
        let before = levels.level(signal, &mut room_before).zip(known_to.0.checked_sub(1));
        let cause = self.input.causes.get(&signal).copied().or(missing).unwrap_or(GapCause::NotStarted);
        let mut told = Told {
            signal: MemorySignal::lost(info, cause).map_err(failed)?,
            is_known: false,
        };
        if let Some((before, at)) = before {
            told.change(Tick(at), before)?;
            if let Some(cause) = missing.or_else(|| level.is_none().then_some(GapCause::Lost)) {
                told.lose(*known_to, cause)?;
            }
        }
        if let Some(level) = level {
            told.change(self.batch.from, level)?;
        }
        Ok(told)
    }
}

/// A signal as it is told.
struct Told {
    signal: MemorySignal,
    is_known: bool,
}

impl Told {
    /// It is `level` from `at` on, known before or not.
    fn change(&mut self, at: Tick, level: eventfull_signal::Levels<'_>) -> Result<()> {
        let told = if self.is_known {
            self.signal.change(at, level)
        } else {
            self.signal.start(at, level)
        };
        self.is_known = true;
        told.map_err(failed)
    }

    fn lose(&mut self, at: Tick, cause: GapCause) -> Result<()> {
        self.is_known = false;
        self.signal.lose(at, cause).map_err(failed)
    }
}
