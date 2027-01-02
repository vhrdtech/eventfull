//! The opened runs a store keeps between questions, bounded by the bytes they take (CORE-291), and what is known of
//! closed runs apart from their files.
//!
//! [Readers] keeps each run a question opened, only while no session wrote it since ([Stamp]), and lets the least recently
//! used go past [StoreOptions::opened_runs_bytes_max](crate::StoreOptions::opened_runs_bytes_max). A run that goes is closed:
//! the kept tracks that read it go with it. What is known of it stays while its stamp is the same: its definitions here, the
//! outlines of its tracks and their extents in [KeptTracks](crate::kept_timeline::KeptTracks). Questions that read no item
//! are answered from these, so a walk over more runs than fit opens none of them again.
//!
//! Of what is known, the first come stays: a walk in one order over more than fits would otherwise push out each part right
//! before it is asked for again. [StoreOptions::run_facts_bytes_max](crate::StoreOptions::run_facts_bytes_max) bounds it: the
//! definitions and the run records take at most half, the kept tracks and the outlines a quarter each. The record of a run
//! written here stays whatever it takes until the run is closed: its files may not hold it yet.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use eventfull_core::{RunId, RunRecordOwned};

use crate::describe::Described;
use crate::kept_timeline::KeptTimelines;
use crate::parts::{Need, RunIndex, Stamp};

/// Default of [StoreOptions::opened_runs_bytes_max](crate::StoreOptions::opened_runs_bytes_max).
pub const OPENED_RUNS_BYTES_DEFAULT: usize = 256 << 20;
/// Default of [StoreOptions::run_facts_bytes_max](crate::StoreOptions::run_facts_bytes_max).
pub const RUN_FACTS_BYTES_DEFAULT: usize = 128 << 20;

/// About how many bytes `record` takes, kept.
fn record_bytes(record: &RunRecordOwned) -> usize {
    crate::held_bytes::shared::<RunRecordOwned>(crate::held_bytes::of_record(record)) + size_of::<(RunId, Record)>()
}

/// What a store keeps of the runs it opened ([Store::kept_runs](crate::Store::kept_runs)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptRuns {
    /// Runs kept open.
    pub runs: usize,
    /// About how many bytes of memory they take.
    pub bytes: usize,
    /// About how many bytes the definitions of closed runs, their kept tracks and the outlines of these take, and the run
    /// records, also those of runs being written.
    pub facts_bytes: usize,
    /// How often the store opened a run from its files, since it was opened itself. A run read by a caller of its own
    /// ([Store::read_run](crate::Store::read_run)) counts too.
    pub opened: u64,
}

/// A run kept open.
struct Opened {
    index: Arc<RunIndex>,
    /// Its last use
    used: u64,
    /// The stamp of its files taken before it was opened
    stamp: Stamp,
    /// What it took when it was last counted, with what is in [Self::before]
    bytes: usize,
    /// The run as it was open less far, while kept tracks read it, and what each took
    before: Vec<(Weak<RunIndex>, usize)>,
}

/// The definitions of a closed run, apart from its files.
struct Known {
    described: Arc<Described>,
    stamp: Stamp,
    bytes: usize,
}

/// A run record: a run id is its record's hash, so one id never names two.
struct Record {
    record: Arc<RunRecordOwned>,
    bytes: usize,
}

/// The opened runs a store keeps, see the [module docs](self).
pub(crate) struct Readers {
    runs: BTreeMap<RunId, Opened>,
    order: BTreeMap<u64, RunId>,
    uses: u64,
    bytes: usize,
    bytes_max: usize,
    /// The stamp each run had when it was last opened, kept or not: another one is a change of the run
    stamps: BTreeMap<RunId, Stamp>,
    known: BTreeMap<RunId, Known>,
    known_bytes: usize,
    records: BTreeMap<RunId, Record>,
    records_bytes: usize,
    facts_bytes_max: usize,
    /// The timeline's layers and tracks kept between questions: a run let go here is let go of there
    pub(crate) timelines: KeptTimelines,
}

impl Readers {
    /// None kept yet, at most `bytes_max` of opened runs and `facts_bytes_max` of what is known of closed ones.
    pub(crate) fn new(bytes_max: usize, facts_bytes_max: usize) -> Self {
        Self {
            runs: BTreeMap::new(),
            order: BTreeMap::new(),
            uses: 0,
            bytes: 0,
            bytes_max,
            stamps: BTreeMap::new(),
            known: BTreeMap::new(),
            known_bytes: 0,
            records: BTreeMap::new(),
            records_bytes: 0,
            facts_bytes_max,
            timelines: KeptTimelines::new(facts_bytes_max / 4),
        }
    }

    /// Run `id` as kept, and the stamp its files had: it may be used while they still do.
    pub(crate) fn get(&mut self, id: RunId) -> Option<(Arc<RunIndex>, Stamp)> {
        let run = self.runs.get_mut(&id)?;
        self.order.remove(&run.used);
        self.uses += 1;
        run.used = self.uses;
        self.order.insert(self.uses, id);
        Some((Arc::clone(&run.index), run.stamp))
    }

