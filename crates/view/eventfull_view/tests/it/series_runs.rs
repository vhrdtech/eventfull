//! The series runs the series tests share, written to the real store once per test binary.

use std::sync::OnceLock;

use eventfull_datagen::series::Stretch;
use eventfull_samples::series::{SeriesRun, coarse_nodes_run, frame4_mic_run, frame4_phase_run, stretches_run};
use eventfull_time::{ClockKey, FloatSecs};
use eventfull_view::series::SeriesTrack;
use exact_units::Magnitude;

pub(crate) use crate::events::axis;

/// Frame 4's phase currents: three channels with a restart.
pub(crate) fn phase() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = frame4_phase_run(4).expect("frame 4's phase run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

/// Frame 4's microphone: a restart that rescales.
pub(crate) fn mic() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = frame4_mic_run().expect("frame 4's microphone run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

/// Noise at 16 kHz whose finest summary nodes hold 512 samples.
pub(crate) fn coarse() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = coarse_nodes_run().expect("the coarse nodes' run");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, track)
    })
}

/// Three stretches of two channels with a restart and a rescale, written on four clocks: 1 GHz, 1 MHz, 32 768 Hz
/// and 1 kHz.
pub(crate) fn clock_runs() -> &'static [(SeriesRun, SeriesTrack)] {
    static RUNS: OnceLock<Vec<(SeriesRun, SeriesTrack)>> = OnceLock::new();
    RUNS.get_or_init(|| {
        let mut rng = eventfull_datagen::Rng::new(4);
        let mut stretch = |start_s: f64, n: usize, per_count: (u32, u32)| {
            let counts = (0..n * 2).map(|_| (rng.unit() * 2000.0 - 1000.0) as i16).collect();
            Stretch { start: Some(FloatSecs::of(start_s)), per_count, counts }
        };
        let stretches = [
            stretch(0.0, 4000, (1, 1000)),
            stretch(45.0, 3500, (1, 1000)),
            stretch(85.0, 3500, (1, 100)),
        ];
        [
            Magnitude::pow10(9),
            Magnitude::pow10(6),
            Magnitude::ratio(32_768, 1),
            Magnitude::pow10(3),
        ]
        .into_iter()
        .map(|rate| {
            let clock = eventfull_samples::clock(ClockKey(0x4057), rate, "dev").expect("a clock");
            let run = stretches_run(clock, "v", 2, 100, &stretches).expect("a run");
            let track = SeriesTrack::open(run.chain(), run.track()).expect("a track");
            (run, track)
        })
        .collect()
    })
}
