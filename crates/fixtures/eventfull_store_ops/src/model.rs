//! The naive model: each run's tracks as plain lists of the items pushed, and which operations apply.

use crate::ops::{Op, PAYLOAD_BYTES_MAX, RUNS_MAX, TRACKS_MAX};

/// One item as pushed: start, end, flags, payload.
pub type Item = (i64, i64, u32, Vec<u8>);

/// One run as the model holds it.
#[derive(Debug, Clone, Default)]
pub struct RunModel {
    /// Being written: begun or reopened, not closed since.
    pub live: bool,
    /// Reopened at least once: late items of an earlier session are in a backfill run the live snapshot may not name.
    pub reopened: bool,
    /// Its bytes are removed: nothing applies to it, and no read gives it.
    pub gone: bool,
    /// Each track: spans or instants, and its items in push order.
    pub tracks: Vec<(bool, Vec<Item>)>,
}

/// Every run and its items, in order of begin.
#[derive(Debug, Clone, Default)]
pub struct Model {
    pub runs: Vec<RunModel>,
}

/// An operation with its run and track resolved to places, as it applies; None for one that doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    Begin,
    Track {
        run: usize,
        spans: bool,
    },
    Push {
        run: usize,
        track: usize,
        item: Item,
    },
    Seal {
        run: usize,
    },
    Close {
        run: usize,
    },
    Reopen {
        run: usize,
    },
    Cut,
    Snapshot,
    Read,
    Spill,
    /// The closed run `run` withheld, `also` hidden, and those named removed: `run`, and `also` when `both`
    CompactRuns {
        run: usize,
        also: Option<usize>,
        both: bool,
    },
    /// The same asked while a run is written: refused, with nothing changed
    CompactRunsRefused {
        run: usize,
    },
}

impl Model {
    /// Apply `op` to the model: what it does, resolved; None when it doesn't apply.
    pub fn apply(&mut self, op: &Op) -> Option<Applied> {
        let run_at = |runs: &[RunModel], run: u8| (!runs.is_empty()).then(|| usize::from(run) % runs.len());
        let applied = match op {
            Op::Begin if self.runs.len() < RUNS_MAX => {
                self.runs.push(RunModel { live: true, ..RunModel::default() });
                Applied::Begin
            }
            Op::Begin => return None,
            Op::Track { run, spans } => {
                let run = run_at(&self.runs, *run)?;
                let r = self.runs.get_mut(run)?;
                if !r.live || r.tracks.len() >= TRACKS_MAX {
                    return None;
                }
                r.tracks.push((*spans, Vec::new()));
                Applied::Track { run, spans: *spans }
            }
            Op::Push { run, track, start, len, flags, payload } => {
                let run = run_at(&self.runs, *run)?;
                let r = self.runs.get_mut(run)?;
                if !r.live || r.tracks.is_empty() {
                    return None;
                }
                let track = usize::from(*track) % r.tracks.len();
                let (spans, items) = r.tracks.get_mut(track)?;
                let start = i64::from(*start);
                let end = if *spans { start + i64::from(*len) } else { start };
                let payload: Vec<u8> = payload.iter().take(PAYLOAD_BYTES_MAX).copied().collect();
                let item = (start, end, u32::from(*flags), payload);
                items.push(item.clone());
                Applied::Push { run, track, item }
            }
            Op::Seal { run } => {
                let run = run_at(&self.runs, *run)?;
                self.runs.get(run).filter(|r| r.live)?;
                Applied::Seal { run }
            }
            Op::Close { run } => {
                let run = run_at(&self.runs, *run)?;
                let r = self.runs.get_mut(run).filter(|r| r.live)?;
                r.live = false;
                Applied::Close { run }
            }
            Op::Reopen { run } => {
                let run = run_at(&self.runs, *run)?;
                let r = self.runs.get_mut(run).filter(|r| !r.live && !r.gone)?;
                r.live = true;
                r.reopened = true;
                Applied::Reopen { run }
            }
            Op::Cut => Applied::Cut,
            Op::Snapshot => Applied::Snapshot,
            Op::Read => Applied::Read,
            Op::Spill => Applied::Spill,
            Op::CompactRuns { run, also, both } => {
                let closed = |r: &RunModel| !r.live && !r.gone;
                let run = run_at(&self.runs, *run)?;
                self.runs.get(run).filter(|r| closed(r))?;
                if self.runs.iter().any(|r| r.live) {
                    return Some(Applied::CompactRunsRefused { run });
                }
                let also = run_at(&self.runs, *also).filter(|a| *a != run && self.runs.get(*a).is_some_and(closed));
                for named in std::iter::once(run).chain(also.filter(|_| *both)) {
                    self.runs.get_mut(named)?.gone = true;
                }
                Applied::CompactRuns { run, also, both: *both }
            }
        };
        Some(applied)
    }

    /// The items of track `track` of run `run`, sorted: the order a comparison of multisets takes.
    pub fn sorted(&self, run: usize, track: usize) -> Vec<Item> {
        let mut items = self.runs.get(run).and_then(|r| r.tracks.get(track)).map(|(_, i)| i.clone()).unwrap_or_default();
        items.sort();
        items
    }
}
