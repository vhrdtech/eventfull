//! A long sound file's spectrogram being computed a batch at a time, as an app's analysis job computes it.
//!
//! The sound is 45 s at 192 kHz on the file's own clock, placed on the host's by a manual map; its spectrogram is an
//! unsaved run shown from its first sealed batch.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_spectrogram::{Producer, Settings, Threads};
use eventfull_store::{Aborted, CloseAs, HeldRun, RunOptions, SeriesChain, Storage, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use ww_tape::Element;

use crate::{SampleError, file_clock, place_file, record};

/// The sound's sample rate, Hz.
pub const SOUND_RATE_HZ: u32 = 192_000;
/// The sound's samples: 45.27 s.
pub const SOUND_SAMPLES: u64 = 8_691_840;
/// The sound's first samples, all zero: 17 s of digital silence before the sound.
pub const SILENT_SAMPLES: u64 = 17 * 192_000;
/// Where the file's first sample lies on the host's clock: 2 s.
pub const SOUND_FROM: Tick = Tick(2_000_000_000);
/// The input's samples a [SoundSpectrogram] computes at each [SoundSpectrogram::grow]: 1.37 s of the sound.
pub const BATCH_SAMPLES: u64 = 1 << 18;
/// The spectrogram's FFT and the samples its frames overlap by.
pub const FFT: (u32, u32) = (4096, 3072);
/// Bytes the unsaved spectrogram may hold: all of it.
const UNSAVED_BYTES_MAX: u64 = 1 << 30;

/// A 45 s sound file at 192 kHz, its first 17 s digital silence, and its spectrogram being computed: an unsaved run,
/// put whole once its first batch is sealed.
pub struct SoundSpectrogram {
    /// The store, shared with what reads it.
    pub store: Arc<Store>,
    /// The sound's track.
    pub sound: TrackId,
    /// The spectrogram's track.
    pub track: TrackId,
    /// The spectrogram's run.
    pub run: RunId,
    producer: Option<Producer>,
    held: HeldRun,
    _dir: tempfile::TempDir,
}

impl SoundSpectrogram {
    /// The sound and its spectrogram's first batch, sealed and put, in a scratch folder of its own.
    ///
    /// # Errors
    ///
    /// The scratch folder, the store or the producer refused.
    pub fn new() -> Result<Self, SampleError> {
        let dir = tempfile::tempdir().map_err(SampleError::Io)?;
        let store = Arc::new(Store::open(&dir.path().join("sound.wwt"), StoreOptions::deterministic())?);
        place_file(&store, SOUND_FROM, Ratio64::ONE)?;
        let mut w = store.begin_run(&record(), RunOptions::deterministic())?;
        let number = w.add_clock(&file_clock()?)?;
        let period = Ratio64::new(1_000_000_000, u64::from(SOUND_RATE_HZ)).ok_or(SampleError::Empty)?;
        let def = crate::series::def("sound", number, (1, Element::I16), period, Magnitude::ONE)?;
        let mut series = w.add_series_track(&def, Tick(0), None, SeriesChain::Own)?;
        let mut block = Vec::with_capacity(1 << 16);
        let mut at = 0;
        while at < SOUND_SAMPLES {
            block.clear();
            block.extend((at..SOUND_SAMPLES.min(at + (1 << 16))).map(sample));
            series.push_samples(&block)?;
            at += 1 << 16;
        }
        drop(series);
        let (input_run, sound) = (w.id(), eventfull_store::describe::track_def_id(&def));
        w.close(CloseAs::Closed)?;
        store.put(input_run, &[sound], None, Aborted::Refuse)?;
        let held = store.read_run(input_run)?;
        let options = RunOptions {
            nonce: 1,
            storage: Storage::Unsaved { bytes_max: UNSAVED_BYTES_MAX },
            ..RunOptions::deterministic()
        };
        let settings = Settings::stft(FFT.0, FFT.1);
        let producer = Producer::begin_on(&store, input_run, held.chain_of(sound), sound, settings, options, Threads::caller())?;
        let run = producer.run().id();
        let track = eventfull_store::describe::track_def_id(producer.def());
        let mut s = Self {
            store,
            sound,
            track,
            run,
            producer: Some(producer),
            held,
            _dir: dir,
        };
        s.grow()?;
        s.store.put(run, &[track], None, Aborted::Refuse)?;
        Ok(s)
    }

    /// Computes [BATCH_SAMPLES] more of the sound and seals them; whether any of it is left.
    ///
    /// # Errors
    ///
    /// The producer refused.
    pub fn grow(&mut self) -> Result<bool, SampleError> {
        let Some(p) = self.producer.as_mut() else { return Ok(false) };
        let read = p.catch_up_by(self.held.chain_of(self.sound), BATCH_SAMPLES)?;
        p.seal()?;
        Ok(read.read < read.sealed)
    }

    /// Computes the rest of the sound and closes the spectrogram's run.
    ///
    /// # Errors
    ///
    /// The producer refused.
    pub fn finish(&mut self) -> Result<(), SampleError> {
        while self.grow()? {}
        if let Some(p) = self.producer.take() {
            p.finish()?;
        }
        Ok(())
    }
}

/// Sample `i` of the sound: zero over [SILENT_SAMPLES], then noise mostly below 24 kHz.
fn sample(i: u64) -> i16 {
    if i < SILENT_SAMPLES {
        return 0;
    }
    // noise held for 4 samples: little above a quarter of the 96 kHz the spectrogram reaches
    let mut x = (i / 4).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^= x >> 29;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 32;
    let [hi, lo, ..] = x.to_be_bytes();
    i16::from_be_bytes([hi, lo]) / 16
}