    /// Keep `index` of run `id`, which takes `bytes`, with the stamp of its files taken before it was opened. What is kept of
    /// the run with another stamp goes. The least recently used others go while all take more than the bound; this one
    /// stays, however large.
    pub(crate) fn put(&mut self, id: RunId, (index, bytes): (Arc<RunIndex>, usize), stamp: Stamp) {
        // opened by another thread meanwhile, and further
        let is_whole = |kept: &Opened| kept.stamp == stamp && kept.index.serves(Need::All);
        if !index.serves(Need::All) && self.runs.get(&id).is_some_and(is_whole) {
            return;
        }
        if self.stamps.get(&id).is_some_and(|was| *was != stamp) {
            self.remove(id);
        }
        self.stamps.insert(id, stamp);
        let before = self.take(id).map_or_else(Vec::new, |was| {
            let mut before = was.before;
            let of_those = before.iter().map(|(_, b)| *b).sum::<usize>();
            before.push((Arc::downgrade(&was.index), was.bytes.saturating_sub(of_those)));
            before
        });
        self.uses += 1;
        self.order.insert(self.uses, id);
        self.runs.insert(id, Opened { index, used: self.uses, stamp, bytes: 0, before });
        self.count(id, bytes);
    }

    /// Run `id` kept as `index` takes `bytes` now, as its reads made more of it: the least recently used others go while all
    /// take more than the bound.
    pub(crate) fn counted(&mut self, id: RunId, (index, bytes): (&Arc<RunIndex>, usize)) {
        if self.is_kept(id, index) {
            self.count(id, bytes);
        }
    }

    fn count(&mut self, id: RunId, bytes: usize) {
        let Some(run) = self.runs.get_mut(&id) else { return };
        run.before.retain(|(index, _)| index.strong_count() > 0);
        let bytes = bytes + run.before.iter().map(|(_, b)| *b).sum::<usize>();
        self.bytes = self.bytes - run.bytes + bytes;
        run.bytes = bytes;
        let used = run.used;
        while self.bytes > self.bytes_max {
            let Some((_, old)) = self.order.iter().find(|(u, _)| **u != used).map(|(u, old)| (*u, *old)) else {
                break;
            };
            self.take(old);
            self.timelines.close(old);
        }
    }

    /// Whether `index` is the one kept of run `id`.
    pub(crate) fn is_kept(&self, id: RunId, index: &Arc<RunIndex>) -> bool {
        self.runs.get(&id).is_some_and(|run| Arc::ptr_eq(&run.index, index))
    }

    /// The definitions of run `id`, known from when its files had `stamp`.
    pub(crate) fn definitions(&self, id: RunId, stamp: Stamp) -> Option<Arc<Described>> {
        self.known.get(&id).filter(|k| k.stamp == stamp).map(|k| Arc::clone(&k.described))
    }

    /// Keep `described`, the definitions of run `id`, which take `bytes`, read of files with `stamp`: unless those kept leave
    /// no room.
    pub(crate) fn define(&mut self, id: RunId, (described, bytes): (&Arc<Described>, usize), stamp: Stamp) {
        self.forget_definitions(id);
        if self.has_room(bytes) {
            self.known_bytes += bytes;
            self.known.insert(id, Known { described: Arc::clone(described), stamp, bytes });
        }
    }

    /// Whether `bytes` more of definitions or records fit.
    fn has_room(&self, bytes: usize) -> bool {
        self.known_bytes + self.records_bytes + bytes <= self.facts_bytes_max / 2
    }

    /// The record of run `id`, where it is kept.
    pub(crate) fn record(&self, id: RunId) -> Option<Arc<RunRecordOwned>> {
        self.records.get(&id).map(|r| Arc::clone(&r.record))
    }

    /// Keep `record` of run `id`, which is written here, until [Self::record_closed].
    pub(crate) fn hold_record(&mut self, id: RunId, record: Arc<RunRecordOwned>) {
        self.forget_record(id);
        self.put_record(id, record);
    }

    /// Keep `record` of run `id`, unless one is kept or those kept leave no room; the one kept, else `record`.
    pub(crate) fn keep_record(&mut self, id: RunId, record: &RunRecordOwned) -> Arc<RunRecordOwned> {
        if let Some(kept) = self.record(id) {
            return kept;
        }
        let record = Arc::new(record.clone());
        if self.has_room(record_bytes(&record)) {
            self.put_record(id, Arc::clone(&record));
        }
        record
    }

    /// Run `id` is written here no longer: its record stays where there is room.
    pub(crate) fn record_closed(&mut self, id: RunId) {
        if !self.has_room(0) {
            self.forget_record(id);
        }
    }

    /// Let the record of run `id` go.
    pub(crate) fn forget_record(&mut self, id: RunId) {
        if let Some(was) = self.records.remove(&id) {
            self.records_bytes -= was.bytes;
        }
    }

