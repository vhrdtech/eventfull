//! The series operator over a store: one channel of a series of several channels taken whole, of every element type,
//! live, over a span, and the inputs and settings refused.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::path::Path;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_series_op::{Error, InputError, Op, PRODUCER, Producer, SettingsError, SettingsOwned};
use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{Element, ElementDesc, Sample, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// A sample a microsecond on a 1 ns clock.
const PERIOD: u64 = 1_000;
/// [`PERIOD`] in ticks.
const STEP: i64 = 1_000;
const START: i64 = 3_000;
/// The second stretch starts here, past a gap.
const RESTART: i64 = 1_000_000_000;
const CHANNELS: u32 = 3;

/// One stretch of an input: the tick of its first sample, its scale and its values, every channel of each sample.
type Stretch<T> = (i64, Magnitude, Vec<T>);

fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "adc".into(),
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

/// A series of `channels` channels of `element`, without summaries, on clock `clock`.
fn series_def(clock: u32, element: ElementDesc, channels: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0xadc),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "device".into(), value: "adc0".into() }],
        items: ww_tape::ItemsOwned::Numbers { element, unit: None },
        label: "adc".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(channels),
            period: Ratio64::int(PERIOD).expect("positive"),
            scale: Magnitude::ONE,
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
    id: RunId,
    track: TrackId,
}

fn begin_input(store: &Store, element: ElementDesc, channels: u32) -> (StoreWriter, SeriesWriter, Input) {
    let mut w = store.begin_run(&record(), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = series_def(c, element, channels);
    let s = w.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let input = Input { id: w.id(), track: eventfull_store::describe::track_def_id(&def) };
    (w, s, input)
}

/// Push `stretches` into `s`, each after a restart at its tick and scale.
fn push<T: Sample + Send + Sync + 'static>(s: &mut SeriesWriter, stretches: &[Stretch<T>]) {
    for (tick, scale, values) in stretches {
        s.restart(Tick(*tick), *scale).expect("a stretch");
        s.push_samples(values).expect("samples");
    }
}

/// A closed input of `stretches` of `channels` channels of `element`.
fn closed<T: Sample + Send + Sync + 'static>(path: &Path, element: ElementDesc, channels: u32, stretches: &[Stretch<T>]) -> (Store, Input) {
    let store = Store::open(path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut s, input) = begin_input(&store, element, channels);
    push(&mut s, stretches);
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    (store, input)
}

/// The stretches of `stretches` as channel `channel` of `channels` channels of `parts` parts each.
fn channel_of<T: Copy>(stretches: &[Stretch<T>], (channel, channels, parts): (usize, usize, usize)) -> Vec<Stretch<T>> {
    let pick = |v: &Vec<T>| {
        v.chunks_exact(channels * parts)
            .flat_map(|s| s[channel * parts..(channel + 1) * parts].to_vec())
            .collect()
    };
    stretches.iter().map(|(t, m, v)| (*t, *m, pick(v))).collect()
}

/// The stretches of series track `track` of run `run`, read back.
fn read_back<T: Sample>(path: &Path, run: RunId, track: TrackId) -> Vec<Stretch<T>> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("result read");
    let chain = reader.chain_of(track);
    let (timeline, _) = chain.series_timeline(track).expect("timeline");
    timeline
        .stretches()
        .iter()
        .map(|s| {
            let tick = s.grid.tick(timeline.period(), s.first_item).expect("a tick");
            let read = chain.samples::<T>(track, Some(s.first_item.get()..s.end_item.get())).expect("samples");
            assert!(read.stopped.is_none());
            (tick, s.grid.scale, read.runs.into_iter().flat_map(|r| r.values).collect())
        })
        .collect()
}

/// Values of `samples` samples of `CHANNELS` channels, channel `c` of sample `i` worth `f(i, c)`.
fn values<T>(samples: usize, f: impl Fn(usize, usize) -> T) -> Vec<T> {
    (0..samples)
        .flat_map(|i| (0..CHANNELS as usize).map(move |c| (i, c)))
        .map(|(i, c)| f(i, c))
        .collect()
}

