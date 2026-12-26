//! The producer over a store: the edges of a signal of known timing, over a gap and a change of scale, of bits, whole,
//! live and over a span; the inputs and settings it refuses.

use std::path::Path;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_edges::{Direction, Edge, Error, Producer, Settings, SettingsError};
use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// 48 kHz on a clock of nanoseconds: a sample lies between two ticks.
const PERIOD: (u64, u64) = (62_500, 3);
const START: i64 = 3_000;
/// The second stretch starts here, past a gap.
const RESTART: i64 = 1_000_000_000_000;
const SAMPLES: usize = 4_800;

fn period() -> f64 {
    PERIOD.0 as f64 / PERIOD.1 as f64
}

fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

fn record(name: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("test".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn series_def(clock: u32, element: ElementDesc, scale: Magnitude) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x1a),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "input".into(), value: "probe".into() }],
        items: ww_tape::ItemsOwned::Numbers { element, unit: None },
        label: "line".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::new(PERIOD.0, PERIOD.1).expect("positive"),
            scale,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

struct Input {
    run: StoreWriter,
    series: SeriesWriter,
    id: RunId,
    track: TrackId,
}

fn begin_input(store: &Store, element: ElementDesc, scale: Magnitude) -> Input {
    let mut run = store.begin_run(&record("probe"), RunOptions::deterministic()).expect("input run");
    let c = run.add_clock(&clock()).expect("clock");
    let def = series_def(c, element, scale);
    let series = run.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let (id, track) = (run.id(), eventfull_store::describe::track_def_id(&def));
    Input { run, series, id, track }
}

impl Input {
    fn close(mut self) -> (RunId, TrackId) {
        drop(self.series);
        self.run.close(CloseAs::Closed).expect("input closed");
        (self.id, self.track)
    }
}

/// Edges in samples from the first one: 20 samples apart, each off by its own part of a sample.
fn edges() -> Vec<f64> {
    (1..200u32).map(|k| f64::from(k) * 20.0 + f64::from(k * 37 % 101) / 101.0 - 0.5).collect()
}

/// A signal from -1 to 1 whose straight slopes, 4 samples long, are 0 at [edges], the first one rising.
fn signal(edges: &[f64]) -> Vec<f64> {
    let value = |i: usize| {
        let at = i as f64;
        let k = edges.partition_point(|e| *e <= at);
        let near = [k.checked_sub(1), Some(k)].into_iter().flatten().filter_map(|k| Some((k, *edges.get(k)?)));
        let (k, edge) = near.min_by(|a, b| (a.1 - at).abs().total_cmp(&(b.1 - at).abs())).expect("an edge");
        let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
        sign * ((at - edge) / 2.0).clamp(-1.0, 1.0)
    };
    (0..SAMPLES).map(value).collect()
}

/// Runs the producer over all of a closed input and gives its edges.
fn edges_of(store: &Store, path: &Path, (run, track): (RunId, TrackId), settings: Settings) -> Vec<(i64, Edge)> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(track);
    let mut p = Producer::begin(store, (run, chain, track), settings, RunOptions::deterministic()).expect("producer");
    assert_eq!(p.catch_up(chain).expect("caught up").lag(), 0);
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    let undefined = eventfull_follow::undefined_types(&store.described(run).expect("described"));
    assert!(undefined.is_empty(), "the result's file alone says what its items are: {undefined:?}");
    store.project().flush().expect("placed");
    read_back(path, run, &def)
}

fn read_back(path: &Path, run: RunId, def: &TrackDefOwned) -> Vec<(i64, Edge)> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("result read");
    let track = eventfull_store::describe::track_def_id(def);
    let items = reader.chain_of(track).items(track, None).expect("items");
    assert!(items.stopped.is_none());
    let edge = |payload: &[u8]| Edge::from_ww_bytes(payload).expect("an edge");
    items.items.iter().map(|i| (i.start, edge(&i.payload))).collect()
}

/// Ticks of an edge from tick `from` on.
fn after((tick, edge): &(i64, Edge), from: i64) -> f64 {
    (tick - from) as f64 + f64::from(edge.rest.get())
}

#[test]
fn edges_are_found_finer_than_a_tick_over_a_gap_and_another_scale() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut input = begin_input(&store, ElementDesc::of(Element::F64), Magnitude::ONE);
    let (known, values) = (edges(), signal(&edges()));
    // the level is at 3 V on a signal of 1 V to 5 V
    let volts: Vec<f64> = values.iter().map(|v| 3.0 + 2.0 * v).collect();
    input.series.push_samples(&volts).expect("first stretch");
    input.series.gap(Tick(RESTART)).expect("gap");
    input.series.push_samples(&volts).expect("second stretch");
    let input = input.close();
    let found = edges_of(&store, &path, input, Settings::at(3.0, 0.4));
    let rising = edges_of(&store, &path, input, Settings { direction: Direction::Rising, ..Settings::at(3.0, 0.4) });
    store.close().expect("store closed");

    assert_eq!(found.len(), 2 * known.len());
    for (k, edge) in found.iter().enumerate() {
        let (from, at) = if k < known.len() { (START, k) } else { (RESTART, k - known.len()) };
        let off = after(edge, from) - known[at] * period();
        assert!(off.abs() < 0.02, "edge {k} is {off} ticks off");
        assert_eq!(edge.1.rising, at % 2 == 0, "edge {k}");
        assert!((0.0..1.0).contains(&edge.1.rest.get()));
    }
    assert!(found.iter().any(|(_, edge)| edge.rest.get() > 0.1), "a rest is kept");
    let only: Vec<_> = found.into_iter().filter(|(_, edge)| edge.rising).collect();
    assert_eq!(rising, only);
}

