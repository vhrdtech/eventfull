//! The heat-map lane's frame, timed (TL-231): layout and painting of a 1920 point lane of a spectrogram as long as
//! P2654's `cube_18_water22.wav`, 45.3 s of 192 kHz mono, at Scopewright's defaults (FFT 4096, overlap 3072: 2049 bins
//! by 8485 steps), written as Scopewright writes it, a seal every 2^18 samples. The grid takes [Form]: the compact
//! form of `Settings::stft`, or f32 power with space overviews in tiles of 4 bins (AX-26).
//!
//! The audio is synthetic, of a fixed seed: noise with bursts. Cases: the first frame on a fresh lane, then frames of
//! a pan (10 points a frame) and of a zoom (by 1.1 a frame), each over the whole run, a tenth and a hundredth of it.
//! A frame is the layout and egui's frame with the painter, its texture upload in it, timed in the thread's CPU time.
//! Medians and the slowest frame; a case whose slowest pan or zoom frame is over [BUDGET] is marked.

use std::path::Path;
use std::time::{Duration, Instant};

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_datagen::Rng;
use eventfull_spectrogram::{EngineKind, Precision, Producer, Settings, Threads};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_view::heatmap::{self, AxisDirection, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::UNib32;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::painting::Painting;
use crate::timing::ms;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The recording's rate and length.
pub(crate) const RATE_HZ: u32 = 192_000;
const SPAN_DEFAULT: FloatSecs = FloatSecs::of(45.27);
/// Scopewright's defaults: FFT length and overlap in samples, samples per batch the producer is run and sealed by.
const FFT: u32 = 4096;
const OVERLAP: u32 = 3072;
const BATCH: u64 = 1 << 18;
/// The lane: points along and across.
const LANE_PX: f64 = 1920.0;
const ACROSS_PX: f64 = 300.0;
/// Frames of a pan or a zoom, points a pan frame moves, the factor a zoom frame takes.
const MOVES: usize = 30;
const PAN_PX: f64 = 10.0;
const ZOOM_BY: f64 = 1.1;
/// A frame's budget: 60 Hz.
const BUDGET: Duration = Duration::from_millis(16);
/// Layouts a frame may need before its lane is whole, at most.
const SETTLE_FRAMES_MAX: usize = 10_000;

/// The form of the spectrogram's grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `Settings::stft`'s: levels in 0.1 dB, tiles of 16 bins, no space overviews.
    Compact,
    /// f32 power, space overviews, tiles of 4 bins.
    Power,
}

/// Writes the recording and its spectrogram of `form` in `scratch`, then times the frames and prints a line per window.
pub fn run(scratch: &Path, span: Option<FloatSecs>, form: Form) -> Res<()> {
    let span = span.unwrap_or(SPAN_DEFAULT).get();
    let dir = tempfile::tempdir_in(scratch)?;
    let path = dir.path().join("heat.wwt");
    let start = Instant::now();
    let project = ProjectFile::create(&path, ProjectOptions::deterministic())?;
    let (input_run, input) = write_audio(&project, FloatSecs::of(span))?;
    let reader = RunReader::open(&path, input_run, ReadMode::Prefix)?;
    let mut settings = Settings { engine: EngineKind::RustFft, ..Settings::stft(FFT, OVERLAP) };
    if form == Form::Power {
        settings = Settings {
            precision: Precision::Power,
            overviews: true,
            tile_bins: 4,
            ..settings
        };
    }
    let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 8));
    let mut p = Producer::begin(
        &project,
        input_run,
        reader.chain_of(input),
        input,
        settings,
        RunOptions::deterministic(),
        Threads::new(threads)?,
    )?;
    loop {
        let progress = p.catch_up_by(reader.chain_of(input), BATCH)?;
        p.seal()?;
        if progress.lag() == 0 {
            break;
        }
    }
    let run = p.run().id();
    let track = p.track().ok_or("a spectrogram track")?;
    p.finish()?;
    drop(project);
    let bytes = std::fs::metadata(&path)?.len();
    let written_s = start.elapsed().as_secs_f64();
    let clock = Clock::with_tick_resolution(ClockKey(0x3a7), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "file".into())?;
    let painting = Painting::new(&Theme::DARK)?;
    println!(
        "== heat-map lane frame, {span:.2} s of {RATE_HZ} Hz, FFT {FFT} overlap {OVERLAP}, {form:?}, written in {written_s:.1} s, {bytes} bytes; \
         {LANE_PX}x{ACROSS_PX} points; first frame (layouts until whole), then pan and zoom frames: median/slowest (ms of CPU)"
    );
    let vp = Viewport::new(LANE_PX).ok_or("an empty viewport")?;
    let axis = |from: f64, len: f64| -> Res<TimeAxis> {
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(from), FloatSecs::of(len))?;
        Ok(TimeAxis::new(&clock, w, vp, NO_SPANS, IdleMode::TrueTime)?)
    };
    let mut over = 0;
    for part in [1.0, 10.0, 100.0] {
        let len = span / part;
        let from = (span - len) / 2.0;
        // a fresh reader each window, as a lane opened anew
        let r = RunReader::open(&path, run, ReadMode::Prefix)?;
        let chain = r.chain_of(track);
        let mut lane = HeatmapLane::default();
        let frame = |a: &TimeAxis, lane: &mut HeatmapLane| -> Res<Duration> {
            let input = HeatmapLaneInput {
                axis: a,
                clock: &clock,
                map: None,
                orientation: Orientation::Horizontal,
                direction: AxisDirection::Rising,
                across_px: ACROSS_PX,
                pixels_per_point: 1.0,
                budget: HeatmapBudget::default(),
                floor: HeatmapFloor::default(),
            };
            let t = cpu();
            heatmap::layout_into(chain, track, &input, lane)?;
            painting.lane(egui::vec2(LANE_PX as f32, ACROSS_PX as f32), Orientation::Horizontal, Body::Heatmap(lane));
            Ok(cpu().saturating_sub(t))
        };
        let a = axis(from, len)?;
        let first = frame(&a, &mut lane)?;
        let (mut layouts, mut settle) = (1, first);
        while pending(&lane) && layouts < SETTLE_FRAMES_MAX {
            settle += frame(&a, &mut lane)?;
            layouts += 1;
        }
        let source = lane.source;
        let mut pans = Vec::with_capacity(MOVES);
        for k in 1..=MOVES {
            pans.push(frame(&axis(from + k as f64 * PAN_PX * len / LANE_PX, len)?, &mut lane)?);
        }
        let mut zooms = Vec::with_capacity(MOVES);
        for k in 1..=MOVES {
            let z = len / ZOOM_BY.powi(i32::try_from(k).unwrap_or(i32::MAX));
            zooms.push(frame(&axis(from + (len - z) / 2.0, z)?, &mut lane)?);
        }
        let (pan, zoom) = (stats(&mut pans), stats(&mut zooms));
        let verdict = if pan.1.max(zoom.1) <= BUDGET {
            ""
        } else {
            over += 1;
            " OVER BUDGET"
        };
        println!(
            "{len:>9.3} s  first {:.1} ms, whole after {layouts} layouts {:.1} ms ({source:?})  pan {:.1}/{:.1}  zoom {:.1}/{:.1}{verdict}",
            ms(first),
            ms(settle),
            ms(pan.0),
            ms(pan.1),
            ms(zoom.0),
            ms(zoom.1),
        );
    }
    if over > 0 {
        println!("{over} windows over the budget of {} ms", ms(BUDGET));
    }
    Ok(())
}