/// Three stretches of i16: a gap before the second, another scale on the third, which follows it on its grid.
fn three_stretches() -> Vec<Stretch<i16>> {
    let v = |base: i16| values(5_000, move |i, c| base + small::<i16>(i % 1000) * 3 + small::<i16>(c) * 10_000);
    let third = RESTART + 5_007 * STEP;
    vec![
        (START, Magnitude::ONE, v(0)),
        (RESTART, Magnitude::ONE, v(1)),
        (third, Magnitude::pow10(-3), v(2)),
    ]
}

/// `n`, which fits `T` in these tests.
fn small<T: TryFrom<usize>>(n: usize) -> T {
    T::try_from(n).ok().expect("a small number")
}

fn begin_over(store: &Store, path: &Path, input: &Input, settings: &SettingsOwned) -> Result<Producer, Error> {
    let reader = RunReader::open(path, input.id, ReadMode::Prefix).expect("input read");
    Producer::begin(
        store,
        &[(input.id, reader.chain_of(input.track), input.track)],
        settings,
        RunOptions::deterministic(),
    )
}

#[test]
fn a_unit_passed_on_keeps_its_definition() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut options = RunOptions::deterministic();
    eventfull_follow::carry_units(&mut options);
    let mut w = store.begin_run(&record(), options).expect("input run");
    let clock = w.add_clock(&clock()).expect("clock");
    let element = ElementDesc::of(Element::I16);
    let def = TrackDefOwned {
        items: ww_tape::ItemsOwned::Numbers { element, unit: Some(eventfull_follow::db_unit()) },
        ..series_def(clock, element, CHANNELS)
    };
    let series = w.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let input = Input { id: w.id(), track: eventfull_store::describe::track_def_id(&def) };
    drop(series);
    w.close(CloseAs::Closed).expect("input closed");
    let p = begin_over(&store, &path, &input, &SettingsOwned::channel(1)).expect("producer");
    let run = p.run().id();
    assert!(
        matches!(&p.def().items, ww_tape::ItemsOwned::Numbers { unit: Some(_), .. }),
        "the unit is passed on"
    );
    p.finish().expect("closed");
    let undefined = eventfull_follow::undefined_types(&store.described(run).expect("the result"));
    assert!(undefined.is_empty(), "the file holds no definition of {undefined:?}");
}

#[test]
fn each_channel_is_copied_with_the_inputs_stretches_ticks_and_scales() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let stretches = three_stretches();
    let (store, input) = closed(&path, ElementDesc::of(Element::I16), CHANNELS, &stretches);
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut results = Vec::new();
    for channel in 0..CHANNELS {
        let settings = SettingsOwned::channel(channel);
        let mut p = Producer::begin(&store, &[(input.id, chain, input.track)], &settings, RunOptions::deterministic()).expect("producer");
        let progress = p.catch_up(&[chain]).expect("caught up");
        assert_eq!(progress.lag(), 0);
        assert_eq!(p.written(), 15_000);
        let (run, track, def) = (p.run().id(), p.track(), p.def().clone());
        p.finish().expect("closed");
        assert_eq!(
            Producer::track_of(&store, run, &[(input.id, input.track)], &settings),
            Some(track),
            "the store names the track"
        );
        let described = store.described(run).expect("described");
        let record = described.run.as_ref().expect("a record");
        assert_eq!(record.producer.id, PRODUCER);
        assert_eq!(record.inputs[0].run, input.id, "the record names the input");
        let again = begin_over(&store, &path, &input, &settings);
        assert!(matches!(again, Err(Error::Store(_))), "the same settings are the same run, refused twice");
        results.push((channel, run, track, def));
    }
    store.close().expect("store closed");
    for (channel, run, track, def) in results {
        let want = channel_of(&stretches, (channel as usize, CHANNELS as usize, 1));
        assert_eq!(read_back::<i16>(&path, run, track), want, "channel {channel}");
        assert_eq!(def.label, format!("adc channel {channel}"));
        let TrackKindOwned::Series(grid) = &def.kind else {
            panic!("a series")
        };
        assert_eq!((grid.channels.0, grid.period), (1, Ratio64::int(PERIOD).expect("positive")));
        assert!(grid.summaries.is_some(), "summaries for reads zoomed out, also of an input without");
    }
}