    fn put_record(&mut self, id: RunId, record: Arc<RunRecordOwned>) {
        let bytes = record_bytes(&record);
        self.records_bytes += bytes;
        self.records.insert(id, Record { record, bytes });
    }

    fn forget_definitions(&mut self, id: RunId) {
        if let Some(was) = self.known.remove(&id) {
            self.known_bytes -= was.bytes;
        }
    }

    /// Let every kept run go, and all that is known of any but its record, which no change of a file changes.
    pub(crate) fn clear(&mut self) {
        self.runs.clear();
        self.order.clear();
        self.bytes = 0;
        self.stamps.clear();
        self.known.clear();
        self.known_bytes = 0;
        self.timelines.clear();
    }

    /// Let run `id` go, and all that is known of it but its record: it changed, or is about to.
    pub(crate) fn remove(&mut self, id: RunId) {
        self.take(id);
        self.stamps.remove(&id);
        self.forget_definitions(id);
        self.timelines.let_go(id);
    }

    /// Take run `id` out of those kept open.
    fn take(&mut self, id: RunId) -> Option<Opened> {
        let run = self.runs.remove(&id)?;
        self.order.remove(&run.used);
        self.bytes -= run.bytes;
        Some(run)
    }

    /// The runs kept open.
    pub(crate) fn opened(&self) -> Vec<(RunId, Arc<RunIndex>)> {
        self.runs.iter().map(|(id, run)| (*id, Arc::clone(&run.index))).collect()
    }

    /// How many runs are kept open, about what they took when last counted, and what is known of closed runs takes.
    pub(crate) fn kept(&self) -> (usize, usize, usize) {
        (self.runs.len(), self.bytes, self.known_bytes + self.records_bytes + self.timelines.bytes())
    }
}

#[cfg(test)]
mod tests {
    use crate::parts::RunHold;
    use crate::read::RunReader;

    use super::*;

    fn index(root: &std::path::Path) -> Arc<RunIndex> {
        let (path, project) = crate::project::unit_projects::project_at(root);
        project.close().expect("close");
        let none = RunId { record: [0; 16], nonce: 0 };
        let reader = RunReader::open(&path, none, crate::ReadMode::Prefix).expect("a run the project doesn't hold reads as an empty run");
        Arc::new(RunIndex::new(reader, None, Arc::new(RunHold)))
    }

    fn id(n: u64) -> RunId {
        RunId { record: [1; 16], nonce: n }
    }

    const STAMP: Stamp = Stamp(0, 0, 0, 0, false, 0);

    #[test]
    fn the_least_recently_used_runs_go_past_the_bytes() {
        let root = tempfile::tempdir().expect("scratch");
        let i = index(root.path());
        let mut r = Readers::new(1000, 0);
        for n in 0..10 {
            r.put(id(n), (Arc::clone(&i), 100), STAMP);
        }
        assert_eq!(r.kept().0, 10, "all fit");
        assert!(r.get(id(0)).is_some(), "used again");
        r.put(id(10), (Arc::clone(&i), 150), STAMP);
        assert_eq!(r.kept(), (9, 950, 0), "two had to go");
        assert!(r.get(id(0)).is_some(), "kept: used last but one");
        assert!(r.get(id(1)).is_none() && r.get(id(2)).is_none(), "the least recently used went");
    }

    #[test]
    fn a_run_that_grows_pushes_others_out_and_one_past_the_bound_stays_alone() {
        let root = tempfile::tempdir().expect("scratch");
        let i = index(root.path());
        let mut r = Readers::new(1000, 0);
        for n in 0..3 {
            r.put(id(n), (Arc::clone(&i), 300), STAMP);
        }
        r.counted(id(0), (&i, 600));
        assert_eq!(r.kept(), (2, 900, 0));
        assert!(r.get(id(1)).is_none(), "the least recently used of the others");
        r.put(id(5), (Arc::clone(&i), 5000), STAMP);
        assert_eq!(r.kept(), (1, 5000, 0));
        assert!(r.get(id(5)).is_some());
        r.put(id(6), (Arc::clone(&i), 10), STAMP);
        assert_eq!(r.kept(), (1, 10, 0), "it goes as soon as another is used");
    }

    #[test]
    fn definitions_stay_first_come_within_their_half() {
        let mut r = Readers::new(0, 200);
        let d = Arc::new(Described::default());
        r.define(id(0), (&d, 60), STAMP);
        r.define(id(1), (&d, 60), STAMP);
        assert!(r.definitions(id(0), STAMP).is_some() && r.definitions(id(1), STAMP).is_none());
        let changed = Stamp(1, 0, 0, 0, false, 0);
        assert!(r.definitions(id(0), changed).is_none(), "of files changed since");
        r.define(id(0), (&d, 20), changed);
        r.define(id(1), (&d, 60), STAMP);
        assert_eq!(r.kept(), (0, 0, 80));
        r.remove(id(0));
        assert_eq!(r.kept(), (0, 0, 60));
    }
}
