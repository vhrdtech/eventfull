//! Raw samples with SigMF, over recordings in a store.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod python;

use std::ops::ControlFlow;
use std::path::PathBuf;

use eventfull_export_host::{BlockSource, ExportError, Exporter, targets};
use eventfull_export_iq::Iq;
use eventfull_export_module::Module;
use eventfull_export_module::api::{ExportErrorOwned, LossKind, Parts, Place, Scale, ShapeOwned, Stored};
use eventfull_export_module::feed::SampleValues;
use eventfull_export_testkit::{StoredTrack, Take, check_blocks, order};
use futures_lite::future::block_on;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha512};
use wire_weaver::CallContext;
use ww_tape::Magnitude;

fn module() -> Module {
    Module::new("tech.vhrd.sigmf", "Raw IQ", "1.0.0", "MIT").block_format(Iq)
}

/// The files of `track` in a folder of their own: the samples, the description and where they are.
struct Written {
    data: Vec<u8>,
    meta: Value,
    files: Vec<PathBuf>,
    folder: tempfile::TempDir,
}

fn export(track: &StoredTrack) -> Result<Written, ExportError> {
    let (module, cx) = (module(), CallContext::local());
    let exporter = Exporter::new(&module, &cx).over_blocks(&module);
    let order = order(&module, "sigmf", "Bench: \"1\"");
    let mut sources: [Box<dyn BlockSource>; 1] = [Box::new(track.clone())];
    let folder = tempfile::tempdir().unwrap();
    let verdict = block_on(exporter.check(&order, &sources))?;
    let files = targets(&folder.path().join("take 1.sigmf-data"), &verdict);
    block_on(exporter.export(&order, &mut sources, &files, &|_| ControlFlow::Continue(())))?;
    let read = |n: usize| std::fs::read(&files[n]).unwrap();
    Ok(Written {
        data: read(0),
        meta: serde_json::from_slice(&read(1)).unwrap(),
        files,
        folder,
    })
}

fn written(track: &StoredTrack) -> Written {
    export(track).unwrap_or_else(|e| panic!("{e}"))
}

/// Four stretches in two runs at 1 MS/s, two frames missing twice and one between the runs.
fn gaps() -> Take {
    let iq = |from: i16, count: i16| SampleValues::from((from..from + count).flat_map(|n| [n, -n]).collect::<Vec<i16>>());
    let at = |frame: i64| 5_000 + frame * 1000;
    Take {
        chunk: 2,
        runs: vec![
            vec![(at(0), iq(1, 5)), (at(7), iq(6, 3))],
            vec![(at(11), iq(9, 4)), (at(17), iq(13, 1))],
        ],
        ..Take::of(Parts::Iq, 1, 1_000_000, Vec::<i16>::new())
    }
}

fn bytes(numbers: impl IntoIterator<Item = i16>) -> Vec<u8> {
    numbers.into_iter().flat_map(i16::to_le_bytes).collect()
}

#[test]
fn the_module_keeps_the_contract() {
    check_blocks(&module());
}

#[test]
fn samples_go_out_as_recorded_with_what_they_are() {
    let of = |parts, values: SampleValues| written(&Take::of(parts, 1, 2_000_000, values).in_memory());
    for (values, bytes, iq, real) in [
        (vec![1_i8, -2, 3, -4].into(), vec![1, 254, 3, 252], "ci8", "ri8"),
        (vec![1_i16, -2].into(), vec![1, 0, 254, 255], "ci16_le", "ri16_le"),
        (vec![1.5_f32, -2.0].into(), vec![0, 0, 192, 63, 0, 0, 0, 192], "cf32_le", "rf32_le"),
    ] {
        let values: SampleValues = values;
        for (parts, datatype) in [(Parts::Iq, iq), (Parts::Real, real)] {
            let Written { data, meta, .. } = of(parts, values.clone());
            assert_eq!(data, bytes, "{datatype}");
            assert_eq!(meta["global"]["core:datatype"], datatype);
            assert_eq!(meta["global"]["core:sample_rate"], json!(2_000_000));
        }
    }
}