/// Channel 1 of a closed input of `element` of `parts` parts, read back as the input's.
fn round_trip<T: Sample + Send + Sync + 'static>(element: ElementDesc, value: impl Fn(usize, usize) -> T) {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let parts = element.parts.0 as usize;
    let v = |offset: usize| {
        (0..700 * CHANNELS as usize * parts)
            .map(|k| value(k + offset, k % (CHANNELS as usize * parts)))
            .collect()
    };
    let stretches = vec![(START, Magnitude::ONE, v(0)), (RESTART, Magnitude::ONE, v(3))];
    let (store, input) = closed(&path, element, CHANNELS, &stretches);
    let mut p = begin_over(&store, &path, &input, &SettingsOwned::channel(1)).expect("producer");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    assert_eq!(p.catch_up(&[reader.chain_of(input.track)]).expect("caught up").lag(), 0);
    let (run, track) = (p.run().id(), p.track());
    let def = p.def().clone();
    p.finish().expect("closed");
    store.close().expect("store closed");
    let ww_tape::ItemsOwned::Numbers { element: kept, .. } = def.items else {
        panic!("numbers")
    };
    assert_eq!(kept, element, "the element as the input's");
    assert_eq!(
        read_back::<T>(&path, run, track),
        channel_of(&stretches, (1, CHANNELS as usize, parts)),
        "{element:?}"
    );
}

#[test]
fn every_element_type_is_copied_as_it_is() {
    round_trip::<u8>(ElementDesc::of(Element::U8), |k, c| (k * 7 + c) as u8);
    round_trip::<i32>(ElementDesc::of(Element::I32), |k, c| (small::<i32>(k) - 1_000) * 65_537 + small::<i32>(c));
    round_trip::<u64>(ElementDesc::of(Element::U64), |k, c| (k as u64) << 40 | c as u64);
    round_trip::<f64>(ElementDesc::of(Element::F64), |k, c| k as f64 * 0.25 - c as f64);
    round_trip::<f32>(ElementDesc::of(Element::ComplexF32), |k, c| k as f32 + c as f32 / 8.0);
    // a 12-bit ADC's signed samples
    let twelve = ElementDesc { bits: 12, ..ElementDesc::of(Element::I16) };
    round_trip::<i16>(twelve, |k, c| small::<i16>((k * 13 + c) % 4096) - 2048);
    let bit = ElementDesc { bits: 1, signed: false, ..ElementDesc::of(Element::U8) };
    round_trip::<bool>(bit, |k, c| (k / 3 + c) % 2 == 0);
}

#[test]
fn a_live_input_is_followed_to_the_same_channel() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let stretches = three_stretches();
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut s, input) = begin_input(&store, ElementDesc::of(Element::I16), CHANNELS);
    let mut p = begin_over(&store, &path, &input, &SettingsOwned::channel(2)).expect("a producer before any sample");
    let half = stretches[0].2.len() / 2;
    push(&mut s, &[(START, Magnitude::ONE, stretches[0].2[..half].to_vec())]);
    s.seal().expect("sealed");
    store.project().flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let early = p.catch_up(&[reader.chain_of(input.track)]).expect("early");
    assert_eq!(early.read, (half / CHANNELS as usize) as u64, "{early:?}");
    assert_eq!(p.written(), early.read);
    // the first stretch goes on, then the others
    s.push_samples(&stretches[0].2[half..]).expect("the rest of the first stretch");
    push(&mut s, &stretches[1..]);
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    assert_eq!(p.catch_up(&[reader.chain_of(input.track)]).expect("late").lag(), 0);
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    store.close().expect("store closed");
    assert_eq!(
        read_back::<i16>(&path, run, track),
        channel_of(&stretches, (2, CHANNELS as usize, 1)),
        "one stretch, not cut where it was read"
    );
}

