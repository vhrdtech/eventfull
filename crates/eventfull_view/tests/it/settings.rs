//! The settings of every producer's run, read back from the project file alone by name, doc text and unit (CORE-216).

use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_rate::EventsProducer;
use eventfull_samples::frames;
use eventfull_store::{CloseAs, Described, ReadMode, RunOptions, RunReader, SeriesChain, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use eventfull_view::decode::{DecoderKind, Decoders, Tooltip};
use exact_units::{Magnitude, Nanos, Ratio64};
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_self::{FieldsOwned, TypeOwned};
use ww_tape::{Element, ElementDesc, ItemsOwned, TrackDefOwned, TrackKindOwned, TypedItemOwned};
use ww_version::WireVersion;

use crate::heatmap_levels::record;

/// A producer's run and what its settings read as.
struct Made {
    krate: &'static str,
    run: RunId,
    /// Some fields by name, each with its value and unit
    rows: &'static [(&'static str, &'static str)],
    /// A field and how its doc text begins
    doc: (&'static str, &'static str),
}

/// A closed run of 4096 samples of two i16 channels, a sample a microsecond.
pub(crate) fn write_stereo(store: &Store) -> (RunId, TrackId) {
    let mut w = store.begin_run(&record("adc"), RunOptions::deterministic()).expect("a run");
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
    let def = TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0xadc),
        clock: ww_tape::ClockNum::new(w.add_clock(&clock.expect("a clock")).expect("added")),
        dimensions: Vec::new(),
        items: ItemsOwned::Numbers { element: ElementDesc::of(Element::I16), unit: None },
        label: "adc".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(2),
            period: Ratio64::int(1_000).expect("positive"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    };
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("a series");
    s.push_samples(&[0_i16; 8192]).expect("samples");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    (run, eventfull_store::describe::track_def_id(&def))
}

/// A run of events producer `P` over the frames, with `settings`.
fn events_run<P: EventsProducer>(store: &Store, (path, input): (&Path, &frames::FramesInput), settings: &P::Settings) -> RunId
where
    P::Error: core::fmt::Debug,
{
    let reader = RunReader::open(path, input.id, ReadMode::Prefix).expect("the frames");
    let input = (input.id, reader.chain_of(input.track), input.track);
    let p = P::begin(store, input, settings, RunOptions::deterministic(), &no_resolve).expect("a producer");
    let run = p.run().id();
    p.finish().expect("closed");
    run
}

/// A run of every built-in producer in the project at `path`, its store closed.
fn a_run_of_every_producer(path: &Path) -> Vec<Made> {
    let (store, input) = frames::closed(path).expect("the frames");
    let (stereo, track) = write_stereo(&store);
    let reader = RunReader::open(path, stereo, ReadMode::Prefix).expect("the series");
    let chain = reader.chain_of(track);
    let options = RunOptions::deterministic;
    let filter = || eventfull_field::FilterOwned { field: "level".into(), above: Some(2.5), below: None };
    let span = TickSpan::new(Tick(0), Tick(4_096_000)).expect("a span");
    let window = || (Nanos::new(4_000_000), Nanos::new(2_000_000));

    let bursts = eventfull_bursts::Producer::begin(&store, stereo, chain, track, eventfull_bursts::Settings::default(), options());
    let bursts = bursts.expect("the bursts");
    let bursts_run = bursts.run().id();
    bursts.finish().expect("closed");
    let settings = eventfull_series_op::SettingsOwned {
        label: Some("left".into()),
        ..eventfull_series_op::SettingsOwned::channel(1)
    };
    let op = eventfull_series_op::Producer::begin(&store, &[(stereo, chain, track)], &settings, options()).expect("the channel");
    let op_run = op.run().id();
    op.finish().expect("closed");
    let settings = eventfull_spectrogram::Settings {
        span: Some(span),
        ..eventfull_spectrogram::Settings::stft(256, 128)
    };
    let threads = eventfull_spectrogram::Threads::new(1).expect("no pool");
    let spectrogram = eventfull_spectrogram::Producer::begin_on(&store, stereo, chain, track, settings, options(), threads);
    let spectrogram = spectrogram.expect("the spectrogram");
    let spectrogram_run = spectrogram.run().id();
    spectrogram.finish().expect("closed");

    let (width, step) = window();
    let rate = eventfull_rate::SettingsOwned {
        filter: Some(filter()),
        ..eventfull_rate::SettingsOwned::every(width, step)
    };
    let histogram = eventfull_histogram::SettingsOwned::of("id.Standard", (0x0f0, 4, 16), window());
    let filtered = eventfull_filter::SettingsOwned {
        label: Some("loud".into()),
        ..eventfull_filter::SettingsOwned::of(filter())
    };
    let frames = (path, &input);
    let made = vec![
        Made {
            krate: "eventfull_bursts",
            run: bursts_run,
            rows: &[("short", "250 µs"), ("level.on", "−70.0 dB"), ("fft", "256")],
            doc: ("gap", "How long the envelope stays under a criterion's `off` before a burst ends"),
        },
        Made {
            krate: "eventfull_series_op",
            run: op_run,
            rows: &[("op", "Channel"), ("op.0", "1"), ("label", "\"left\"")],
            doc: ("op", "What the result's samples are made of."),
        },
        Made {
            krate: "eventfull_spectrogram",
            run: spectrogram_run,
            rows: &[("fft", "256"), ("window", "Hann"), ("span.end.0", "4\u{2009}096\u{2009}000")],
            doc: ("step", "Input samples a time step of the result moves on."),
        },
        Made {
            krate: "eventfull_rate",
            run: events_run::<eventfull_rate::Producer>(&store, frames, &rate),
            rows: &[("window", "4.000 ms"), ("filter.field", "\"level\""), ("filter.above", "2.5")],
            doc: ("window", "The width of a window."),
        },
        Made {
            krate: "eventfull_histogram",
            run: events_run::<eventfull_histogram::Producer>(&store, frames, &histogram),
            rows: &[("step", "2.000 ms"), ("field", "\"id.Standard\""), ("bins", "16")],
            doc: ("width", "The width of a bin, in units of `scale`: 1 and up."),
        },
        Made {
            krate: "eventfull_filter",
            run: events_run::<eventfull_filter::Producer>(&store, frames, &filtered),
            rows: &[("filter.above", "2.5"), ("label", "\"loud\"")],
            doc: ("filter", "The items whose field passes are kept."),
        },
    ];
    store.close().expect("store closed");
    made
}

