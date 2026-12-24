//! The level forms (`Precision`): each cell the level of the power the f32 form holds, to half a step, and the bytes
//! a time step of noise takes in each form.

use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_spectrogram::{Precision, Producer, Settings, TILES_ACROSS_DEFAULT, db_unit, level_of};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::Tick;
use exact_units::Magnitude;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};

use crate::threads;

use super::{FIRST, RESTART, SECOND, clock, iq_def, read_cells, read_cells_of, record, write_input};

/// The levels of the level forms, by their steps' exponents.
const LEVELS: [(Precision, i8); 3] = [
    (Precision::CentiDecibels, -2),
    (Precision::DeciDecibels, -1),
    (Precision::Decibels, 0),
];

#[test]
fn a_level_rounds_to_the_nearest_step_and_holds_the_ends() {
    for (_, k) in LEVELS {
        let step = 10f64.powi(i32::from(k));
        // powers over 500 dB, the f32 range and past it
        for e in -450..=380 {
            let p = 10f32.powf(e as f32 / 10.0) * 1.37;
            let level = level_of(p, k);
            let want = 10.0 * f64::from(p).log10();
            if level == i16::MIN || level == i16::MAX {
                let held = if level == i16::MIN {
                    want <= f64::from(i16::MIN) * step
                } else {
                    want >= f64::from(i16::MAX) * step
                };
                assert!(held, "{p} at 10^{k} dB held to the end only past it: {level}");
            } else {
                let off = (f64::from(level) * step - want).abs();
                assert!(off <= step / 2.0 + 1e-9, "{p} at 10^{k} dB: {level} is {off} dB off");
            }
        }
        assert_eq!(level_of(1.0, k), 0, "full scale");
        assert_eq!(
            (level_of(0.0, k), level_of(f32::NAN, k), level_of(-1.0, k)),
            (i16::MIN, i16::MIN, i16::MIN),
            "no level"
        );
        assert_eq!(level_of(f32::INFINITY, k), i16::MAX);
    }
    // half power: -3.0103 dB
    assert_eq!((level_of(0.5, -2), level_of(0.5, -1), level_of(0.5, 0)), (-301, -30, -3));
    assert_eq!(
        (level_of(1e-40, -2), level_of(1e-40, -1)),
        (i16::MIN, -4000),
        "-400 dB is past 0.01 dB steps' range"
    );
    assert_eq!((level_of(f32::MAX, -2), level_of(f32::MAX, -1)), (i16::MAX, 3853), "385.3 dB");
}

/// The spectrogram with `settings` of the input `input` writes, in a new project file at `path`: its run, its track
/// definition and the bytes it grew the file by.
fn spectrogram(path: &Path, settings: Settings, input: fn(&ProjectFile) -> (RunId, TrackId)) -> (RunId, TrackDefOwned, u64) {
    let project = ProjectFile::create(path, ProjectOptions::deterministic()).expect("project");
    let (run, track) = input(&project);
    let before = std::fs::metadata(path).expect("the project file").len();
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(track);
    let mut p = Producer::begin(&project, run, chain, track, settings, RunOptions::deterministic(), threads(2)).expect("producer");
    p.catch_up(chain).expect("caught up");
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    project.close().expect("project closed");
    (run, def, std::fs::metadata(path).expect("the project file").len() - before)
}

