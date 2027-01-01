//! Items shown by the look that their run keeps of them (MOD-21), from a closed project file alone.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_datagen::bundled::{self, Id, Msg};
use eventfull_look::{
    CRATE, FLAG_ERROR, FLAG_WARNING, LookOwned, RUN_LOOK_PATH, RunLookOwned, SNAPSHOT_API_HASH, SNAPSHOT_BUNDLE, Severity as Bad, VERSION,
};
use eventfull_samples::{frames, ns_clock};
use eventfull_store::{CloseAs, Described, RunOptions, Store, StoreOptions};
use eventfull_time::Tick;
use eventfull_view::card::Mark;
use eventfull_view::decode::{CellValue, Cells, Decoder, DecoderKind, Decoders, ItemType, RunAt, Tooltip, TrackDecoder};
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph, Severity};
use eventfull_view::table::read_table;
use eventfull_view::{Orientation, Texts};
use shrink_wrap::prelude::*;
use ww_tape::{TrackDefOwned, TrackKey, TrackNum, TypeRefOwned, TypedItemOwned};

use crate::events::{LANE_PX, LINE_PX, axis, width};
use crate::heatmap_levels::record;

/// The items of each track.
pub(crate) const MSGS: [Msg; 3] = [
    Msg { id: Id::Standard(5), level: 0.25 },
    Msg { id: Id::Extended(0x1A3), level: 0.5 },
    Msg { id: Id::Remote { len: 3 }, level: 0.75 },
];

/// How a [Msg] reads field by field, the first of [MSGS].
const BY_FIELD: &str = "Msg id=Standard(5) level=0.25";

/// The look of the items of the tracks with the key `key`, the output at `place`.
pub(crate) fn kept(key: u64, place: u16, look: LookOwned) -> TypedItemOwned {
    let ty = bundled::type_ref();
    let look = RunLookOwned {
        run_record: [0; 16],
        run_nonce: 0,
        output: format!("output {place}"),
        place,
        track_key: key,
        bundle: ty.bundle,
        krate: ty.krate,
        path: ty.path,
        look,
    };
    let ty = TypeRefOwned {
        bundle: SNAPSHOT_API_HASH.to_vec(),
        krate: CRATE.make_owned(),
        path: RUN_LOOK_PATH.into(),
        wire: Some(VERSION),
    };
    TypedItemOwned { ty, value: look.to_ww_bytes_owned().expect("writes") }
}

pub(crate) fn full() -> LookOwned {
    LookOwned::line("{id} at {level}")
        .label("{id.0}")
        .title("Message")
        .like("{id.0:x}")
        .class("id", "Extended", 2)
        .severity("id", "Remote", Bad::Error)
        .severity("id", "Extended", Bad::Warning)
        .row("Loudness", "{level}")
        .row("Sender", "{id.0}")
        .field("level", "Level", "How loud it is")
}

/// A closed project with a run that holds a track of [MSGS] for each key 1 to `tracks`, and `looks`.
pub(crate) struct Project {
    dir: tempfile::TempDir,
    run: RunId,
}

impl Project {
    pub(crate) fn new(tracks: u32, looks: &[TypedItemOwned]) -> Self {
        Self::with_items(tracks, looks, &MSGS.each_ref().map(|msg| (msg, 0)))
    }

    /// The same with tracks of `items`, one every 1000 ticks, each with its flags.
    fn with_items(tracks: u32, looks: &[TypedItemOwned], items: &[(&Msg, u32)]) -> Self {
        let dir = tempfile::tempdir().expect("scratch");
        let store = open(dir.path());
        let mut options = RunOptions::deterministic();
        options.bundles.push((bundled::HASH.to_vec(), bundled::bundle()));
        options.bundles.push((SNAPSHOT_API_HASH.to_vec(), SNAPSHOT_BUNDLE.to_vec()));
        let mut w = store.begin_run(&record("messages"), options).expect("a run");
        let clock = w.add_clock(&ns_clock().expect("a clock")).expect("added");
        for look in looks {
            w.typed_item(look).expect("kept");
        }
        for number in 1..=tracks {
            let def = TrackDefOwned {
                number: TrackNum::new(number),
                key: TrackKey::new(number.into()),
                label: format!("messages {number}"),
                ..frames::frames_def(clock)
            };
            let mut track = w.add_events_track(&def).expect("a track");
            for (at, (msg, flags)) in (0..).step_by(1000).zip(items) {
                track.push(Tick(at), Tick(at + 10), *flags, &bytes(msg)).expect("an item");
            }
        }
        let run = w.id();
        w.close(CloseAs::Closed).expect("closed");
        Self { dir, run }
    }

    /// What the file says of its run, read by a program that knows nothing of the items.
    pub(crate) fn read(&self) -> (Store, Arc<Described>) {
        let store = open(self.dir.path());
        let described = store.described(self.run).expect("reads");
        (store, described)
    }

