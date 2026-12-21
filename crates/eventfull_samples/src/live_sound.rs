//! A sound card being recorded: a run being written whose one series track grows by stereo i32 frames at 96 kHz, as a
//! recorder writes them (TL-290).

use eventfull_core::{RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, SeriesChain, SeriesWriter, StoreWriter};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::Element;

use crate::store::SampleStore;
use crate::{SampleError, ns_clock, record};

/// The recording's sample rate, Hz.
pub const SOUND_RATE_HZ: u32 = 96_000;
/// Channels of each frame.
pub const SOUND_CHANNELS: usize = 2;

/// A run being written, its one series track of stereo i32 frames at 96 kHz from tick 0 growing.
///
/// Frames pushed stay open, so the stored chunks and summary blocks trail the newest frame as a recorder's do.
pub struct LiveSound {
    series: SeriesWriter,
    writer: StoreWriter,
    /// Its series track.
    pub track: TrackId,
    written: u64,
}

impl SampleStore {
    /// Starts a run of one series track `label`, stereo i32 at 96 kHz in a stream file of its own, and pushes nothing
    /// yet.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn live_sound(&self, label: &str) -> Result<LiveSound, SampleError> {
        let mut r = record();
        r.producer.git_sha = label.to_owned();
        let mut writer = self.store.begin_run(&r, eventfull_store::RunOptions::deterministic())?;
        let number = writer.add_clock(&ns_clock()?)?;
        let period = Ratio64::new(1_000_000_000, u64::from(SOUND_RATE_HZ)).ok_or(SampleError::Empty)?;
        let d = crate::series::def(label, number, (SOUND_CHANNELS, Element::I32), period, Magnitude::pow10(-9))?;
        let series = writer.add_series_track(&d, Tick(0), None, SeriesChain::Own)?;
        Ok(LiveSound { series, writer, track: track_def_id(&d), written: 0 })
    }
}

impl LiveSound {
    /// Pushes `n` more frames of a 1 kHz triangle, the right channel the left's negation; the writer seals a chunk
    /// once it fills, the rest stays open.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn push(&mut self, n: u64) -> Result<(), SampleError> {
        let samples: Vec<i32> = (self.written..self.written + n).flat_map(|i| [wave(i), -wave(i)]).collect();
        self.series.push_samples(&samples)?;
        self.written += n;
        Ok(())
    }

    /// Frames pushed so far.
    pub fn frames(&self) -> u64 {
        self.written
    }

    /// The run being written.
    pub fn run(&self) -> RunId {
        self.writer.id()
    }

    /// Closes the run.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn close(self) -> Result<(), SampleError> {
        let Self { series, mut writer, .. } = self;
        drop(series);
        writer.close(CloseAs::Closed)?;
        Ok(())
    }
}

/// Frame `i`'s left sample: a triangle of 96 frames, ±2^20.
fn wave(i: u64) -> i32 {
    const HALF: u64 = 48;
    let phase = i % (2 * HALF);
    let up = if phase < HALF { phase } else { 2 * HALF - phase };
    let step = (1i64 << 21) / i64::try_from(HALF).unwrap_or(1);
    let v = i64::try_from(up).unwrap_or(0) * step - (1 << 20);
    i32::try_from(v).unwrap_or(0)
}