/// Whether `lane` has blocks left to read before it is whole.
fn pending(lane: &HeatmapLane) -> bool {
    lane.pending
}

/// The thread's CPU time: a frame's cost on a busy machine, its waits for other work left out.
fn cpu() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Duration::new(u64::try_from(t.tv_sec).unwrap_or(0), u32::try_from(t.tv_nsec).unwrap_or(0))
}

/// The median and the slowest of `times`.
fn stats(times: &mut [Duration]) -> (Duration, Duration) {
    times.sort();
    (times.get(times.len() / 2).copied().unwrap_or_default(), times.last().copied().unwrap_or_default())
}

/// Writes `span` of synthetic audio as a run of one series track in `project`: noise, and a burst decaying
/// over a few milliseconds every so often, of a fixed seed.
pub(crate) fn write_audio(project: &ProjectFile, span: FloatSecs) -> Res<(eventfull_core::RunId, eventfull_core::TrackId)> {
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "audio".into(),
            version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut w = RunWriter::begin_in(project, &record, RunOptions::deterministic())?;
    let clock = Clock::with_tick_resolution(ClockKey(0x3a7), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "file".into())?;
    let clock = w.add_clock(&clock)?;
    let def = TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0xa0d),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "file".into(), value: "synthetic".into() }],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::I16), unit: None },
        label: "synthetic".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::new(1_000_000_000, u64::from(RATE_HZ)).ok_or("a rate")?,
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    };
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Shared)?;
    for block in audio(span).chunks(1 << 16) {
        s.push_samples(block)?;
    }
    let ids = (w.id(), s.id());
    drop(s);
    w.close(CloseAs::Closed)?;
    Ok(ids)
}

/// `span` of [RATE_HZ] synthetic audio: noise, and a burst decaying over a few milliseconds every so often, of a fixed
/// seed.
pub(crate) fn audio(span: FloatSecs) -> Vec<i16> {
    let mut rng = Rng::new(0x4ea7);
    let n = (span.get() * f64::from(RATE_HZ)) as u64;
    let (mut burst, mut decay) = (0.0f64, 0.0f64);
    (0..n)
        .map(|i| {
            if rng.unit() < 2e-5 {
                (burst, decay) = (8000.0 * rng.unit(), 1.0 - 1.0 / (200.0 + 2000.0 * rng.unit()));
            }
            burst *= decay;
            let noise = (rng.unit() - 0.5) * 400.0;
            let tone = burst * (i as f64 * 0.3).sin();
            (noise + tone).clamp(-32_000.0, 32_000.0) as i16
        })
        .collect()
}