    /// The decoder of the track with the key `key`.
    pub(crate) fn decoder(&self, decoders: &Decoders, key: u64) -> TrackDecoder {
        let (_store, described) = self.read();
        decoders.for_described_def(def(&described, key), &described)
    }
}

fn open(dir: &Path) -> Store {
    Store::open(&dir.join("run.wwt"), StoreOptions::deterministic()).expect("opens")
}

pub(crate) fn def(described: &Described, key: u64) -> &TrackDefOwned {
    described.tracks.values().find(|def| def.key == TrackKey::new(key)).expect("a track of the key")
}

pub(crate) fn bytes(msg: &Msg) -> Vec<u8> {
    msg.to_ww_bytes_owned().expect("encodes")
}

pub(crate) fn labels(d: &TrackDecoder, payload: &[u8]) -> Vec<String> {
    let mut texts = Texts::default();
    let start = texts.list_start();
    d.labels(payload, 0, &mut texts);
    texts.list(texts.list_since(start)).map(str::to_owned).collect()
}

/// The title of an item with its mark, and its rows.
type Details = (Option<(String, Mark)>, Vec<(String, String)>);

/// The title of an item with its mark, and its rows.
fn details(d: &TrackDecoder, payload: &[u8]) -> Details {
    let mut tip = Tooltip::default();
    tip.item(0);
    d.tooltip(payload, 0, &mut tip);
    let item = tip.items().next().expect("one item");
    let title = item.title().map(|(title, mark)| (title.to_owned(), mark));
    (title, item.lines().map(|(name, text)| (name.to_owned(), text.to_owned())).collect())
}

fn owned(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    rows.iter().map(|&(name, text)| (name.to_owned(), text.to_owned())).collect()
}

#[test]
fn a_closed_file_alone_shows_line_details_and_severity() {
    let project = Project::new(1, &[kept(1, 0, full())]);
    let (store, described) = project.read();
    let reader = store.read_run(project.run).expect("reads");
    let d = Decoders::default().for_run_def(def(&described, 1), RunAt::new(project.run, &reader));
    let track: TrackId = eventfull_store::describe::track_def_id(def(&described, 1));
    let reads = eventfull_store::JoinedReads::alone(&reader, track).expect("events");
    let items: Vec<Vec<u8>> = reads.own().iter_items(0..3).map(|item| item.expect("an item").payload.clone()).collect();
    let items: [Vec<u8>; 3] = items.try_into().expect("three items");
    shows_all(&d, &items);
    assert!(!d.keyed(), "one row for all, not one for each key");
}

/// Checks what `d` says of a standard, an extended and a remote message.
fn shows_all(d: &TrackDecoder, [standard, extended, remote]: &[Vec<u8>; 3]) {
    assert_eq!(labels(d, standard), ["Standard(5) at 0.25", "5"], "the line, then the label");
    let (title, rows) = details(d, standard);
    assert_eq!(title, Some(("Message".to_owned(), Mark::None)));
    assert_eq!(rows, owned(&[("Loudness", "0.25"), ("Sender", "5")]));
    let (title, rows) = details(d, remote);
    assert_eq!(title, Some(("Message".to_owned(), Mark::None)));
    assert_eq!(rows, owned(&[("Loudness", "0.75")]), "no row of a field that is absent");

    assert_eq!(d.severity(standard, 0), Severity::Normal);
    assert_eq!(d.severity(extended, 0), Severity::Warning);
    assert_eq!(d.severity(remote, 0), Severity::Error);
    assert_eq!(d.category(standard, 0), None, "class 0 is the lane's own colour");
    assert_eq!(d.category(extended, 0), Some(1), "class 1 has the first category");
    assert_eq!(d.category(remote, 0), None, "how bad it is gives no colour of a class");
    assert_eq!(details(d, extended).0, Some(("Message".to_owned(), Mark::Category(1))));

    let mut kind = String::new();
    assert!(d.item_kind(extended, 0, &mut kind));
    assert_eq!(kind, "1A3", "what the look calls alike");
}

#[test]
fn a_table_has_the_fields_with_their_names_and_what_they_measure() {
    let project = Project::new(1, &[kept(1, 0, full())]);
    let d = project.decoder(&Decoders::default(), 1);
    let payload = bytes(&MSGS[0]);
    let mut cells = Cells::default();
    d.cells(&payload, 0, &mut cells);
    let got: Vec<_> = cells.iter().map(|cell| (cell.name, cell.value, cell.unit)).collect();
    let want = [
        ("id", CellValue::Text("Standard"), ""),
        ("id.0", CellValue::Int(5), ""),
        ("Level", CellValue::Number(0.25), ""),
    ];
    assert_eq!(got, want);
    assert_eq!(d.about("Level"), Some("How loud it is"));
    assert_eq!(d.about("id"), None, "the look does not say");
    assert_eq!(d.number(&payload, 0, "level"), Some(0.25), "a histogram reads the fields by their paths");
    assert!(d.numbers(&payload, 0).iter().any(|field| field.path == "level"));
}

