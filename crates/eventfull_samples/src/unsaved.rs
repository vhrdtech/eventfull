//! A project with a saved run and an unsaved one (CORE-188): the unsaved mark on a lane's head, its Save and Discard.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, RunOptions, Storage, Store, StoreOptions};
use eventfull_time::Tick;

use crate::store::numbered;
use crate::{SampleError, def, ns_clock, record};

/// A file project of two closed runs, one events track each over the first 0.4 s: `rx` saved, `scan` unsaved.
pub struct UnsavedSample {
    pub store: Arc<Store>,
    /// The saved run's track.
    pub rx: TrackId,
    /// The unsaved run's track.
    pub scan: TrackId,
    /// The unsaved run.
    pub unsaved: RunId,
    _dir: tempfile::TempDir,
}

impl UnsavedSample {
    /// The project, in a scratch folder of its own.
    ///
    /// # Errors
    ///
    /// The scratch folder or the store refused.
    pub fn new() -> Result<Self, SampleError> {
        let dir = tempfile::tempdir().map_err(SampleError::Io)?;
        let store = Store::open(&dir.path().join("unsaved.wwt"), StoreOptions::deterministic())?;
        let mut runs = Vec::new();
        for (nonce, (label, storage)) in (0u64..).zip([("can0.rx", Storage::Saved), ("scan.peaks", Storage::unsaved())]) {
            let mut w = store.begin_run(&record(), RunOptions { nonce, storage, ..RunOptions::deterministic() })?;
            let clock = w.add_clock(&ns_clock()?)?;
            let d = numbered(def(label, clock), 2);
            let mut e = w.add_events_track(&d)?;
            for k in 0..40 {
                let at = Tick(k * 10_000_000 + if nonce == 0 { 0 } else { 5_000_000 });
                e.push(at, at, 1, label.as_bytes())?;
            }
            drop(e);
            let run = w.id();
            w.close(CloseAs::Closed)?;
            let track = track_def_id(&d);
            store.put(run, &[track], None, Aborted::Refuse)?;
            runs.push((run, track));
        }
        let [(_, rx), (unsaved, scan)] = runs[..] else {
            return Err(SampleError::Empty);
        };
        Ok(Self { store: Arc::new(store), rx, scan, unsaved, _dir: dir })
    }
}