/// The settings of run `run` in the project at `path`, with what the file describes of the run.
fn settings_of(path: &Path, run: RunId) -> (TypedItemOwned, Described) {
    let described = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens").events.described().clone();
    let settings = described.run.as_ref().and_then(|r| r.settings.clone()).expect("the run's settings");
    (settings, described)
}

/// The rows of `settings` by the bundles of its file, each its name with its value and unit; None where
/// its type is not known.
fn rows(settings: &TypedItemOwned, described: &Described) -> Option<Vec<(String, String)>> {
    let decoder = Decoders::default().for_described_track(&ItemsOwned::ShrinkWrap(settings.ty.clone()), described);
    if decoder.kind() != DecoderKind::Fields {
        return None;
    }
    let mut out = Tooltip::default();
    out.item(0);
    decoder.tooltip(&settings.value, 0, &mut out);
    let item = out.items().next().expect("the settings");
    Some(
        item.rows()
            .map(|r| (r.name.to_owned(), format!("{} {}", r.value, r.unit).trim_end().to_owned()))
            .collect(),
    )
}

/// The fields of the type of `settings` and the doc text of each, by the bundle of its file.
fn docs(settings: &TypedItemOwned, described: &Described) -> Vec<(String, String)> {
    let bundle = described.bundles.get(&settings.ty.bundle).expect("the file holds the settings' bundle");
    let bundle = Decoders::decode_bundle(bundle).expect("a bundle");
    let index = ww_self::inline::find_type(&bundle, &settings.ty.krate, &settings.ty.path).expect("the settings' type");
    let ty = TypeOwned::OutOfLine { type_idx: UNib32(index) };
    assert!(ww_self::inline::skipped_reached(&ty, &bundle).is_none(), "every definition is in the file");
    let Some(ww_self::TypeLocationOwned::InLine { ty: TypeOwned::Struct(s), .. }) = bundle.types.get(index as usize) else {
        panic!("{} is a struct", settings.ty.path)
    };
    let FieldsOwned::Named(fields) = &s.fields else {
        panic!("named fields")
    };
    fields.iter().map(|f| (f.ident.clone().expect("a name"), f.docs.join(" "))).collect()
}

#[test]
fn every_producers_settings_read_back_from_the_file_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    for made in a_run_of_every_producer(&path) {
        let krate = made.krate;
        let (settings, described) = settings_of(&path, made.run);
        assert_eq!((settings.ty.krate.crate_id.as_str(), settings.ty.path.as_str()), (krate, "Settings"));
        assert_eq!(settings.ty.wire, Some(WireVersion::new(1, 0)), "{krate}: the settings' wire version");
        let read = rows(&settings, &described).unwrap_or_else(|| panic!("{krate}: the settings' type is not known"));
        for (name, value) in made.rows {
            let found = read.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
            assert_eq!(found, Some(*value), "{krate}: {name} of {read:?}");
        }
        let docs = docs(&settings, &described);
        assert!(docs.iter().all(|(_, doc)| !doc.is_empty()), "{krate}: a text for each field: {docs:?}");
        let (name, text) = made.doc;
        assert!(
            docs.iter().any(|(n, doc)| n == name && doc.starts_with(text)),
            "{krate}: the text of {name}: {docs:?}"
        );
    }
}

/// A file of 0.130 and before: the settings name their type by crate and path alone.
#[test]
fn a_run_without_its_settings_type_still_opens() {
    let root = tempfile::tempdir().expect("scratch");
    let now = root.path().join("now.wwt");
    let bursts = a_run_of_every_producer(&now).into_iter().find(|m| m.krate == "eventfull_bursts").expect("its run");
    let mut old = settings_of(&now, bursts.run).1.run.expect("its record");
    let ty = &mut old.settings.as_mut().expect("its settings").ty;
    (ty.bundle, ty.wire) = (Vec::new(), None);
    old.inputs.clear();

    let path = root.path().join("old.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a store");
    let mut w = store.begin_run(&old, RunOptions::deterministic()).expect("a run");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("store closed");

    let (settings, described) = settings_of(&path, run);
    assert_eq!(described.run.as_ref(), Some(&old), "the record as written");
    assert_eq!(rows(&settings, &described), None, "a type nobody knows");
}