/// Names the items of any type `registered`.
struct Own;

impl Decoder for Own {
    fn labels(&self, _payload: &[u8], _flags: u32, _digits: u8, out: &mut Texts) {
        out.list_str("registered");
    }

    fn tooltip(&self, _payload: &[u8], _flags: u32, _digits: u8, _out: &mut Tooltip) {}
}

#[test]
fn a_registered_decoder_goes_before_the_look() {
    let project = Project::new(1, &[kept(1, 0, full())]);
    let mut decoders = Decoders::default();
    decoders.register(ItemType::from(&bundled::type_ref()), Arc::new(Own));
    let d = project.decoder(&decoders, 1);
    assert_eq!(labels(&d, &bytes(&MSGS[0])), ["registered"]);
    assert!(d.flags().is_some(), "what wrote the items set their flags, whatever names them");
}

#[test]
fn a_type_without_a_look_shows_field_by_field() {
    let mut other = kept(1, 0, full());
    let mut look = RunLookOwned::read(&other.value).expect("a look");
    look.path = "Other".into();
    other.value = look.to_ww_bytes_owned().expect("writes");
    for looks in [vec![], vec![other]] {
        let project = Project::new(1, &looks);
        let d = project.decoder(&Decoders::default(), 1);
        assert_eq!(d.kind(), DecoderKind::Fields, "{} looks", looks.len());
        assert_eq!(labels(&d, &bytes(&MSGS[0])).first().map(String::as_str), Some(BY_FIELD));
    }
}

#[test]
fn two_outputs_of_one_type_have_each_its_own_look() {
    let looks = [
        kept(1, 1, LookOwned::line("sent {level}")),
        kept(2, 0, LookOwned::line("got {level}")),
    ];
    let project = Project::new(3, &looks);
    let decoders = Decoders::default();
    let payload = bytes(&MSGS[0]);
    assert_eq!(labels(&project.decoder(&decoders, 1), &payload), ["sent 0.25"]);
    assert_eq!(labels(&project.decoder(&decoders, 2), &payload), ["got 0.25"]);
    let other = project.decoder(&decoders, 3);
    assert_eq!(other.kind(), DecoderKind::Fields, "an output that states no look");
    assert_eq!(labels(&other, &payload).first().map(String::as_str), Some(BY_FIELD));
    let (_store, described) = project.read();
    let by_type = decoders.for_described_track(&def(&described, 1).items, &described);
    assert_eq!(labels(&by_type, &payload), ["got 0.25"], "the type alone: the first output's");
}

#[test]
fn a_table_reads_each_track_by_its_own_look() {
    let named = |name: &str| LookOwned::line("{level}").field("level", name, "");
    let project = Project::new(2, &[kept(1, 0, named("Sent")), kept(2, 1, named("Got"))]);
    let (store, described) = project.read();
    let clock = ns_clock().expect("a clock");
    for (key, name, other) in [(1, "Sent", "Got"), (2, "Got", "Sent")] {
        let track = eventfull_store::describe::track_def_id(def(&described, key));
        let table = read_table(&store, project.run, track, &Decoders::default(), &clock).expect("reads");
        assert!(table.field(name).is_some(), "track {key} has the column {name}");
        assert!(table.field(other).is_none(), "track {key} lacks the column {other}");
    }
}

#[test]
fn a_look_that_cannot_be_used_leaves_the_fields() {
    let payload = bytes(&MSGS[0]);
    let first = |look: &str| {
        let project = Project::new(1, &[kept(1, 0, LookOwned::line(look))]);
        let d = project.decoder(&Decoders::default(), 1);
        (d.kind(), labels(&d, &payload).first().cloned())
    };
    let by_field = Some(BY_FIELD.to_owned());
    assert_eq!(first("{level"), (DecoderKind::Fields, by_field.clone()), "one that fails its check");
    assert_eq!(first("{nothing}").1, by_field, "one of another type");
}

#[test]
fn a_payload_that_is_no_item_shows_its_bytes() {
    let project = Project::new(1, &[kept(1, 0, full())]);
    let d = project.decoder(&Decoders::default(), 1);
    let plain = Decoders::default().for_type(None);
    let broken = [0xFF, 0x01];
    assert_eq!(labels(&d, &broken), ["FF 01", "2 B"]);
    assert_eq!(details(&d, &broken), details(&plain, &broken));
    assert_eq!(d.severity(&broken, 0), Severity::Normal);
    assert_eq!(d.category(&broken, 0), None);
    let mut cells = Cells::default();
    d.cells(&broken, 0, &mut cells);
    let got: Vec<_> = cells.iter().map(|cell| (cell.name, cell.value)).collect();
    assert_eq!(got, [("label", CellValue::Text("FF 01"))]);
}

