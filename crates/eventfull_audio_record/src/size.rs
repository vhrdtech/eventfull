//! What a recording's tracks take in its store.

use eventfull_core::RunId;
use eventfull_store::{HeldRun, Store};
use exact_units::Count;
use exact_units::units::Byte;

use crate::error::RecordError;
use crate::layout::RecordingTracks;

/// Reads the size of a run's tracks; a reader kept between reads takes only what the run gained.
#[derive(Debug, Default)]
pub(crate) struct Size(Option<HeldRun>);

impl Size {
    /// Bytes the three `tracks` of `run` take in `store`: in the file, or in memory for a run kept there.
    pub(crate) fn read(&mut self, store: &Store, run: RunId, tracks: RecordingTracks) -> Result<Count<Byte, u64>, RecordError> {
        let reader = if let Some(reader) = &mut self.0 {
            // every track of a recording is in the run's shared chain
            reader.events.refresh()?;
            reader
        } else {
            self.0.insert(store.read_run(run)?)
        };
        let mut sum = 0u64;
        for track in tracks.all() {
            let bytes = reader.track_bytes(track)?;
            sum = sum.saturating_add(bytes.disk.unwrap_or_else(|| bytes.ram()));
        }
        Ok(Count::new(sum))
    }
}