/// The two stretches of [write_input].
fn stretches(project: &ProjectFile) -> (RunId, TrackId) {
    let (mut w, mut s, input) = write_input(project);
    s.push_samples(&input.values[0]).expect("first stretch");
    s.gap(Tick(RESTART)).expect("gap");
    s.push_samples(&input.values[1]).expect("second stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    (input.id, input.track)
}

#[test]
fn each_cell_of_a_level_grid_is_the_level_of_the_power_grids_cell() {
    let root = tempfile::tempdir().expect("scratch");
    let power = Settings { precision: Precision::Power, ..Settings::stft(64, 32) };
    let path = root.path().join("power.wwt");
    let (power_run, def, _) = spectrogram(&path, power, stretches);
    let TrackKindOwned::Series(g) = &def.kind else {
        unreachable!("a grid")
    };
    assert!(!g.axes[0].downsample, "no space overviews by default");
    const { assert!(64 < TILES_ACROSS_DEFAULT, "an FFT of 64 under the tiles across") };
    assert_eq!(g.axes[0].tile_extent.0, 1, "the default tiles: one bin each");
    let (powers, _) = read_cells(&path, &def, 64);
    let steps = (FIRST as u64 - 64) / 32 + 1 + (SECOND as u64 - 64) / 32 + 1;
    assert_eq!(powers.len() as u64, steps * 64, "every cell once");
    for (precision, k) in LEVELS {
        let path = root.path().join(format!("{precision:?}.wwt"));
        let (run, def, _) = spectrogram(&path, Settings { precision, ..power }, stretches);
        assert_ne!(run, power_run, "another precision is another run");
        let TrackKindOwned::Series(g) = &def.kind else {
            unreachable!("a grid")
        };
        assert_eq!(g.scale, Magnitude::pow10(k), "a value is a step");
        let items = ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::I16), unit: Some(db_unit()) };
        assert_eq!(def.items, items, "levels in dB");
        let written = RunReader::open(&path, run, ReadMode::Prefix).expect("the result read");
        let undefined = eventfull_follow::undefined_types(written.chain_of(eventfull_store::describe::track_def_id(&def)).described());
        assert!(undefined.is_empty(), "the file holds no definition of {undefined:?}");
        let (levels, _) = read_cells_of::<i16>(&path, &def, 64, Element::I16);
        assert_eq!(levels.len(), powers.len(), "{precision:?}: every cell once");
        for (at, p) in &powers {
            assert_eq!(levels.get(at), Some(&level_of(*p, k)), "{precision:?}: step and bin {at:?}");
        }
    }
}

/// Time steps of the noise the size test reads: FFT 4096 a step of 1024, 2049 bins of a real input.
const NOISE_STEPS: u64 = 1536;

/// White noise of 14 bits, a real input of [NOISE_STEPS] time steps.
fn noise(project: &ProjectFile) -> (RunId, TrackId) {
    let mut w = RunWriter::begin_in(project, &record("mic"), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = TrackDefOwned {
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::I16), unit: None },
        ..iq_def(c)
    };
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("series");
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let noise: Vec<i16> = (0..(NOISE_STEPS - 1) * 1024 + 4096)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 50) as i16
        })
        .collect();
    s.push_samples(&noise).expect("noise");
    let input = (w.id(), eventfull_store::describe::track_def_id(&def));
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    input
}

#[test]
fn a_time_step_of_noise_takes_a_fraction_of_the_power_grids_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let compact = Settings::stft(4096, 3072);
    let full = Settings {
        precision: Precision::Power,
        overviews: true,
        tile_bins: 4,
        ..compact
    };
    let sizes: Vec<(&str, f64)> = [
        ("power, overviews, tiles of 4", full),
        ("power", Settings { precision: Precision::Power, ..compact }),
        ("0.01 dB", Settings { precision: Precision::CentiDecibels, ..compact }),
        ("0.1 dB", compact),
        ("1 dB", Settings { precision: Precision::Decibels, ..compact }),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, settings))| {
        let (_, _, grown) = spectrogram(&root.path().join(format!("{i}.wwt")), settings, noise);
        (name, grown as f64 / NOISE_STEPS as f64)
    })
    .collect();
    let table = sizes.iter().fold(String::new(), |t, (n, b)| t + &format!("{n}: {b:.0} bytes a step\n"));
    let [full, power, centi, deci, db] = [0, 1, 2, 3, 4].map(|i| sizes[i].1);
    assert!(deci <= 3_000.0, "the default form takes at most 3 KB a step:\n{table}");
    assert!(full >= 8.0 * deci, "a ninth of the full form's bytes or less:\n{table}");
    assert!(full > power && power > centi && centi > deci && deci > db, "each coarser form smaller:\n{table}");
}
