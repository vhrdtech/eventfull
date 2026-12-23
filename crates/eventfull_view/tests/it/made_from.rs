//! How a track came to be (TL-344), read from project files written by real producers.

use std::path::Path;

use eventfull_core::{RunId, TrackId};
use eventfull_samples::store::SampleStore;
use eventfull_store::{
    Aborted, Catalogue, CloseAs, LaneTrack, Missing, ReadMode, RunOptions, RunReader, Store, StoreOptions, TrackShape, Tracks,
};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::decode::Decoders;
use eventfull_view::inspect::made_from::{BoxKind, Input, Lost, MadeFrom, SettingRow, Settings, run_short};
use eventfull_view::status::StaleWhy;

use crate::settings::write_stereo;

fn tracks(store: &Store) -> std::sync::Arc<Tracks> {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(store, &[]).expect("the catalogue");
    catalogue.tracks().clone()
}

fn made_from(store: &Store, track: TrackId) -> MadeFrom {
    let timeline = store.timeline().expect("the timeline");
    MadeFrom::read(store, &timeline, (&tracks(store), LaneTrack::of(track)), &Decoders::default()).expect("the track's origin")
}

/// Shows every track of `run`, and answers them in the order of their numbers.
fn show(store: &Store, run: RunId) -> Vec<TrackId> {
    let described = store.described(run).expect("the run's definitions");
    let tracks: Vec<TrackId> = described.tracks.values().map(eventfull_store::describe::track_def_id).collect();
    store.put(run, &tracks, None, Aborted::Refuse).expect("shown");
    tracks
}

/// The one item of `items`.
fn only<T: std::fmt::Debug>(items: &[T]) -> &T {
    let [item] = items else { panic!("one item: {items:?}") };
    item
}

/// A recording of two channels, the second channel as a track of its own, and the bursts of that.
struct Three {
    store: Store,
    runs: [RunId; 3],
    tracks: [TrackId; 3],
}

fn chain_of_three(path: &Path) -> Three {
    let store = Store::open(path, StoreOptions::deterministic()).expect("a store");
    let (adc_run, adc) = write_stereo(&store);
    show(&store, adc_run);
    let options = RunOptions::deterministic;

    let reader = RunReader::open(path, adc_run, ReadMode::Prefix).expect("the recording");
    let settings = eventfull_series_op::SettingsOwned::channel(1);
    let inputs = [(adc_run, reader.chain_of(adc), adc)];
    let mut op = eventfull_series_op::Producer::begin(&store, &inputs, &settings, options()).expect("the channel");
    let op_run = op.run().id();
    op.catch_up(&[reader.chain_of(adc)]).expect("read");
    op.finish().expect("closed");
    let channel = *only(&show(&store, op_run));

    let reader = RunReader::open(path, op_run, ReadMode::Prefix).expect("the channel's run");
    let settings = eventfull_bursts::Settings::default();
    let bursts = eventfull_bursts::Producer::begin(&store, op_run, reader.chain_of(channel), channel, settings, options());
    let mut bursts = bursts.expect("the bursts");
    let bursts_run = bursts.run().id();
    bursts.catch_up(reader.chain_of(channel)).expect("read");
    bursts.finish().expect("closed");
    let found = *only(&show(&store, bursts_run));
    Three {
        store,
        runs: [adc_run, op_run, bursts_run],
        tracks: [adc, channel, found],
    }
}

/// The chain as text: each box its column and name, by column then place.
fn boxes(made: &MadeFrom) -> Vec<(i32, String)> {
    let name = |k: &BoxKind| match k {
        BoxKind::Maker(m) => format!("[{}]", m.name),
        BoxKind::Track(t) => t.name.clone(),
        BoxKind::Pass => "|".to_owned(),
    };
    made.chain.boxes.iter().map(|b| (b.column, name(&b.kind))).collect()
}

fn row<'r>(rows: &'r [SettingRow], name: &str) -> &'r SettingRow {
    rows.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("no {name} in {rows:?}"))
}

