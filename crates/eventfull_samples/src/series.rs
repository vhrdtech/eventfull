//! Series runs: stretches of `i16` counts written to one series track with summaries, read back through the
//! store; frame 4's phase currents and microphone level.

use std::path::Path;

use eventfull_core::TrackId;
use eventfull_datagen::series::{MIC_RATE_HZ, PHASE_CHANNELS, PHASE_RATE_HZ, Stretch, frame4_mic, frame4_phase, phase_currents};
use eventfull_store::{ChainReader, PieceFiles, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::{Clock, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{DimensionOwned, Element, SampleShape, SeriesDefOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::{SampleError, ns_clock, record};

/// A level-0 summary node holds 2^this samples; each level up 16 times more.
const BASE_SHIFT: u8 = 6;
/// Samples pushed at a time when streaming a long run.
const BLOCK_SAMPLES: usize = 1 << 16;

/// A finished run of one series track in a scratch folder, deleted when dropped.
pub struct SeriesRun {
    reader: RunReader,
    track: TrackId,
    clock: Clock,
    channels: usize,
    _dir: tempfile::TempDir,
}

impl SeriesRun {
    /// The chain holding the track: its timeline, levels, summaries and samples.
    pub fn chain(&self) -> &ChainReader<PieceFiles> {
        self.reader.chain_of(self.track)
    }

    /// The track's id.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// The track's clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Channels per sample.
    pub fn channels(&self) -> usize {
        self.channels
    }
}

fn def(label: &str, clock: u32, channels: usize, period: Ratio64, scale: Magnitude) -> Result<TrackDefOwned, SampleError> {
    let channels = u16::try_from(channels).map_err(|_| SampleError::Shape { channels })?;
    let shape = SampleShape::new(Element::I16, u32::from(channels));
    Ok(TrackDefOwned {
        number: UNib32(1),
        key: ww_tape::track_key(0x5a3e, &[ww_tape::Segment::Name(label)]),
        clock: UNib32(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: label.into() }],
        api: FullVersionOwned::new("samples".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(1)],
        keys: vec![],
        item: None,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(SeriesDefOwned {
            sample: None,
            shape,
            period,
            scale,
            summaries: Some(SeriesSummarySpec {
                base_shift: BASE_SHIFT,
                stats: SeriesStats::all(Element::I16),
                clip: None,
            }),
            media: None,
        }),
        owner: [0; 32],
        relations: Vec::new(),
    })
}

fn magnitude((num, den): (u32, u32)) -> Magnitude {
    Magnitude::ratio(u64::from(num), u64::from(den))
}

/// The tick of `clock` nearest `s` seconds.
fn tick_of(clock: &Clock, s: f64) -> Tick {
    let (n, d) = clock.ticks_per_second().parts();
    Tick((s * n as f64 / d as f64).round() as i64)
}

/// A finished run of the series track `label` on `clock`, `channels` per sample at `rate_hz`, from the blocks `fill`
/// gives in order: a block starting a new stretch (its start in seconds and its scale given) follows a restart.
fn series_run(
    dir: tempfile::TempDir,
    clock: Clock,
    label: &str,
    (channels, rate_hz): (usize, u32),
    mut fill: impl FnMut(&mut dyn FnMut(Option<(f64, (u32, u32))>, &[i16]) -> Result<(), SampleError>) -> Result<(), SampleError>,
) -> Result<SeriesRun, SampleError> {
    // ticks per sample, exact: 48 kHz is 62 500/3 ns
    let (n, d) = clock.ticks_per_second().parts();
    let period = d.checked_mul(u64::from(rate_hz)).and_then(|den| Ratio64::new(n, den)).ok_or(SampleError::Empty)?;
    let mut w = RunWriter::create(dir.path(), &record(), RunOptions::deterministic())?;
    let number = w.add_clock(&clock)?;
    let mut track_def = None;
    let mut writer = None;
    let mut started = false;
    let mut push = |stretch: Option<(f64, (u32, u32))>, counts: &[i16]| -> Result<(), SampleError> {
        if let Some((start_s, per_count)) = stretch {
            match writer.as_mut() {
                None => {
                    let d = def(label, number, channels, period, magnitude(per_count))?;
                    writer = Some(w.add_series_track(&d, tick_of(&clock, start_s), None, SeriesChain::Own)?);
                    track_def = Some(d);
                }
                Some(s) => {
                    s.restart(tick_of(&clock, start_s), magnitude(per_count))?;
                }
            }
            started = true;
        }
        match (started, writer.as_mut()) {
            (true, Some(s)) => Ok(s.push_samples(counts)?),
            _ => Err(SampleError::Empty),
        }
    };
    fill(&mut push)?;
    drop(push);
    drop(writer);
    let def = track_def.ok_or(SampleError::Empty)?;
    let done = w.finish()?;
    Ok(SeriesRun {
        reader: RunReader::open(&done.dir, ReadMode::Prefix)?,
        track: eventfull_store::describe::track_def_id(&def),
        clock,
        channels,
        _dir: dir,
    })
}

/// A finished run of `stretches` on `clock`, `channels` per sample at `rate_hz`.
pub fn stretches_run(clock: Clock, label: &str, channels: usize, rate_hz: u32, stretches: &[Stretch]) -> Result<SeriesRun, SampleError> {
    series_run(tempfile::tempdir()?, clock, label, (channels, rate_hz), |push| {
        for s in stretches {
            push(Some((s.start_s, s.per_count)), &s.counts)?;
        }
        Ok(())
    })
}

/// Frame 4's phase currents of `seed` as `phase.current`, three channels at 48 kHz with a restart.
pub fn frame4_phase_run(seed: u64) -> Result<SeriesRun, SampleError> {
    stretches_run(ns_clock()?, "phase.current", PHASE_CHANNELS, PHASE_RATE_HZ, &frame4_phase(seed))
}

/// Frame 4's microphone level as `mic.level`, one channel at 48 kHz, rescaled after a restart.
pub fn frame4_mic_run() -> Result<SeriesRun, SampleError> {
    stretches_run(ns_clock()?, "mic.level", 1, MIC_RATE_HZ, &frame4_mic())
}

/// `hours` of the phase currents of `seed` without a restart, streamed in blocks into a folder in `scratch`: the
/// bench's long run, about 1 GB an hour.
pub fn long_phase_run(scratch: &Path, seed: u64, hours: f64) -> Result<SeriesRun, SampleError> {
    let total = (hours * 3600.0 * f64::from(PHASE_RATE_HZ)) as u64;
    series_run(
        tempfile::tempdir_in(scratch)?,
        ns_clock()?,
        "phase.current",
        (PHASE_CHANNELS, PHASE_RATE_HZ),
        |push| {
            let mut block = Vec::with_capacity(BLOCK_SAMPLES * PHASE_CHANNELS);
            let mut at = 0;
            while at < total {
                let n = (total - at).min(BLOCK_SAMPLES as u64);
                block.clear();
                phase_currents(seed, at, n as usize, &mut block);
                let first = (at == 0).then_some((0.0, eventfull_datagen::series::PHASE_AMPERE_PER_COUNT));
                push(first, &block)?;
                at += n;
            }
            Ok(())
        },
    )
}