/// A slow series and a fast one whose chunks have not sealed are followed through their writer's open frames, read
/// with [Store::refresh_held]: the result holds each sample as soon as it is pushed.
#[test]
fn open_frames_of_a_live_input_are_read_before_they_seal() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut s, input) = begin_input(&store, ElementDesc::of(Element::I16), CHANNELS);
    let mut held = store.read_run(input.id).expect("the live run read");
    let begun = [(input.id, held.chain_of(input.track), input.track)];
    let mut p = Producer::begin(&store, &begun, &SettingsOwned::channel(1), RunOptions::deterministic()).expect("producer");
    s.restart(Tick(START), Magnitude::ONE).expect("a stretch");
    // one sample at a time, as a slow ADC, then many at once, none of them sealed by the writer
    let batches: Vec<Vec<i16>> = [1, 1, 1, 700].map(|n| values(n, |i, c| small::<i16>(i) * 10 + small::<i16>(c))).to_vec();
    let mut pushed = 0;
    for batch in &batches {
        s.push_samples(batch).expect("samples");
        pushed += (batch.len() / CHANNELS as usize) as u64;
        assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
        let progress = p.catch_up(&[held.chain_of(input.track)]).expect("caught up");
        assert_eq!((progress.read, p.written()), (pushed, pushed), "{progress:?}");
    }
    // the writer seals what was read open: nothing is read twice
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    assert!(store.refresh_held(&mut held).failed.is_none(), "refreshed");
    assert_eq!(p.catch_up(&[held.chain_of(input.track)]).expect("late").lag(), 0);
    assert_eq!(p.written(), pushed);
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    drop(held);
    store.close().expect("store closed");
    let input = vec![(START, Magnitude::ONE, batches.concat())];
    assert_eq!(read_back::<i16>(&path, run, track), channel_of(&input, (1, CHANNELS as usize, 1)));
}

#[test]
fn a_span_keeps_only_its_samples_on_their_ticks_and_is_recorded() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let stretches = three_stretches();
    let (store, input) = closed(&path, ElementDesc::of(Element::I16), CHANNELS, &stretches);
    // from sample 1000 of the first stretch to sample 2000 of the second
    let span = TickSpan::new(Tick(START + 1_000 * STEP), Tick(RESTART + 2_000 * STEP)).expect("a span");
    let settings = SettingsOwned { span: Some(span), ..SettingsOwned::channel(0) };
    let mut p = begin_over(&store, &path, &input, &settings).expect("producer");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    assert_eq!(p.catch_up(&[reader.chain_of(input.track)]).expect("caught up").lag(), 0);
    let (run, track) = (p.run().id(), p.track());
    p.finish().expect("closed");
    let described = store.described(run).expect("described");
    let read = &described.run.as_ref().expect("a record").inputs[0].tracks[0];
    assert_eq!(read.range.map(|r| r.span), Some(span), "the record names the span read");
    store.close().expect("store closed");
    let all = channel_of(&stretches, (0, CHANNELS as usize, 1));
    let want = vec![
        (START + 1_000 * STEP, Magnitude::ONE, all[0].2[1_000..].to_vec()),
        (RESTART, Magnitude::ONE, all[1].2[..2_000].to_vec()),
    ];
    assert_eq!(read_back::<i16>(&path, run, track), want);
}

