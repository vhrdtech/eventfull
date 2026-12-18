//! The result's identity is a function of its input's and its instance: the spectrograms of two tracks of one label
//! are two tracks, a rerun over the same track is the same track, two instances over one track are two tracks.

use eventfull_spectrogram::{EngineKind, FrequencyAxis, Precision, Settings, WindowKind, grid_def};
use eventfull_store::describe::track_def_id;
use exact_units::Ratio64;
use shrink_wrap::prelude::*;
use ww_tape::{DimensionOwned, TrackDefOwned};

use crate::iq_def;

/// The result track's id of the spectrogram of `input`.
fn result_of(input: &TrackDefOwned) -> eventfull_core::TrackId {
    instance_of(input, 0)
}

/// The result track's id of the spectrogram `instance` of `input`.
fn instance_of(input: &TrackDefOwned, instance: u32) -> eventfull_core::TrackId {
    let settings = Settings { instance, ..Settings::stft(256, 128) };
    let rate = Ratio64::int(1_000_000).expect("positive");
    let axis = FrequencyAxis::of(&settings, rate, true).expect("an axis");
    track_def_id(&grid_def(input, 1, 1, &axis, &settings, Ratio64::int(128_000).expect("positive")))
}

/// `iq_def` with its dimension `input` set to `value`.
fn iq_of(value: &str) -> TrackDefOwned {
    TrackDefOwned {
        dimensions: vec![DimensionOwned { name: "input".into(), value: value.into() }],
        ..iq_def(1)
    }
}

#[test]
fn two_inputs_of_one_label_have_two_results() {
    let (rx, tx) = (iq_of("rx"), iq_of("tx"));
    assert_eq!(rx.label, tx.label, "one label");
    assert_ne!(result_of(&rx), result_of(&tx), "one result track per input");
    let other_key = TrackDefOwned { key: ww_tape::TrackKey(0x1b), ..iq_of("rx") };
    assert_ne!(result_of(&rx), result_of(&other_key), "the input's key tells inputs apart too");
    assert_eq!(result_of(&rx), result_of(&iq_of("rx")), "a rerun over the same input is the same track");
}

#[test]
fn a_relabelled_input_keeps_its_result() {
    let renamed = TrackDefOwned { label: "iq renamed".into(), ..iq_of("rx") };
    assert_eq!(result_of(&iq_of("rx")), result_of(&renamed), "the label names the result, never tells it apart");
}

#[test]
fn two_instances_over_one_input_are_two_tracks() {
    let rx = iq_of("rx");
    assert_ne!(instance_of(&rx, 0), instance_of(&rx, 1), "a second spectrogram is a track of its own");
    assert_eq!(instance_of(&rx, 1), instance_of(&rx, 1), "a rerun of an instance is the same track");
}

/// [Settings] as recorded before it had an instance.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy))]
struct SettingsBefore {
    fft: u32,
    window: WindowKind,
    step: u32,
    overlap: u32,
    tile_bins: u32,
    channel: u32,
    engine: EngineKind,
    precision: Precision,
    overviews: bool,
}

#[test]
fn a_record_from_before_instances_reads_as_the_first() {
    let now = Settings::stft(1024, 768);
    let before = SettingsBefore {
        fft: now.fft,
        window: now.window,
        step: now.step,
        overlap: now.overlap,
        tile_bins: now.tile_bins,
        channel: now.channel,
        engine: now.engine,
        precision: now.precision,
        overviews: now.overviews,
    };
    let bytes = before.to_ww_bytes_owned().expect("encoded");
    let read = Settings::from_ww_bytes_owned(&bytes).expect("read by the settings of now");
    assert_eq!(read, now, "instance 0, the rest as recorded");
}
