use eventfull_audio_in::Container;
use eventfull_audio_in::Format;
use eventfull_audio_record::{RecordError, Recorder, RecorderOptions, Recording};
use eventfull_core::ItemsOwned;
use eventfull_store::RunOptions;
use exact_units::Magnitude;
use ww_tape::{Element, ElementDesc, TrackKindOwned};

use super::{assert_holds, device, memory, open, record};

/// The element and the scale's power of two of `format`'s track, its recording checked to hold what was delivered.
fn stored(format: Format) -> (ElementDesc, Magnitude) {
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
        (ItemsOwned::Numbers { element, .. }, TrackKindOwned::Series(grid)) => (*element, grid.scale),
        other => panic!("not a series of numbers: {other:?}"),
    }
}

fn two_to(power: i8) -> Magnitude {
    Magnitude::new(1, 1, 0, power, 0)
}

#[test]
fn every_container_is_stored_as_delivered() {
    assert_eq!(
        stored(Format::int(96_000, 2, Container::bounded(32), 24)),
        (ElementDesc::of(Element::I32), two_to(-31))
    );
    assert_eq!(
        stored(Format::int(44_100, 1, Container::bounded(16), 16)),
        (ElementDesc::of(Element::I16), two_to(-15))
    );
    assert_eq!(
        stored(Format::int(48_000, 6, Container::bounded(24), 24)),
        (ElementDesc::of(Element::I32), two_to(-31))
    );
    assert_eq!(
        stored(Format::float(192_000, 2, Container::bounded(32))),
        (ElementDesc::of(Element::F32), Magnitude::ONE)
    );
    assert_eq!(
        stored(Format::float(48_000, 2, Container::bounded(64))),
        (ElementDesc::of(Element::F64), Magnitude::ONE)
    );
    assert_eq!(stored(Format::int(8_000, 1, Container::bounded(8), 8)), (ElementDesc::of(Element::I8), two_to(-7)));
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