#[test]
fn an_input_without_samples_closes_an_empty_result() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed::<i16>(&path, ElementDesc::of(Element::I16), CHANNELS, &[]);
    let mut p = begin_over(&store, &path, &input, &SettingsOwned::channel(0)).expect("producer");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let progress = p.catch_up(&[reader.chain_of(input.track)]).expect("caught up");
    assert_eq!((progress.sealed, progress.read, p.written()), (0, 0, 0));
    p.finish().expect("closed");
    store.close().expect("store closed");
}

#[test]
fn channels_past_the_inputs_other_input_counts_and_settings_out_of_range_are_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path, ElementDesc::of(Element::I16), CHANNELS, &three_stretches());
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let begin = |inputs: &[_], s: SettingsOwned| Producer::begin(&store, inputs, &s, RunOptions::deterministic());
    let one = [(input.id, chain, input.track)];
    assert!(matches!(begin(&one, SettingsOwned::channel(CHANNELS)), Err(Error::Input(InputError::Channel))));
    assert!(matches!(
        begin(&[(input.id, chain, TrackId(0xdead))], SettingsOwned::channel(0)),
        Err(Error::Input(InputError::NoTrack))
    ));
    assert!(matches!(begin(&[], SettingsOwned::channel(0)), Err(Error::Inputs { takes: 1, given: 0 })));
    let two = [one[0], one[0]];
    assert!(matches!(begin(&two, SettingsOwned::channel(0)), Err(Error::Inputs { takes: 1, given: 2 })));
    let empty = SettingsOwned {
        span: TickSpan::new(Tick(5), Tick(5)),
        ..SettingsOwned::channel(0)
    };
    assert!(matches!(begin(&one, empty), Err(Error::Settings(SettingsError::Span))));
    let long = "x".repeat(eventfull_follow::LABEL_LEN_MAX + 1);
    for label in ["", long.as_str()] {
        let labelled = SettingsOwned { label: Some(label.into()), ..SettingsOwned::channel(0) };
        assert_eq!(labelled.check(), Err(SettingsError::Label), "{label:?}");
    }
    let mut p = begin(&one, SettingsOwned::channel(0)).expect("producer");
    assert!(
        matches!(p.catch_up(&[chain, chain]), Err(Error::Inputs { takes: 1, given: 2 })),
        "a reader per input"
    );
    p.finish().expect("closed");
    store.close().expect("store closed");
}

#[test]
fn channels_instances_and_inputs_are_tracks_of_their_own_and_a_label_names_one() {
    let input = |device: &str| TrackDefOwned {
        dimensions: vec![ww_tape::DimensionOwned { name: "device".into(), value: device.into() }],
        ..series_def(1, ElementDesc::of(Element::I16), CHANNELS)
    };
    let def = |input: &TrackDefOwned, s: SettingsOwned| eventfull_series_op::series_def(input, (1, 1), &s).expect("a series");
    let id = |input: &TrackDefOwned, s: SettingsOwned| eventfull_store::describe::track_def_id(&def(input, s));
    let adc0 = input("adc0");
    assert_ne!(id(&adc0, SettingsOwned::channel(0)), id(&adc0, SettingsOwned::channel(1)), "one track per channel");
    assert_ne!(
        id(&adc0, SettingsOwned::channel(0)),
        id(&input("adc1"), SettingsOwned::channel(0)),
        "one track per input"
    );
    assert_eq!(
        id(&adc0, SettingsOwned::channel(0)),
        id(&adc0, SettingsOwned::channel(0)),
        "a rerun is the same track"
    );
    let second = SettingsOwned { instance: 1, ..SettingsOwned::channel(0) };
    assert_ne!(id(&adc0, SettingsOwned::channel(0)), id(&adc0, second), "a second result is a track of its own");
    let left = SettingsOwned { label: Some("left".into()), ..SettingsOwned::channel(0) };
    assert_eq!(def(&adc0, left.clone()).label, "left");
    assert_eq!(
        id(&adc0, left),
        id(&adc0, SettingsOwned::channel(0)),
        "the label names the track, never tells it apart"
    );
    assert_eq!(Op::Channel(4).inputs(), 1);
}