/// The lane of the track with the key 1, `span_s` seconds from just before its first item over 1000 points.
fn lane(project: &Project, span_s: f64) -> EventLane {
    let (store, described) = project.read();
    let reader = store.read_run(project.run).expect("reads");
    let def = def(&described, 1);
    let d = Decoders::default().for_run_def(def, RunAt::new(project.run, &reader));
    let track = eventfull_store::describe::track_def_id(def);
    let reads = eventfull_store::JoinedReads::alone(&reader, track).expect("events");
    let clock = ns_clock().expect("a clock");
    let axis = axis(&clock, -1e-6, span_s, 1000.0);
    let look = |ordinal: u64, flags: u32, out: &mut Texts| {
        reads.with_payload(ordinal, |payload| d.labels(payload, flags, out)).expect("a payload read");
    };
    let unnamed = FlagTable::default();
    let input = EventLaneInput {
        axis: &axis,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        flags: d.flags().unwrap_or(&unnamed),
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    events::layout(&reads, &input).expect("a lane")
}

/// [MSGS] `times` over, with the flags that the kit writes by [full].
fn judged(times: usize) -> Vec<(&'static Msg, u32)> {
    static ITEMS: [Msg; 3] = MSGS;
    let [standard, extended, remote] = &ITEMS;
    [(standard, 0), (extended, FLAG_WARNING), (remote, FLAG_ERROR)].repeat(times)
}

#[test]
fn a_lane_draws_an_error_of_the_look_over_the_other_items() {
    let project = Project::with_items(1, &[kept(1, 0, full())], &judged(1));
    let lane = lane(&project, 6e-6);
    let (normal, errors) = lane.marks.split_at(lane.errors_from);
    let told = |marks: &[events::Mark]| -> Vec<_> { marks.iter().map(|mark| (mark.ordinals.clone(), mark.severity)).collect() };
    assert_eq!(told(normal), [(0..1, Severity::Normal), (1..2, Severity::Warning)]);
    assert_eq!(told(errors), [(2..3, Severity::Error)], "in the pass of the errors");
}

#[test]
fn a_group_of_many_items_says_that_it_holds_errors() {
    let project = Project::with_items(1, &[kept(1, 0, full())], &judged(20));
    // all within a tenth of a point
    let lane = lane(&project, 1.0);
    let (normal, errors) = lane.marks.split_at(lane.errors_from);
    assert_eq!(normal.iter().map(|mark| mark.count).sum::<u64>(), 60);
    assert_eq!(errors.iter().map(|mark| mark.severity).collect::<Vec<_>>(), [Severity::Error]);
    let texts = lane.labels.iter().filter(|label| label.severity == Severity::Error).map(|label| lane.text(label));
    assert_eq!(texts.collect::<Vec<_>>(), ["errors"], "without the name of a kind that nobody knows");
}

#[test]
fn flags_mean_what_the_look_of_the_own_output_says_alone() {
    let project = Project::new(3, &[kept(1, 0, full()), kept(2, 1, LookOwned::line("{level}"))]);
    let decoders = Decoders::default();
    let masks = project.decoder(&decoders, 1).flags().expect("a look with severities").masks();
    assert_eq!((masks.error, masks.warning), (FLAG_ERROR, FLAG_WARNING));
    assert_eq!(project.decoder(&decoders, 2).flags(), None, "a look without severities");
    assert_eq!(project.decoder(&decoders, 3).flags(), None, "an output without a look");
    let (_store, described) = project.read();
    let by_type = decoders.for_described_track(&def(&described, 1).items, &described);
    assert_eq!(by_type.flags(), None, "the type alone does not tell whose flags they are");
}

/// A hover asks the kind of many items on the thread that draws, so no row of the details is written for it.
#[test]
fn the_kind_of_an_item_costs_no_more_with_many_rows() {
    let short = LookOwned::line("{level}").like("{id.0:x}");
    let long = (0..200).fold(short.clone(), |look, _| look.row("Level", "{level}"));
    let payload = bytes(&MSGS[1]);
    let [few, many] = [short, long].map(|look| {
        let d = Project::new(1, &[kept(1, 0, look)]).decoder(&Decoders::default(), 1);
        let mut kind = String::with_capacity(64);
        let before = crate::alloc::count();
        assert!(d.item_kind(&payload, 0, &mut kind));
        let allocations = crate::alloc::count() - before;
        assert_eq!(kind, "1A3");
        allocations
    });
    assert_eq!(many, few, "allocations");
}
