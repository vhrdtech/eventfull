//! The runs that signal lanes read, each opened once for all of them: [SignalRuns].

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_signal::{At, LevelsBuf, SignalRead, joined_mapped};
use eventfull_signal_store::{BankSignals, OpenError, RunSignals};
use eventfull_store::{BankFacts, Came, Change, LaneTrack, Store, Subscription, Tracks};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::Index;

use crate::lane::reads::Reach;

use super::SignalSource;

/// Why a signal is not there to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotOpen {
    /// No run shown has its track yet.
    NoTrack,
    /// Its run is still on its way from another place.
    Away,
    /// It does not open, for this reason.
    Failed(String),
}

impl fmt::Display for NotOpen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTrack => f.write_str("no run shown has this signal"),
            Self::Away => f.write_str("on its way from another PC"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// Which state of its run a signal was opened in: another one says that it may have gone on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OpenMark {
    run: RunId,
    /// Counts the times the run was opened
    opened: u64,
    /// Counts the changes of what was dropped from the track
    dropped: u64,
    /// The version of the catalogue, whose maps between clocks it was opened with
    clocks: u64,
    onto: ClockKey,
}

impl OpenMark {
    /// Whether what was read of the signal under `before` may still be shown: the same run's, nothing of it dropped.
    pub(crate) fn keeps(self, before: Self) -> bool {
        Self { opened: before.opened, ..self } == before
    }
}

/// What a run dropped of a track, and how often that changed.
#[derive(Debug, Default)]
struct Dropped {
    spans: Vec<TickSpan>,
    times: u64,
    /// The opening of the run it was asked at
    at: u64,
}

/// A run open for its signals.
#[derive(Debug, Default)]
struct OpenRun {
    signals: Option<RunSignals>,
    failed: Option<NotOpen>,
    /// Counts the times it was opened
    opened: u64,
    /// It changed since it was opened
    is_old: bool,
    banks: BTreeMap<TrackId, BankSignals>,
    /// The tracks read of it
    dropped: BTreeMap<TrackId, Dropped>,
}

/// The runs that signal lanes read.
///
/// A run is opened by the first lane that asks, and opened again when a track that one of them reads changes.
pub struct SignalRuns {
    sub: Subscription,
    runs: RefCell<BTreeMap<RunId, OpenRun>>,
    /// The store's count of bytes that came, as of the last look
    came: Came,
}

impl fmt::Debug for SignalRuns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignalRuns").field("runs", &self.runs).finish_non_exhaustive()
    }
}

impl SignalRuns {
    /// Of `store`, none open.
    pub(crate) fn new(store: &Store) -> Self {
        Self {
            sub: store.subscribe(),
            runs: RefCell::default(),
            came: store.came(),
        }
    }

    /// Takes what changed in `store` since the last frame: lanes get the signals of a run that changed anew.
    pub(crate) fn follow(&mut self, store: &Store) {
        let runs = self.runs.get_mut();
        let came = store.came();
        if self.came != came {
            self.came = came;
            for run in runs.values_mut().filter(|r| r.failed == Some(NotOpen::Away)) {
                run.is_old = true;
            }
        }
        for change in self.sub.take() {
            match change {
                Change::Run { run, .. } => {
                    if let Some(r) = runs.get_mut(&run) {
                        r.is_old = true;
                    }
                }
                Change::Track { run, track, .. } => {
                    if let Some(r) = runs.get_mut(&run).filter(|r| r.dropped.contains_key(&track)) {
                        r.is_old = true;
                    }
                }
                // what a project keeps of a track read may have changed, or why its run did not open
                Change::Project { tracks, .. } => {
                    for r in runs.values_mut() {
                        r.is_old |= r.failed.is_some() || r.dropped.keys().any(|t| tracks.has(*t));
                    }
                }
                Change::Covered { .. } => {}
            }
        }
    }

    /// The state the signal `source` names would be opened in now, on clock `onto`; its run is opened where it is not.
    pub(crate) fn mark(&self, (store, tracks): (&Store, &Tracks), source: &SignalSource, onto: ClockKey) -> Option<OpenMark> {
        let (run, _) = run_of(tracks, source)?;
        let mut runs = self.runs.borrow_mut();
        let open = runs.entry(run).or_default();
        open.renew(store, run);
        let dropped = open.drops(store, (run, source.track()));
        Some(OpenMark {
            run,
            opened: open.opened,
            dropped,
            clocks: tracks.version(),
            onto,
        })
    }

    /// The signal `source` names, on clock `onto`.
    pub(crate) fn open(
        &self,
        (store, tracks): (&Store, &Tracks),
        source: &SignalSource,
        onto: ClockKey,
    ) -> Result<Arc<dyn SignalRead>, NotOpen> {
        let (run, clock) = run_of(tracks, source).ok_or(NotOpen::NoTrack)?;
        let mut runs = self.runs.borrow_mut();
        let open = runs.entry(run).or_default();
        open.renew(store, run);
        open.drops(store, (run, source.track()));
        let signal = open.signal(store, source)?;
        let raw = signal.info().clock;
        if raw == onto {
            return Ok(signal);
        }
        let failed = |why: &dyn fmt::Display| NotOpen::Failed(why.to_string());
        let route = tracks.clock_graph().route_for(run, clock, onto).map_err(|e| failed(&e))?;
        joined_mapped(&[(signal, route.map.between(raw, onto))], onto).map_err(|e| failed(&e))
    }