#[test]
fn the_description_names_the_version_the_hash_and_the_origin() {
    let Written { data, meta, files, .. } = written(&gaps().in_memory());
    let names: Vec<_> = files.iter().map(|file| file.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(names, ["take 1.sigmf-data", "take 1.sigmf-meta"], "one name for both, as SigMF asks");
    let global = &meta["global"];
    assert_eq!(global["core:version"], "1.2.6");
    assert_eq!(global["core:num_channels"], 1);
    let hash: String = Sha512::digest(&data).iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(global["core:sha512"], hash);
    assert_eq!(global["core:recorder"], "eventfull_export_testkit");
    assert_eq!(global["core:description"], "Bench: \"1\"\nAntenna 1\nBench radio\nChannel 0: CH0");
    assert_eq!(meta["annotations"], json!([]));
}

#[test]
fn each_unbroken_stretch_is_a_capture() {
    let Written { data, meta, .. } = written(&gaps().in_memory());
    assert_eq!(data, bytes((1..14).flat_map(|n| [n, -n])), "missing frames are left out, not filled");
    let capture = |start: u64, frame: u64, time: &str| json!({"core:sample_start": start, "core:global_index": frame, "core:datetime": format!("2025-11-15T09:46:40.{time}Z")});
    let captures = [
        capture(0, 0, "000005"),
        capture(5, 7, "000012"),
        capture(8, 11, "000016"),
        capture(12, 17, "000022"),
    ];
    assert_eq!(meta["captures"], json!(captures));
}

#[test]
fn a_chosen_span_of_several_runs_and_a_channel_are_cut_out() {
    // two channels, of which the second is wanted: 10n and its negative
    let pairs =
        |from: i16, count: i16| SampleValues::from((from..from + count).flat_map(|n| [n, -n, 10 * n, -10 * n]).collect::<Vec<i16>>());
    let take = Take {
        chunk: 3,
        runs: vec![vec![(0, pairs(1, 8))], vec![(10_000, pairs(9, 8))]],
        ..Take::of(Parts::Iq, 2, 1_000_000, Vec::<i16>::new())
    };
    let mut track = take.in_memory();
    let (frames, missing, channels, recorded) = track.shape();
    channels.remove(0);
    recorded.picked.remove(0);
    // frames 4 to 13 of the recording, of which 8 and 9 lie between the runs
    (recorded.inputs[0].first_item, recorded.inputs[1].end_item) = (4, 3);
    (*frames, *missing) = (Some(9), Some(2));
    let ShapeOwned::SampleBlocks { first, .. } = &mut track.track.shape else {
        panic!()
    };
    *first = 4000;
    let Written { data, meta, .. } = written(&track);
    assert_eq!(data, bytes((5..12).flat_map(|n| [10 * n, -10 * n])));
    assert_eq!(meta["captures"][1]["core:sample_start"], 4);
    assert_eq!(meta["captures"][1]["core:global_index"], 6);
}

#[test]
fn a_run_on_a_shifted_clock_keeps_its_place() {
    let mut track = gaps().in_memory();
    let (frames, missing, _, recorded) = track.shape();
    recorded.inputs[1].shift = 3000;
    (*frames, *missing) = (frames.map(|n| n + 3), missing.map(|n| n + 3));
    assert_eq!(written(&track).meta["captures"][2]["core:global_index"], 14);
}

#[test]
fn what_the_file_does_not_keep_is_said_before() {
    let mut track = gaps().in_memory();
    let channel = &mut track.shape().2[0];
    channel.scale = Some(Scale { factor_num: 1, factor_den: 1000, offset_num: 0, offset_den: 1 });
    "V".clone_into(&mut channel.unit);
    let ShapeOwned::SampleBlocks { rate, .. } = &mut track.track.shape else {
        panic!()
    };
    rate.den = 3;
    let module = module();
    let sources: [Box<dyn BlockSource>; 1] = [Box::new(track)];
    let cx = CallContext::local();
    let exporter = Exporter::new(&module, &cx).over_blocks(&module);
    let verdict = block_on(exporter.check(&order(&module, "sigmf", ""), &sources)).unwrap();
    let losses: Vec<_> = verdict.losses.iter().map(|loss| (loss.place, loss.kind)).collect();
    let part = Place::Part { track: 0, part: 0 };
    assert_eq!(
        losses,
        [
            (Place::Track(0), LossKind::Rounded),
            (part, LossKind::NotHeld),
            (part, LossKind::NotHeld)
        ]
    );
}

#[test]
fn a_scale_for_each_run_goes_out_as_floats() {
    let mut track = Take {
        scales: vec![Magnitude::pow10(-3), Magnitude::pow10(-6)],
        ..gaps()
    }
    .in_memory();
    let ShapeOwned::SampleBlocks { stored, recorded, .. } = &mut track.track.shape else {
        panic!()
    };
    (*stored, recorded.is_scaled) = (Stored::F64, true);
    let Written { data, meta, .. } = written(&track);
    let values: Vec<f64> = data.as_chunks().0.iter().map(|bytes| f64::from_le_bytes(*bytes)).collect();
    assert_eq!(meta["global"]["core:datatype"], "cf64_le");
    let near = |got: f64, want: f64| (got - want).abs() < want.abs() * 1e-12;
    assert!(near(values[2], 2e-3) && near(values[16], 9e-6), "{values:?}");
}

#[test]
fn integers_of_64_bits_are_refused_with_a_reason() {
    let track = Take::of(Parts::Real, 1, 1000, vec![1_i64, 2]).in_memory();
    let answered = export(&track).map(|_| ());
    let Err(ExportError::Module(ExportErrorOwned::Unfit { reason, .. })) = answered else {
        panic!("{answered:?}")
    };
    assert!(reason.contains("64-bit"), "{reason}");
}