#[test]
fn a_chain_of_three_runs_reads_back_from_its_end() {
    let root = tempfile::tempdir().expect("scratch");
    let three = chain_of_three(&root.path().join("p.wwt"));
    let [.., found] = three.tracks;
    let made = made_from(&three.store, found);

    let boxes = boxes(&made);
    let named: Vec<(i32, &str)> = boxes.iter().map(|(column, name)| (*column, name.as_str())).collect();
    let (channel, found) = (&only(&made.inputs).from.name, &made.wrote.name);
    let line = [
        (-5, "[adc]"),
        (-4, "adc"),
        (-3, "[eventfull_series_op]"),
        (-2, channel),
        (-1, "[eventfull_bursts]"),
        (0, found),
    ];
    assert_eq!(named, line, "one line of boxes");
    assert_eq!(made.chain.at, 5, "the track looked at");
    assert!(made.chain.boxes.iter().all(|b| b.place == 0.0), "all on one row");
    assert_eq!(made.chain.lines.len(), 5);
    let parts: Vec<Option<&str>> = made.chain.lines.iter().map(|l| l.part.as_deref()).collect();
    assert_eq!(parts.iter().flatten().count(), 2, "the two reads say their part: {parts:?}");
}

#[test]
fn an_input_says_its_run_shape_and_amount() {
    let root = tempfile::tempdir().expect("scratch");
    let three = chain_of_three(&root.path().join("p.wwt"));
    let [_, channel, found] = three.tracks;
    let [_, op_run, bursts_run] = three.runs;
    let made = made_from(&three.store, found);

    let input = only(&made.inputs);
    assert_eq!((input.from.run, input.from.track), (op_run, channel));
    assert_eq!(input.from.amount.as_ref().map(ToString::to_string).as_deref(), Some("4\u{2009}096 samples"));
    assert_eq!(input.from.shape, Some(TrackShape::Series { channels: 1 }));
    assert_eq!(input.from.opens, Some(LaneTrack::of(channel)), "its box opens the track");
    assert_eq!(input.stale, None);
    assert_eq!((made.wrote.run, made.wrote.track), (bursts_run, found));
    assert_eq!(made.fact(), "1 input");
    assert_eq!(run_short(op_run).len(), 8);
}

#[test]
fn the_middle_of_a_chain_shows_what_reads_it() {
    let root = tempfile::tempdir().expect("scratch");
    let three = chain_of_three(&root.path().join("p.wwt"));
    let middle = made_from(&three.store, three.tracks[1]);
    let columns: Vec<i32> = middle.chain.boxes.iter().map(|b| b.column).collect();
    assert_eq!(columns, [-3, -2, -1, 0, 1, 2], "{:?}", boxes(&middle));
    assert_eq!(middle.readers, 1);

    let first = made_from(&three.store, three.tracks[0]);
    assert_eq!(first.fact(), "no input, 1 reader");
    assert_eq!(first.settings, Settings::None);
    let columns: Vec<i32> = first.chain.boxes.iter().map(|b| b.column).collect();
    assert_eq!(columns, [-1, 0, 1, 2], "its own readers, not theirs: {:?}", boxes(&first));
}

#[test]
fn the_settings_read_by_name_text_and_unit() {
    let root = tempfile::tempdir().expect("scratch");
    let three = chain_of_three(&root.path().join("p.wwt"));
    let made = made_from(&three.store, three.tracks[2]);
    let Settings::Read { name, wire, rows } = &made.settings else {
        panic!("the settings read: {:?}", made.settings)
    };
    assert_eq!(name, "eventfull_bursts::Settings");
    assert_eq!(*wire, Some(ww_version::WireVersion::new(1, 0)));
    let fft = row(rows, "fft");
    assert_eq!(fft.value, "256");
    assert!(!fft.doc.is_empty() && !fft.doc.contains("  "), "the field's text: {fft:?}");
    let on = row(rows, "level.on");
    assert!(on.value.starts_with("−70.0"), "{on:?}");
    assert!(!on.doc.is_empty(), "a field in a struct has its own text: {on:?}");
    let mut from_level = rows.iter().skip_while(|r| r.name != "level");
    let level = from_level.next().expect("a row for the struct");
    assert_eq!(level.value, "");
    assert!(!level.doc.is_empty(), "the struct has its text: {level:?}");
    assert!(from_level.next().is_some_and(|r| r.name.starts_with("level.")), "its fields follow it");
    assert_eq!(rows.iter().filter(|r| r.name == "level").count(), 1);
    assert_eq!(made.maker.name, "eventfull_bursts");
}