    /// The first tick the signal `source` names is known at, on its own clock.
    pub(crate) fn start(&self, from: (&Store, &Tracks), source: &SignalSource) -> Option<Tick> {
        let (_, clock) = run_of(from.1, source)?;
        let signal = self.open(from, source, clock).ok()?;
        match signal.value_at(Tick(i64::MIN), &mut LevelsBuf::default()).ok()? {
            At::Gap(before) => Some(Tick(before.end().0.saturating_add(1))),
            _ => None,
        }
    }

    /// How far the signal `source` names is known, on its own clock: from its first known tick, and up to the one behind
    /// its last unless its run `is_live`. None where nothing is known of it yet.
    pub(crate) fn reach(&self, from: (&Store, &Tracks), source: &SignalSource, is_live: bool) -> Result<Option<Reach>, NotOpen> {
        let (_, clock) = run_of(from.1, source).ok_or(NotOpen::NoTrack)?;
        let signal = self.open(from, source, clock)?;
        let to = signal.known_to();
        let at = signal.value_at(Tick(i64::MIN), &mut LevelsBuf::default());
        let first = match at.map_err(|e| NotOpen::Failed(e.to_string()))? {
            At::Gap(before) => before.end(),
            At::Level { .. } => Tick(i64::MIN),
            At::NotYet | At::Ended => return Ok(None),
        };
        let reach = Reach { from: Some(first), to: (!is_live).then_some(to), live: is_live };
        Ok((first < to).then_some(reach))
    }

    /// Lets go of every run that `tracks` no longer shows.
    pub(crate) fn keep_shown(&mut self, tracks: &Tracks) {
        let shown = |run: RunId| tracks.banks().iter().any(|b| b.run == run) || tracks.facts().any(|f| f.run == run);
        self.runs.get_mut().retain(|run, _| shown(*run));
    }
}

/// The run that `source` is read from and the clock it counts, by the name lanes know it by.
fn run_of(tracks: &Tracks, source: &SignalSource) -> Option<(RunId, ClockKey)> {
    match *source {
        SignalSource::Bank { track, run, .. } => {
            let is_it = |b: &&BankFacts| b.id == track && run.map_or(b.is_newest, |r| r == b.run);
            tracks.banks().iter().find(is_it).map(|b| (b.run, b.clock))
        }
        SignalSource::Series { track, run, .. } => {
            let facts = tracks.get(LaneTrack::of(track))?;
            Some((run.unwrap_or(facts.run), facts.clock))
        }
    }
}

impl OpenRun {
    /// Opens the run where it is not open, or takes what it holds now where it changed.
    fn renew(&mut self, store: &Store, run: RunId) {
        let is_tried = self.signals.is_some() || self.failed.is_some();
        if is_tried && !self.is_old {
            return;
        }
        self.banks.clear();
        self.is_old = false;
        let opened = match &mut self.signals {
            Some(signals) => signals.refresh(store),
            None => RunSignals::open(store, run).map(|s| self.signals = Some(s)),
        };
        self.failed = match opened {
            Ok(()) => None,
            Err(e) if e.is_away() => Some(NotOpen::Away),
            Err(e) => Some(NotOpen::Failed(e.to_string())),
        };
        self.opened += 1;
    }

    /// How often what was dropped of `track` changed.
    fn drops(&mut self, store: &Store, (run, track): (RunId, TrackId)) -> u64 {
        let known = self.dropped.entry(track).or_default();
        if known.at != self.opened {
            known.at = self.opened;
            let evicted = store.evicted(run, track).into_iter().map(|e| e.span);
            let spans: Vec<TickSpan> = evicted.chain(store.dropped_by_rules(run, track).into_iter().map(|h| h.span)).collect();
            if known.spans != spans {
                known.spans = spans;
                known.times += 1;
            }
        }
        known.times
    }

    fn signal(&mut self, store: &Store, source: &SignalSource) -> Result<Arc<dyn SignalRead>, NotOpen> {
        let (Some(signals), None) = (&self.signals, &self.failed) else {
            return Err(self.failed.clone().unwrap_or(NotOpen::Away));
        };
        let failed = |e: OpenError| match &e {
            OpenError::Store(s) if s.is_away() => NotOpen::Away,
            _ => NotOpen::Failed(e.to_string()),
        };
        match source {
            SignalSource::Bank { track, signal, .. } => {
                let bank = match self.banks.get(track) {
                    Some(bank) => bank,
                    None => self.banks.entry(*track).or_insert(signals.bank(store, *track).map_err(failed)?),
                };
                Ok(Arc::new(bank.signal(Index::new(*signal)).map_err(failed)?))
            }
            SignalSource::Series { track, wires, .. } => {
                let series = signals.series(store, *track).map_err(failed)?;
                if wires.is_empty() {
                    return Ok(Arc::new(series));
                }
                let wires: Vec<_> = wires.iter().map(|w| Index::new(*w)).collect();
                series.picked(&wires).ok_or_else(|| NotOpen::Failed("the series has no such channels".to_owned()))
            }
        }
    }
}
