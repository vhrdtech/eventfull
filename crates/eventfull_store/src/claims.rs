//! What the runs of a store say about each other.
//!
//! Which runs read which input tracks (the reverse lineage map, from each run's lineage), which declare them in their
//! run records, and which runs claim an id, their own or one they had before they were copied under a new one (their
//! `aliases`).
//!
//! A reference names a run by id: an input of a run record, a checkpoint and a relation target (by its record, the
//! first 16 bytes, [target_run](crate::read::target_run)). It resolves to the run that claims that id. Two runs
//! claiming it make it ambiguous, given as such with both, never one picked; no run claiming it leaves it unresolved.
//!
//! The index is built as the store learns runs, at registration: a run begun here, a run read for a timeline or for
//! gc's graph of inputs. A query first learns the runs the store knows (begun, journalled, followed) and hasn't
//! learned yet, once per run, and a run named by its exact id from its folder; it lists no folders. What a run read
//! comes from its lineage ([run_lineage](crate::run_lineage)): for a run begun here, from each input it opens; for
//! another, from its lineage track, learned again on a change of the journal until the run is finished. A backfill
//! run claims its own id only and is read through the run it is the backfill of.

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
    fn of(runs: BTreeSet<RunId>) -> Self {
        let mut runs = runs.into_iter();
        match (runs.next(), runs.next()) {
            (None, _) => Self::None,
            (Some(one), None) => Self::Run(one),
            (Some(a), Some(b)) => {
                let count = runs.len().saturating_add(2);
                Self::Ambiguous {
                    claimants: [a, b].into_iter().chain(runs).take(CLAIMANTS_LISTED_MAX).collect(),
                    count,
                }
            }
        }
    }
}

/// The runs that read a run's track ([Store::read_by](crate::Store::read_by)), by their lineage, and those that only
/// declare it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadBy {
    /// Runs whose lineage names the run by an id only it claims, its own or an alias, ascending. A run without its
    /// lineage names only its first input ([LineageOff](eventfull_core::LineageOff)).
    pub runs: Vec<RunId>,
    /// Runs whose lineage names it by an id another run claims too, with that id and the claimants: they may have read
    /// either.
    pub ambiguous: Vec<AmbiguousRead>,
    /// Runs whose run record declares the track as an input and whose lineage names no read of it, ascending.
    pub declared: Vec<RunId>,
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
    /// Its record declares the input and its lineage names no read of it.
    pub declared: bool,
}

/// How far what a run read is known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Reads {
    /// Its lineage not read yet.
    #[default]
    Unlearned,
    /// Read from its lineage track while another process writes it: it may read more.
    Open,
    /// Read from its lineage track once it finished, or told as it opens each input (a run begun here).
    Final,
}

/// What one run put in the index, to take it out again.
#[derive(Debug, Default)]
struct Learned {
    /// The inputs its record declares
    declared: Vec<(RunId, TrackId)>,
    /// The inputs its lineage names
    read: Vec<(RunId, TrackId)>,
    claims: Vec<RunId>,
    reads: Reads,
}

