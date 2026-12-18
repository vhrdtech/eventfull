//! The result's identity is a function of its input's: the spectrograms of two tracks of one label are two tracks, a
//! rerun over the same track is the same track.

use eventfull_spectrogram::{FrequencyAxis, Settings, grid_def};
use eventfull_store::describe::track_def_id;
use exact_units::Ratio64;
use ww_tape::{DimensionOwned, TrackDefOwned};

use crate::iq_def;

/// The result track's id of the spectrogram of `input`.
fn result_of(input: &TrackDefOwned) -> eventfull_core::TrackId {
    let settings = Settings::stft(256, 128);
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
