//! What the run records of a store say about each other: which runs read which input tracks (the reverse lineage
//! map), and which runs claim an id, their own or one they had before they were copied under a new one (their
//! `aliases`).
//!
//! A reference names a run by id: an input of a run record, a checkpoint and a relation target (by its record, the
//! first 16 bytes, [target_run](crate::read::target_run)). It resolves to the run that claims that id. Two runs
//! claiming it make it ambiguous, given as such with both, never one picked; no run claiming it leaves it unresolved.
//!
//! The index is built as the store learns run records, at registration: a run begun here, a run read for a timeline
//! or for gc's graph of inputs. A query first learns the records of the runs the store knows (begun, journalled,
//! followed) and hasn't learned yet, once per run, and a run named by its exact id from its folder; it lists no
//! folders. A backfill run claims its own id only and is read through the run it is the backfill of.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{RunId, RunRecordOwned, TrackId};

/// Most aliases a run record carries: a copy names the ids it had, a few at most. A record with more is refused at
/// begin ([RunRefused::AliasesAboveMax](crate::RunRefused::AliasesAboveMax)).
pub const ALIASES_MAX: usize = 256;

/// Most claimants an ambiguous answer lists, the first by id; it keeps the count of all.
pub const CLAIMANTS_LISTED_MAX: usize = 64;

/// The runs that claim an id, or a run record's 16 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The one run claiming it.
    Run(RunId),
    /// No run of the store claims it: the reference is unresolved here, never bound by name, number or default.
    None,
    /// Several runs claim it; none is picked. `claimants` lists at most [CLAIMANTS_LISTED_MAX] of them, the first by
    /// id; `count` is how many there are.
    Ambiguous { claimants: Vec<RunId>, count: usize },
}

impl Claim {
    fn of(runs: BTreeSet<RunId>) -> Claim {
        let mut runs = runs.into_iter();
        match (runs.next(), runs.next()) {
            (None, _) => Claim::None,
            (Some(one), None) => Claim::Run(one),
            (Some(a), Some(b)) => {
                let count = runs.len().saturating_add(2);
                Claim::Ambiguous {
                    claimants: [a, b].into_iter().chain(runs).take(CLAIMANTS_LISTED_MAX).collect(),
                    count,
                }
            }
        }
    }
}

/// The runs whose run records name a run's track as an input ([Store::read_by](crate::Store::read_by)).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadBy {
    /// Runs naming the run by an id only it claims, its own or an alias, ascending.
    pub runs: Vec<RunId>,
    /// Runs naming it by an id another run claims too, with that id and every claimant: they may have read either.
    pub ambiguous: Vec<AmbiguousRead>,
}

/// A run whose record names an input by an id several runs claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbiguousRead {
    /// The run that read it.
    pub run: RunId,
    /// The id its record names.
    pub named: RunId,
    /// The runs claiming that id, ascending, at most [CLAIMANTS_LISTED_MAX].
    pub claimants: Vec<RunId>,
    /// How many runs claim it.
    pub count: usize,
}

/// What one run's record put in the index, to take it out again.
#[derive(Debug, Default)]
struct Learned {
    read: Vec<(RunId, TrackId)>,
    claims: Vec<RunId>,
}

/// The index of run records, under its own lock, taken last.
#[derive(Debug, Default)]
pub(crate) struct RecordIndex {
    learned: BTreeMap<RunId, Learned>,
    /// By input run (as named) and track, the runs that read it
    read_by: BTreeMap<(RunId, TrackId), BTreeSet<RunId>>,
    /// By id, the runs claiming it
    claims: BTreeMap<RunId, BTreeSet<RunId>>,
    /// The journal's version when every run it named was learned
    pub(crate) learned_version: Option<u64>,
}

impl RecordIndex {
    /// Learn the record of run `id`; a run learned before stays as it was.
    pub(crate) fn learn(&mut self, id: RunId, record: &RunRecordOwned) {
        if self.learned.contains_key(&id) {
            return;
        }
        let read: Vec<(RunId, TrackId)> = record.inputs.iter().flat_map(|i| i.tracks.iter().map(|t| (i.run, t.identity.id()))).collect();
        let claims: Vec<RunId> = std::iter::once(id).chain(record.aliases.iter().copied()).collect();
        for r in &read {
            self.read_by.entry(*r).or_default().insert(id);
        }
        for c in &claims {
            self.claims.entry(*c).or_default().insert(id);
        }
        self.learned.insert(id, Learned { read, claims });
    }

    /// Learn that run `id` claims its own id, for a run whose record isn't read (a backfill run begun here).
    pub(crate) fn learn_id(&mut self, id: RunId) {
        if self.learned.contains_key(&id) {
            return;
        }
        self.claims.entry(id).or_default().insert(id);
        self.learned.insert(id, Learned { read: Vec::new(), claims: vec![id] });
    }

    /// Whether run `id` was learned.
    pub(crate) fn knows(&self, id: RunId) -> bool {
        self.learned.contains_key(&id)
    }

    /// Forget run `id`: deleted, collected, or never begun.
    pub(crate) fn forget(&mut self, id: RunId) {
        let Some(l) = self.learned.remove(&id) else {
            return;
        };
        for r in &l.read {
            remove(&mut self.read_by, r, id);
        }
        for c in &l.claims {
            remove(&mut self.claims, c, id);
        }
    }

    /// The runs claiming `id`.
    pub(crate) fn claim(&self, id: RunId) -> Claim {
        Claim::of(self.claims.get(&id).cloned().unwrap_or_default())
    }

    /// The runs claiming an id whose run record is `record` (the 16 bytes a relation target names).
    pub(crate) fn claim_record(&self, record: [u8; 16]) -> Claim {
        let mut runs = BTreeSet::new();
        for (_, by) in self.claims.range(RunId { record, nonce: 0 }..=RunId { record, nonce: u64::MAX }) {
            runs.extend(by.iter().copied());
        }
        Claim::of(runs)
    }

    /// The runs whose records name track `track` of run `run` as an input, by any id `run` claims.
    pub(crate) fn read_by(&self, run: RunId, track: TrackId) -> ReadBy {
        let mut out = ReadBy::default();
        let named = self.learned.get(&run).map(|l| l.claims.as_slice()).unwrap_or(core::slice::from_ref(&run));
        let mut runs = BTreeSet::new();
        for n in named {
            let Some(readers) = self.read_by.get(&(*n, track)) else {
                continue;
            };
            match self.claim(*n) {
                Claim::Ambiguous { claimants, count } => {
                    out.ambiguous
                        .extend(readers.iter().map(|r| AmbiguousRead { run: *r, named: *n, claimants: claimants.clone(), count }));
                }
                // claimed by `run` alone, or by no run when `run` isn't learned
                Claim::Run(_) | Claim::None => runs.extend(readers.iter().copied()),
            }
        }
        out.runs = runs.into_iter().collect();
        out
    }
}

/// Take `id` out of `map`'s set at `key`, and the set once empty.
fn remove<K: Ord>(map: &mut BTreeMap<K, BTreeSet<RunId>>, key: &K, id: RunId) {
    if let Some(set) = map.get_mut(key) {
        set.remove(&id);
        if set.is_empty() {
            map.remove(key);
        }
    }
}
