//! What a lane asks of a track's keep rule and its kept stretches (CORE-277), without a copy of the run's state.

use eventfull_core::{DropWhyOwned, RunId, TrackId};

use crate::store::Store;

impl Store {
    /// The judges that were behind when item `item` of track `track` of run `run` went unseen, each once; empty for an item that
    /// is there or went for another reason.
    pub fn hole_judges(&self, (run, track): (RunId, TrackId), item: u64) -> Vec<String> {
        let judges = self.inner.with_run_state(run, |r| match &r.keep.holes.get(&track)?.at_item(item)?.why {
            DropWhyOwned::Unjudged(u) => Some(u.judges.clone()),
            _ => None,
        });
        judges.flatten().unwrap_or_default()
    }
}
