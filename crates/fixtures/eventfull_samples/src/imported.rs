//! A sound file imported into a project: a closed run on the file's own clock, placed on the host's (TL-311).

use eventfull_core::TrackId;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, CloseAs, SeriesChain};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::Element;

use crate::store::SampleStore;
use crate::{SampleError, file_clock, record};

/// Ticks of the file's 1 ns clock between two samples of [SampleStore::imported_sound]: 10 kHz.
const PERIOD_TICKS: u64 = 100_000;

impl SampleStore {
    /// Writes series track `label`, `n` i16 samples at 10 kHz on a file's clock, as one closed run put whole, the
    /// file's start placed at host tick `at`. One such file a store: a second would place the same clock again.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn imported_sound(&self, label: &str, at: Tick, n: usize) -> Result<TrackId, SampleError> {
        crate::place_file(&self.store, at, Ratio64::new(1, 1).ok_or(SampleError::Empty)?)?;
        let mut r = record();
        r.producer.git_sha = format!("{label} imported");
        let mut w = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = w.add_clock(&file_clock()?)?;
        let period = Ratio64::new(PERIOD_TICKS, 1).ok_or(SampleError::Empty)?;
        let d = crate::series::def(label, number, (1, Element::I16), period, Magnitude::pow10(-3))?;
        let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
        s.push_samples(&(0..n).map(wave).collect::<Vec<i16>>())?;
        drop(s);
        let run = w.id();
        w.close(CloseAs::Closed)?;
        let id = track_def_id(&d);
        self.store.put(run, &[id], None, Aborted::Refuse)?;
        Ok(id)
    }
}

/// Sample `i` of the file: a 5 Hz sawtooth.
fn wave(i: usize) -> i16 {
    i16::try_from(i % 2_000).unwrap_or(0) - 1_000
}
