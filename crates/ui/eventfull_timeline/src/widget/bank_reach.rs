//! Where the banks of digital signals have data (TL-394), for the stretches a view folds and for Fit all: a bank counts as
//! any track does ([super::quiet]).
//!
//! Each bank is opened once for it, a few a frame. Until all are, the widget takes it that data may lie anywhere.

use eventfull_core::{RunId, TrackId};
use eventfull_store::{BankFacts, Store, Tracks};
use eventfull_time::ClockKey;

use crate::lane::reads::Reach;
use crate::signals::{NotOpen, SignalRuns, SignalSource};

/// Most banks opened for it in a frame.
const OPENED_MAX: usize = 4;

/// What is known of where a bank has data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BankReach {
    /// Not read yet, or it does not read.
    NotKnown,
    /// Its writer said of no tick yet that it is known.
    Nothing,
    /// From its first known tick on, ticks of its clock.
    At(Reach),
}

/// A bank in a run, and where it has data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BankData {
    track: TrackId,
    /// The run.
    pub(super) run: RunId,
    live: bool,
    /// The clock its changes count, by the name lanes know it by.
    pub(super) clock: ClockKey,
    /// Where it has data.
    pub(super) reach: BankReach,
}

/// Every bank `tracks` shows, with where each has data.
#[derive(Debug, Default)]
pub(super) struct BanksData(Vec<BankData>);

impl BanksData {
    /// Takes the banks of `tracks`, and looks at some of those not known yet; true where the next frame has more to look at.
    pub(super) fn follow(&mut self, store: &Store, tracks: &Tracks, signals: &SignalRuns) -> bool {
        let is_of = |b: &BankData, f: &BankFacts| (b.track, b.run, b.live, b.clock) == (f.id, f.run, f.live, f.clock);
        let banks = tracks.banks();
        if self.0.len() != banks.len() || !self.0.iter().zip(banks).all(|(b, f)| is_of(b, f)) {
            let before = std::mem::take(&mut self.0);
            let new = |f: &BankFacts| BankData {
                track: f.id,
                run: f.run,
                live: f.live,
                clock: f.clock,
                reach: BankReach::NotKnown,
            };
            self.0 = banks
                .iter()
                .map(|f| before.iter().find(|b| is_of(b, f)).copied().unwrap_or_else(|| new(f)))
                .collect();
        }
        let (mut opened, mut has_more) = (0, false);
        for bank in self.0.iter_mut().filter(|b| !matches!(b.reach, BankReach::At(_))) {
            if opened == OPENED_MAX {
                has_more = true;
                break;
            }
            let source = SignalSource::Bank { track: bank.track, run: Some(bank.run), signal: 0 };
            match signals.reach((store, tracks), &source, bank.live) {
                Ok(reach) => {
                    opened += usize::from(reach.is_some());
                    bank.reach = reach.map_or(BankReach::Nothing, BankReach::At);
                }
                // asked for again once its bytes came or the run changed
                Err(NotOpen::Away | NotOpen::NoTrack | NotOpen::Failed(_)) => {}
            }
        }
        has_more
    }

    /// The banks.
    pub(super) fn all(&self) -> &[BankData] {
        &self.0
    }
}
