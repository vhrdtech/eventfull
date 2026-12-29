//! Closed runs opened short: from a list of the files of another PC that names the project file with a run's close and a
//! stream file of the run at its length before (CORE-261).
//!
//! A run's close states how long its stream files are, so an open tells a short one ([ShortFile]). It does not wait: a file
//! cut short for good never has that length. The store keeps such a run here ([ShortRuns]) and looks at its files once in
//! each newer list. The first that changed counts in [ShortRuns::renewals], a part of the run's
//! [Stamp](crate::parts::Stamp), so whatever was kept of the short run is of another state and the run is opened again.
//!
//! A look reads the list that is here already, no file, and is made only while a run is short: a project of whole runs asks
//! nothing more.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use eventfull_core::RunId;

use crate::files::{FileId, FileStat, StoreFiles};
use crate::marks::Marks;
use crate::sync::Mutex;

/// Which file a list names at a path and how long, as far as a change of it matters here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Listed {
    len: u64,
    id: Option<FileId>,
}

impl From<FileStat> for Listed {
    fn from(stat: FileStat) -> Self {
        Self { len: stat.len, id: stat.id }
    }
}

/// A stream file of a closed run that was not whole when it was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShortFile {
    pub path: PathBuf,
    /// As it was listed before it was opened; None where it was not
    pub listed: Option<Listed>,
}

/// The closed runs of a store that were opened short, see the [module docs](self).
pub(crate) struct ShortRuns {
    kept: Mutex<Kept>,
    /// How many runs are kept: with none, nothing here takes the lock
    waiting: AtomicUsize,
    /// How often a run was found changed
    renewed: AtomicU64,
}

#[derive(Default)]
struct Kept {
    /// The runs short as they were opened last, until a file of theirs changes
    runs: BTreeMap<RunId, Vec<ShortFile>>,
    /// The list of files they were all looked at in ([StoreFiles::listed])
    looked: Option<u64>,
    /// How often each run was found changed, and the count of all ([ShortRuns::renewed]) when it last was
    renewals: BTreeMap<RunId, (u64, u64)>,
}

impl ShortRuns {
    pub(crate) fn new(marks: Marks) -> Self {
        Self {
            kept: Mutex::new(marks.lock("store.short_runs"), Kept::default()),
            waiting: AtomicUsize::new(0),
            renewed: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.held("no panic holds the runs opened short")
    }

    /// Run `run` was opened with `short` of its stream files not whole. Whether one of them changed while it was opened: it is
    /// to be opened again.
    pub(crate) fn note(&self, files: &dyn StoreFiles, run: RunId, short: Vec<ShortFile>) -> bool {
        // files that are never away are not listed again
        if short.is_empty() || files.is_file_system() {
            return false;
        }
        let mut kept = self.lock();
        kept.runs.insert(run, short);
        self.look_at(&mut kept, files, |of| of == run)
    }

    /// Looks at the short runs' files if they were listed anew since the last look.
    pub(crate) fn look(&self, files: &dyn StoreFiles) {
        if self.waiting.load(Ordering::Acquire) == 0 {
            return;
        }
        // taken before the look: a list that comes during it is looked at next time
        let listed = Some(files.listed());
        let mut kept = self.lock();
        if kept.looked != listed {
            self.look_at(&mut kept, files, |_| true);
            kept.looked = listed;
        }
    }

    /// Looks at the files of the runs that `picks` picks, and counts those with a changed one; whether there is one.
    fn look_at(&self, kept: &mut Kept, files: &dyn StoreFiles, picks: impl Fn(RunId) -> bool) -> bool {
        let of: Vec<(RunId, &ShortFile)> = kept
            .runs
            .iter()
            .filter(|(run, _)| picks(**run))
            .flat_map(|(run, short)| short.iter().map(|s| (*run, s)))
            .collect();
        let paths: Vec<&Path> = of.iter().map(|(_, s)| s.path.as_path()).collect();
        let now = files.stat_all(&paths);
        let is_changed = |((_, was), now): &(&(RunId, &ShortFile), Option<FileStat>)| was.listed != now.map(Listed::from);
        let mut changed: Vec<RunId> = of.iter().zip(now).filter(is_changed).map(|((run, _), _)| *run).collect();
        changed.dedup();
        for run in &changed {
            kept.runs.remove(run);
            let all = self.renewed.fetch_add(1, Ordering::AcqRel) + 1;
            let renewals = kept.renewals.entry(*run).or_default();
            *renewals = (renewals.0 + 1, all);
        }
        self.waiting.store(kept.runs.len(), Ordering::Release);
        !changed.is_empty()
    }

    /// How often a file of run `run` changed that the run was opened short from.
    pub(crate) fn renewals(&self, run: RunId) -> u64 {
        if self.renewed() == 0 {
            return 0;
        }
        self.lock().renewals.get(&run).map_or(0, |(count, _)| *count)
    }

    /// [Self::renewals] of all runs.
    pub(crate) fn renewed(&self) -> u64 {
        self.renewed.load(Ordering::Acquire)
    }

    /// The runs that changed since [Self::renewed] was `seen`.
    pub(crate) fn renewed_since(&self, seen: u64) -> Vec<RunId> {
        if self.renewed() == seen {
            return Vec::new();
        }
        self.lock().renewals.iter().filter(|(_, (_, at))| *at > seen).map(|(run, _)| *run).collect()
    }
}