/// The index of run records, under its own lock, taken last.
#[derive(Debug, Default)]
pub(crate) struct RecordIndex {
    learned: BTreeMap<RunId, Learned>,
    /// By input run (as named) and track, the runs whose lineage names it
    read_by: BTreeMap<(RunId, TrackId), BTreeSet<RunId>>,
    /// By input run (as named) and track, the runs whose records declare it
    declared_by: BTreeMap<(RunId, TrackId), BTreeSet<RunId>>,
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
        let declared: Vec<(RunId, TrackId)> =
            record.inputs.iter().flat_map(|i| i.tracks.iter().map(|t| (i.run, t.identity.id()))).collect();
        let claims: Vec<RunId> = std::iter::once(id).chain(record.aliases.iter().copied()).collect();
        for r in &declared {
            self.declared_by.entry(*r).or_default().insert(id);
        }
        for c in &claims {
            self.claims.entry(*c).or_default().insert(id);
        }
        self.learned.insert(id, Learned { declared, read: Vec::new(), claims, reads: Reads::Unlearned });
    }

    /// What run `id`'s lineage names as read, `reads` how far that is known; what it named before is replaced.
    pub(crate) fn learn_reads(&mut self, id: RunId, read: Vec<(RunId, TrackId)>, reads: Reads) {
        let Some(l) = self.learned.get_mut(&id) else {
            return;
        };
        for r in &l.read {
            remove(&mut self.read_by, r, id);
        }
        for r in &read {
            self.read_by.entry(*r).or_default().insert(id);
        }
        l.read = read;
        l.reads = reads;
    }

    /// Run `id`, begun here, opened track `input.1` of run `input.0` as an input.
    pub(crate) fn add_read(&mut self, id: RunId, input: (RunId, TrackId)) {
        let Some(l) = self.learned.get_mut(&id) else {
            return;
        };
        if !l.read.contains(&input) {
            l.read.push(input);
            self.read_by.entry(input).or_default().insert(id);
        }
    }

    /// Whether run `id` is to be learned: unknown, or what it read not final.
    pub(crate) fn needs(&self, id: RunId) -> bool {
        self.learned.get(&id).is_none_or(|l| l.reads != Reads::Final)
    }

    /// The runs learned by their records whose lineage isn't read yet.
    pub(crate) fn unlearned(&self) -> impl Iterator<Item = RunId> + '_ {
        self.learned.iter().filter(|(_, l)| l.reads == Reads::Unlearned).map(|(id, _)| *id)
    }

    /// Mark run `id`, begun here, as telling what it reads as it opens each input.
    pub(crate) fn own(&mut self, id: RunId) {
        if let Some(l) = self.learned.get_mut(&id) {
            l.reads = Reads::Final;
        }
    }

    /// Learn that run `id` claims its own id, for a run whose record isn't read (a backfill run begun here).
    pub(crate) fn learn_id(&mut self, id: RunId) {
        if self.learned.contains_key(&id) {
            return;
        }
        self.claims.entry(id).or_default().insert(id);
        self.learned.insert(
            id,
            Learned {
                declared: Vec::new(),
                read: Vec::new(),
                claims: vec![id],
                reads: Reads::Final,
            },
        );
    }

    /// Forget run `id`: deleted, collected, or never begun.
    pub(crate) fn forget(&mut self, id: RunId) {
        let Some(l) = self.learned.remove(&id) else {
            return;
        };
        for r in &l.read {
            remove(&mut self.read_by, r, id);
        }
        for r in &l.declared {
            remove(&mut self.declared_by, r, id);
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

    /// The runs whose lineage names track `track` of run `run` as read, by any id `run` claims, and those whose
    /// records declare it alone.
    pub(crate) fn read_by(&self, run: RunId, track: TrackId) -> ReadBy {
        let named = self.learned.get(&run).map(|l| l.claims.as_slice()).unwrap_or(core::slice::from_ref(&run));
        let mut runs = BTreeSet::new();
        let mut declared = BTreeSet::new();
        let mut ambiguous: BTreeMap<(RunId, RunId), (Vec<RunId>, usize, bool)> = BTreeMap::new();
        for n in named {
            let readers = self.read_by.get(&(*n, track)).into_iter().flatten().map(|r| (*r, false));
            let decl = self.declared_by.get(&(*n, track)).into_iter().flatten().map(|r| (*r, true));
            for (r, only_declared) in readers.chain(decl) {
                match self.claim(*n) {
                    Claim::Ambiguous { claimants, count } => {
                        let e = ambiguous.entry((r, *n)).or_insert((claimants, count, true));
                        e.2 &= only_declared;
                    }
                    // claimed by `run` alone, or by no run when `run` isn't learned
                    Claim::Run(_) | Claim::None if only_declared => {
                        declared.insert(r);
                    }
                    Claim::Run(_) | Claim::None => {
                        runs.insert(r);
                    }
                }
            }
        }
        ReadBy {
            declared: declared.difference(&runs).copied().collect(),
            runs: runs.into_iter().collect(),
            ambiguous: ambiguous
                .into_iter()
                .map(|((run, named), (claimants, count, declared))| AmbiguousRead { run, named, claimants, count, declared })
                .collect(),
        }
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
