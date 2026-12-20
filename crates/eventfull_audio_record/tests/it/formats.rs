use eventfull_audio_in::Container;
use eventfull_audio_in::{Format, SampleKind};
use eventfull_audio_record::{RecordError, Recorder, RecorderOptions, Recording};
use eventfull_core::ItemsOwned;
use eventfull_store::RunOptions;
use exact_units::Magnitude;
use ww_tape::{DimensionOwned, Element, ElementDesc, TrackKindOwned};

use super::{assert_holds, device, memory, open, record};

/// The element, the scale and the dimensions of `format`'s track, its recording checked to hold what was delivered.
fn stored(format: Format) -> (ElementDesc, Magnitude, Vec<DimensionOwned>) {
    let mut endpoint = device(7, &[]);
    endpoint.formats = vec![format];
    let store = memory();
    let (run, delivered) = record(&store, endpoint, format);
    let recording = Recording::open(&store, run).expect("opens");
    assert_eq!(recording.source().stream.format, format);
    assert_holds(&recording, &delivered);
    let described = store.described(run).expect("described");
    let def = described.tracks.values().find(|d| d.label == "Sound").expect("the sound track");
    match (&def.items, &def.kind) {
        (ItemsOwned::Numbers { element, .. }, TrackKindOwned::Series(grid)) => (*element, grid.scale, def.dimensions.clone()),
        other => panic!("not a series of numbers: {other:?}"),
    }
}

fn two_to(power: i8) -> Magnitude {
    Magnitude::new(1, 1, 0, power, 0)
}

#[test]
fn every_format_is_stored_as_its_valid_bits_and_read_back_as_delivered() {
    let cases = [
        (Format::int(96_000, 2, Container::bounded(32), 24), Element::I32, two_to(-23)),
        (Format::int(44_100, 1, Container::bounded(16), 16), Element::I16, two_to(-15)),
        (Format::int(48_000, 6, Container::bounded(24), 24), Element::I32, two_to(-23)),
        (Format::int(48_000, 2, Container::bounded(32), 32), Element::I32, two_to(-31)),
        (Format::int(48_000, 2, Container::bounded(32), 16), Element::I16, two_to(-15)),
        (Format::int(8_000, 1, Container::bounded(8), 8), Element::I8, two_to(-7)),
        (Format::float(192_000, 2, Container::bounded(32)), Element::F32, Magnitude::ONE),
        (Format::float(48_000, 2, Container::bounded(64)), Element::F64, Magnitude::ONE),
    ];
    for (format, element, scale) in cases {
        let (stored_element, stored_scale, dimensions) = stored(format);
        assert_eq!((stored_element, stored_scale), (ElementDesc::of(element), scale), "{format}");
        let named: Vec<&str> = dimensions.iter().map(|d| d.name.as_str()).collect();
        let values: Vec<&str> = dimensions.iter().map(|d| d.value.as_str()).collect();
        match format.kind {
            SampleKind::Int => {
                assert_eq!(named, ["container", "endpoint", "valid"], "{format}");
                let bits = [format.container.get().to_string(), format.valid.get().to_string()];
                assert_eq!([values.first(), values.get(2)], [Some(&bits[0].as_str()), Some(&bits[1].as_str())], "{format}");
            }
            _ => assert_eq!(named, ["endpoint"], "a float names its endpoint alone: {format}"),
        }
    }
}

#[test]
fn a_container_no_track_holds_is_refused_and_leaves_no_run() {
    let format = Format::int(48_000, 2, Container::bounded(64), 64);
    let mut endpoint = device(1, &[]);
    endpoint.formats = vec![format];
    let (_stream, source) = open(endpoint, format);
    let store = memory();
    let refused = Recorder::begin(&store, &source, RecorderOptions::new(RunOptions::deterministic(), 1)).expect_err("refused");
    assert!(matches!(refused, RecordError::Format { .. }), "{refused}");
    assert_eq!(Recording::list(&store).expect("lists"), []);
    assert!(store.project().state().runs.is_empty());
}
