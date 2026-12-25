//! Attached files: the project file of another writer, a capture tool's run file or a copy of a node's file, shown in
//! this project as it grows.
//!
//! An attached file is a project this one references for puts ([Store::refer]): [Store::attach] references it and
//! puts each of its runs over every track it holds ([Store::put_from]). It is found as any reference is: by its
//! recorded path, through the host's finder, then by its project id among the files beside the project file and in
//! the project's folder of files. One whose writer moved it is taken again with [Store::relink_reference];
//! [Store::detach] takes its puts back and drops the reference, the file kept.
//!
//! The reference records what each run covered on each clock ([RunExtent]), at the attach and again each time
//! [Store::refresh_references] sees a run of the file end: while the file is not found, its runs leave holes that end
//! there instead of over every tick.
//!
//! An attached file is followed as [Store::open_read] follows a project file: a block is taken once it checks, never
//! one a writer's resume may take back. A copy of a file that a copier appends to is followed the same way: a copy
//! that stalls reads as a writer that has not written on yet.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ProjectId, ReferenceOwned, RunExtent, RunId, TrackId};
use eventfull_time::{ClockKey, ClockSpan, TickSpan};

use crate::error::StoreError;
use crate::references::model_of;
use crate::store::{Aborted, Store};

/// What [Store::attach] took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    /// The project of the file, now referenced.
    pub project: ProjectId,
    /// Its path as the reference records it, relative to the project file's folder where it lies in it.
    pub path: String,
    /// The runs put, each over every track it held.
    pub runs: Vec<(RunId, Vec<TrackId>)>,
}

impl Store {
    /// Attach the project file at `path`: reference its project for puts and put each of its runs that is not hidden
    /// over every track it holds now, the extents of its runs recorded; a run the file begins later is put with
    /// [Store::put_from]. Refused for a file that is not a project
    /// file, for this project's own file, and as [Store::refer] and [Store::put_from] refuse.
    pub fn attach(&self, path: &Path) -> Result<Attached, StoreError> {
        let project = crate::ProjectFile::read_id(path)?;
        let recorded = self.recorded_path(path)?;
        self.refer(project, &recorded, false)?;
        let store = self.inner.referenced_store(project)?;
        let state = store.project().state();
        let mut runs = Vec::new();
        for (run, _) in state.runs.iter().filter(|(_, r)| !r.hidden && !r.removed) {
            let tracks: Vec<TrackId> = store.inner.tracks_of(*run)?.into_iter().collect();
            if tracks.is_empty() {
                continue;
            }
            self.put_from(project, *run, &tracks, None, Aborted::Allow)?;
            runs.push((*run, tracks));
        }
        let extents = extents_of(&store)?;
        if !extents.is_empty() {
            self.refer_with(ReferenceOwned { project, path: recorded.clone(), whole: false, extents })?;
        }
        Ok(Attached { project, path: recorded, runs })
    }

    /// Detach project `project`: every put from it is taken back and its reference dropped; its file stays.
    /// Refused while a pin names a run only it reaches.
    pub fn detach(&self, project: ProjectId) -> Result<(), StoreError> {
        let puts: Vec<_> = self.project().state().puts.into_iter().filter(|(_, p)| p.from == Some(project)).collect();
        for (at, put) in puts {
            let tracks: Vec<TrackId> = put.tracks.into_iter().collect();
            self.withdraw(at, &tracks)?;
        }
        self.dereference(project)
    }

    /// Read on in every project this one references, at any depth: what their writers, or a copier, added since the
    /// last look is taken and the subscriptions raised; whether anything changed. A run of a project referenced here
    /// that ended since has the extents of the project's runs recorded again, unless this store is open to read.
    pub fn refresh_references(&self) -> Result<bool, StoreError> {
        let refs = self.project().inner().with_model(eventfull_core::ProjectModel::references);
        let mut changed = false;
        for (project, reference) in refs {
            let Some(store) = self.inner.references.store(project) else {
                continue;
            };
            let before = sessions_ended(&store);
            let nested = store.refresh_references()?;
            if !(store.refresh()? | nested) {
                continue;
            }
            changed = true;
            self.project().inner().offer_again(project, model_of(&store));
            if sessions_ended(&store) != before && !self.is_read_only() {
                let extents = extents_of(&store)?;
                if extents != reference.extents {
                    self.refer_with(ReferenceOwned { extents, ..reference.call(project) })?;
                }
            }
        }
        if changed {
            self.inner.know_runs();
            self.inner.raise();
        }
        Ok(changed)
    }

    /// Path `path` as a reference of this project records it: relative to the folder holding the project's home
    /// ([Store::home]) where it lies in it, else whole.
    pub(crate) fn recorded_path(&self, path: &Path) -> Result<String, StoreError> {
        let path = std::fs::canonicalize(path).map_err(crate::error::io("finding the attached file", path))?;
        let home = self.home();
        let Some(folder) = home.as_deref().and_then(Path::parent) else {
            return Ok(path.display().to_string());
        };
        let folder = std::fs::canonicalize(folder).map_err(crate::error::io("finding the project's folder", folder))?;
        Ok(crate::contain::relative(&folder, &path))
    }
}

/// Sessions of `store`'s runs that ended, closed, aborted or recovered: a change means a run ended.
fn sessions_ended(store: &Store) -> u64 {
    let state = store.project().state();
    state.runs.values().map(|r| r.closes + u64::from(r.aborted) + u64::from(r.recovered)).sum()
}

/// What each run of `store` that is not hidden covers on each clock.
pub(crate) fn extents_of(store: &Arc<Store>) -> Result<Vec<RunExtent>, StoreError> {
    let timeline = store.timeline()?;
    let names = store.inner.clock_names();
    let mut out = Vec::new();
    for (run, _) in store.project().state().runs.iter().filter(|(_, r)| !r.hidden && !r.removed) {
        let mut by_clock: BTreeMap<ClockKey, TickSpan> = BTreeMap::new();
        for track in store.inner.tracks_of(*run)? {
            if let Some(s) = timeline.run_extent(*run, track)? {
                by_clock.entry(names.key(s.clock)).and_modify(|h| *h = h.hull(s.span)).or_insert(s.span);
            }
        }
        out.extend(by_clock.into_iter().map(|(clock, span)| RunExtent { run: *run, span: ClockSpan { clock, span } }));
    }
    Ok(out)
}