/// A file of 0.130 and before names the settings' type and saves none of it; its input is not in the project.
#[test]
fn an_older_file_without_a_settings_type_or_its_input_says_so() {
    let root = tempfile::tempdir().expect("scratch");
    let three = chain_of_three(&root.path().join("now.wwt"));
    let mut old = three.store.run_record(three.runs[2]).expect("its record");
    let ty = &mut old.settings.as_mut().expect("its settings").ty;
    (ty.bundle, ty.wire) = (Vec::new(), None);

    let store = Store::open(&root.path().join("old.wwt"), StoreOptions::deterministic()).expect("a store");
    let mut w = store.begin_run(&old, RunOptions::deterministic()).expect("a run");
    let described = three.store.described(three.runs[2]).expect("its definitions");
    let mut def = described.tracks.values().next().expect("the bursts").clone();
    let clock = described.clocks.get(&def.clock.get()).expect("its clock");
    def.clock = ww_tape::ClockNum::new(w.add_clock(clock).expect("added"));
    def.items = ww_tape::ItemsOwned::RawBytes;
    drop(w.add_events_track(&def).expect("an events track"));
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let track = *only(&show(&store, run));

    let made = made_from(&store, track);
    let Settings::Unknown { name, why } = &made.settings else {
        panic!("no type to read them by: {:?}", made.settings)
    };
    assert_eq!(name, "eventfull_bursts::Settings");
    assert!(!why.is_empty(), "why {name} does not read is said");
    let input = only(&made.inputs);
    assert_eq!(input.from.lost, Some(Lost::Run(Missing::Gone)));
    assert_eq!(input.from.opens, None, "no lane to open");
    assert_eq!(input.from.name, format!("{:016x}", three.tracks[1].0), "nothing names it but its id");
    assert_eq!(input.from.amount, None);
    assert_eq!(
        boxes(&made).iter().map(|b| b.0).collect::<Vec<_>>(),
        [-2, -1, 0],
        "the chain ends at the lost input"
    );
    assert!(made.foot().contains("a type its settings read by"), "{}", made.foot());
    assert!(made.foot().contains("every track it read"), "{}", made.foot());
}

#[test]
fn an_input_shown_from_another_run_since_is_stale() {
    let s = SampleStore::short(7).expect("the samples");
    let over = TickSpan::new(Tick(0), Tick(1_000_000_000)).expect("a span");
    let track = s.derived("can0.late", (&["can0.frames", "can0.errors"], Some(over)), &[10, 20]).expect("derived");
    let before = made_from(&s.store, track);
    assert!(before.inputs.iter().all(|i| i.stale.is_none()), "{:?}", before.inputs);
    let parts: Vec<&str> = before.inputs.iter().map(Input::part_text).collect();
    assert_eq!(parts.first().copied(), Some("0:00:00.000 to 0:00:01.000"));

    s.rerun_frames(&[5_000_000], TickSpan::new(Tick(0), Tick(10_000_000))).expect("a rerun");
    let after = made_from(&s.store, track);
    let whys: Vec<(&str, Option<StaleWhy>)> = after.inputs.iter().map(|i| (i.from.name.as_str(), i.stale)).collect();
    assert_eq!(whys, [("can0.frames", Some(StaleWhy::Replaced)), ("can0.errors", None)]);
    let marked: Vec<_> = after.chain.lines.iter().filter(|l| l.stale.is_some()).collect();
    let from = after.chain.boxes.get(only(&marked).from).map(|b| &b.kind);
    assert!(matches!(from, Some(BoxKind::Track(t)) if t.name == "can0.frames"), "the changed input: {from:?}");
}

#[test]
fn a_live_run_counts_its_open_items() {
    let s = SampleStore::short(7).expect("the samples");
    let mut live = s.live_put("can0.live", 0).expect("a live run");
    live.push(5).expect("items");
    let made = made_from(&s.store, live.track);
    assert_eq!(made.wrote.amount.map(|a| a.to_string()).as_deref(), Some("5 items"));
}