#[test]
fn the_level_is_in_the_unit_of_the_track() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    // a stored number is a millivolt
    let mut input = begin_input(&store, ElementDesc::of(Element::I16), Magnitude::pow10(-3));
    let volts = [0.0, 1.0, 2.0, 3.0, 3.0, 0.0];
    let stored: Vec<i16> = volts.iter().map(|v| (v * 1000.0) as i16).collect();
    input.series.push_samples(&stored).expect("samples");
    let input = input.close();
    let found = edges_of(&store, &path, input, Settings::at(1.5, 0.1));
    store.close().expect("store closed");
    let at: Vec<f64> = found.iter().map(|edge| after(edge, START) / period()).collect();
    assert_eq!(at.len(), 2);
    assert!((at[0] - 1.5).abs() < 1e-4, "{at:?}");
    assert!((at[1] - 4.5).abs() < 1e-4, "{at:?}");
}

#[test]
fn a_bit_edge_is_at_its_sample() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut input = begin_input(&store, ElementDesc::of(Element::Bool), Magnitude::ONE);
    let bits: Vec<bool> = (0..1_000).map(|i| i / 7 % 2 == 1).collect();
    input.series.push_samples(&bits).expect("bits");
    let input = input.close();
    let found = edges_of(&store, &path, input, Settings::default());
    let refused = {
        let reader = RunReader::open(&path, input.0, ReadMode::Prefix).expect("input read");
        let at = (input.0, reader.chain_of(input.1), input.1);
        Producer::begin(&store, at, Settings::at(0.5, 0.0), RunOptions::deterministic()).err()
    };
    store.close().expect("store closed");
    assert!(matches!(refused, Some(Error::Settings(SettingsError::BitsLevel))));
    assert_eq!(found.len(), 999 / 7);
    for (k, edge) in found.iter().enumerate() {
        // sample 7 (k + 1), at thirds of a tick
        let off = after(edge, START) - 7.0 * (k + 1) as f64 * period();
        assert!(off.abs() < 1e-6, "edge {k} is {off} ticks off");
        assert_eq!(edge.1.rising, k % 2 == 0);
    }
}

#[test]
fn a_live_input_and_a_span_give_the_same_edges() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut input = begin_input(&store, ElementDesc::of(Element::F64), Magnitude::ONE);
    let values = signal(&edges());
    // the part ends on the slope of edge 99, near sample 2000
    let part = 2_000;
    input.series.push_samples(&values[..part]).expect("a part");
    input.series.seal().expect("sealed");
    store.project().flush().expect("placed");
    let settings = Settings::at(0.0, 0.2);
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p = Producer::begin(&store, (input.id, chain, input.track), settings, RunOptions::deterministic()).expect("producer");
    p.catch_up(chain).expect("early");
    assert!((90..=100).contains(&p.written()), "{}", p.written());
    input.series.push_samples(&values[part..]).expect("the rest");
    let input = input.close();
    let reader = RunReader::open(&path, input.0, ReadMode::Prefix).expect("input read again");
    assert_eq!(p.catch_up(reader.chain_of(input.1)).expect("late").lag(), 0);
    let (run, def) = (p.run().id(), p.def().clone());
    p.finish().expect("closed");
    store.project().flush().expect("placed");
    let live = read_back(&path, run, &def);
    let whole = edges_of(&store, &path, input, Settings { instance: 1, ..settings });
    // from halfway between two edges on
    let from = START + (1_010.0 * period()) as i64;
    let span = TickSpan::new(Tick(from), Tick(RESTART)).expect("a span");
    let over = edges_of(&store, &path, input, Settings { span: Some(span), ..settings });
    store.close().expect("store closed");
    assert_eq!(live.len(), edges().len());
    assert_eq!(live, whole);
    let within: Vec<_> = whole.into_iter().filter(|(tick, _)| *tick >= from).collect();
    assert_eq!(over, within);
}

#[test]
fn what_has_no_edges_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut input = begin_input(&store, ElementDesc::of(Element::F32), Magnitude::ONE);
    input.series.push_samples(&[0.0f32, 1.0]).expect("samples");
    let numbers = input.close();
    let reader = RunReader::open(&path, numbers.0, ReadMode::Prefix).expect("input read");
    let refused = |settings| {
        let at = (numbers.0, reader.chain_of(numbers.1), numbers.1);
        match Producer::begin(&store, at, settings, RunOptions::deterministic()) {
            Err(Error::Settings(why)) => Some(why),
            _ => None,
        }
    };
    assert_eq!(refused(Settings::default()), Some(SettingsError::NoLevel));
    assert_eq!(refused(Settings::at(f64::NAN, 0.0)), Some(SettingsError::Level));
    assert_eq!(refused(Settings::at(0.0, -1.0)), Some(SettingsError::Level));
    store.close().expect("store closed");
}
