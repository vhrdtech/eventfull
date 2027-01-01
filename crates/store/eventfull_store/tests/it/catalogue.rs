//! The track catalogue: facts per shown track, a version that moves on structure only.

use eventfull_core::{EventsDef, PlaceHint, RunId, ShownHint, SizeClass, TrackHints, TrackId};
use eventfull_store::describe::{derived_dimensions, track_def_id};
use eventfull_store::{
    Aborted, BankOptions, Catalogue, CloseAs, MemoryBound, Refused, RelationFact, RunOptions, Store, StoreError, StoreOptions, StoreWriter,
    TrackShape, Tracks,
};
use eventfull_time::{ClockKey, ClockMap, ClockSpan, MapSegment, Tick, TickSpan};
use exact_units::Ratio64;
use ww_tape::{RelationDefOwned, RelationIndex, RelationTarget, RelationValues, TrackDefOwned};

use crate::alloc;
use crate::banks;
use crate::common::{self, DEV, HOST};
use crate::live::options;

const OTHER: ClockKey = ClockKey(0x07e4);

fn session(_n: u64) -> StoreOptions {
    StoreOptions::deterministic()
}

fn rx(input: &str) -> TrackDefOwned {
    let number = if input == "a" { 1 } else { 2 };
    common::track(number, 1, "link.rx", input, EventsDef::INSTANTS)
}

/// A track on the device clock, made from `rx("a")`.
fn decoded() -> TrackDefOwned {
    let mut def = common::track(3, 2, "link.rx.frames", "a", EventsDef { ends: eventfull_core::Ends::Spans, flags: true });
    def.relations.push(RelationDefOwned {
        name: "source".into(),
        target: Some(RelationTarget {
            run: [0; 16],
            track: ww_tape::TrackId::new(track_def_id(&rx("a")).0),
        }),
        values: RelationValues::None,
        monotone: false,
        index: RelationIndex::None,
    });
    def
}

/// A run with the host and device clocks mapped, an unmapped third clock, and `tracks`.
fn begin(store: &Store, seed: u64, tracks: &[TrackDefOwned]) -> common::W<StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_clock(&common::clock(DEV, "dev")).expect("clock");
    w.add_clock(&common::clock(OTHER, "other")).expect("clock");
    let map = ClockMap::new(DEV, HOST, vec![MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("segment")]).expect("map");
    w.add_map(&map).expect("map");
    for t in tracks {
        w.add_events_track(t).expect("track");
    }
    w
}

/// The facts of [begin]'s run `run` with `rx("a")`, `rx("b")` and [decoded].
fn assert_first_facts(tracks: &Tracks, run: RunId) {
    let a = tracks.get(track_def_id(&rx("a"))).expect("rx a");
    assert!(a.live);
    assert_eq!(a.run, run);
    assert_eq!(a.path, ["link", "rx"]);
    assert_eq!(a.display, "link.rx (input=a)");
    assert_eq!(a.clock, HOST);
    assert_eq!(a.kind, TrackShape::Events { spans: false, flags: false });
    let d = tracks.get(track_def_id(&decoded())).expect("decoded");
    assert_eq!(d.display, "link.rx.frames", "no other track shares its label");
    assert_eq!(d.kind, TrackShape::Events { spans: true, flags: true });
    assert_eq!(d.relations, [RelationFact { name: "source".into(), target: Some(track_def_id(&rx("a"))) }]);
    assert!(tracks.has_path(DEV, HOST) && tracks.has_path(HOST, DEV), "a map joins both ways");
    assert!(!tracks.has_path(OTHER, HOST), "no map");
    assert!(tracks.has_path(OTHER, OTHER));
}

#[test]
fn a_run_being_written_shows_its_tracks_and_items_change_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let mut sub = store.subscribe();
    let mut cat = Catalogue::new();
    assert_eq!(cat.tracks().version(), 0);
    let mut w = begin(&store, 1, &[rx("a"), rx("b"), decoded()]);
    assert!(cat.refresh(&store, &sub.take()).expect("refresh"), "three tracks appear");
    let tracks = std::sync::Arc::clone(cat.tracks());
    assert_eq!(tracks.version(), 1);
    assert_eq!(tracks.facts().len(), 3);
    assert_first_facts(&tracks, w.id());

    for i in 0..10i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let changes = sub.take();
    assert!(!changes.is_empty() && !cat.structural(&changes), "{changes:?}");
    let before = alloc::counts();
    let moved = cat.refresh(&store, &changes).expect("refresh");
    assert_eq!(alloc::counts(), before, "item changes allocate nothing");
    assert!(!moved);

    let late = common::track(4, 3, "late", "a", EventsDef::INSTANTS);
    w.add_events_track(&late).expect("track");
    w.push(4, Tick(0), Tick(0), 0, b"y").expect("push");
    let changes = sub.take();
    assert!(cat.structural(&changes), "{changes:?}");
    assert!(cat.refresh(&store, &changes).expect("refresh"));
    assert_eq!(cat.tracks().version(), 2);
    assert_eq!(cat.tracks().get(track_def_id(&late)).expect("late").clock, OTHER);
    assert_eq!(tracks.facts().len(), 3, "a shared version stays as it was");
    assert!(cat.failed().is_empty());
}

/// A result over the sound of file `file`, its input's key `key`.
fn bursts(number: u32, key: u64, file: &str) -> TrackDefOwned {
    let mut sound = common::track(9, 1, "sound", "a", EventsDef::INSTANTS);
    sound.key = ww_tape::TrackKey(key);
    sound.dimensions = vec![ww_tape::DimensionOwned { name: "file".into(), value: file.into() }];
    let mut def = common::track(number, 1, "Sound bursts", "a", EventsDef::INSTANTS);
    def.dimensions = derived_dimensions(&sound, "bursts", 0);
    def
}

/// What tells results of two inputs apart stands by the input's own name for it; the input's key, a number, only where
/// nothing else does.
#[test]
fn results_of_two_inputs_are_named_by_what_a_person_knows_of_the_input() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let mut cat = Catalogue::new();
    let (ice, rain, again) = (bursts(4, 0x9044, "ice.wav"), bursts(5, 0x17, "rain.wav"), bursts(6, 0x18, "rain.wav"));
    let named = |cat: &Catalogue, def: &TrackDefOwned| cat.tracks().get(track_def_id(def)).expect("its facts").display.clone();

    let mut w = begin(&store, 1, &[ice.clone(), rain.clone()]);
    cat.refresh(&store, &store.subscribe().take()).expect("refresh");
    assert_eq!(named(&cat, &ice), "Sound bursts (file=ice.wav)");
    assert_eq!(named(&cat, &rain), "Sound bursts (file=rain.wav)");

    let mut sub = store.subscribe();
    w.add_events_track(&again).expect("track");
    cat.refresh(&store, &sub.take()).expect("refresh");
    assert_eq!(named(&cat, &ice), "Sound bursts (file=ice.wav)");
    assert_eq!(named(&cat, &rain), "Sound bursts (input=key 0x17, file=rain.wav)", "two sounds of one file name");
    assert_eq!(named(&cat, &again), "Sound bursts (input=key 0x18, file=rain.wav)");
}

/// A run kept back is on no lane while it is written, where another run being written is, and has its lane once put.
#[test]
fn a_run_kept_back_shows_no_track_until_it_is_put() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let mut sub = store.subscribe();
    let mut cat = Catalogue::new();
    let options = eventfull_store::RunOptions { kept_back: true, ..options(4, 0) };
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&rx("a")).expect("track");
    w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
    cat.refresh(&store, &sub.take()).expect("refresh");
    assert_eq!(cat.tracks().facts().len(), 0, "written, and on no lane");
    let id = track_def_id(&rx("a"));
    store.put(w.id(), &[id], None, eventfull_store::Aborted::Refuse).expect("put");
    assert!(cat.refresh(&store, &sub.take()).expect("refresh"), "its lane appears");
    assert!(cat.tracks().get(id).is_some(), "shown by the put");
}

#[test]
fn a_closed_run_is_read_from_its_files_and_the_newest_layer_wins() {
    let root = tempfile::tempdir().expect("scratch");
    let id = {
        let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
        let mut w = begin(&store, 1, &[rx("a"), decoded()]);
        w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
        let id = w.id();
        w.close(CloseAs::Closed).expect("close");
        store.set_current(id).expect("current");
        id
    };
    let store = Store::open(&common::project_path(root.path()), session(2)).expect("open");
    let mut sub = store.subscribe();
    let mut cat = Catalogue::new();
    assert!(cat.refresh(&store, &sub.take()).expect("refresh"));
    let tracks = cat.tracks();
    let ids: Vec<TrackId> = tracks.facts().map(|f| f.id).collect();
    let mut want = vec![track_def_id(&rx("a")), track_def_id(&decoded())];
    want.sort();
    assert_eq!(ids, want);
    assert!(tracks.facts().all(|f| !f.live && f.run == id));
    let (d, again) = (store.described(id).expect("described"), store.described(id).expect("described"));
    assert!(std::sync::Arc::ptr_eq(&d, &again), "a closed run's files are read once while they stay as they are");
    assert_eq!(tracks.get(track_def_id(&rx("a"))).expect("rx").display, "link.rx", "one variant only");
    assert!(tracks.has_path(DEV, HOST));
    let told = |tracks| eventfull_store::Change::Project { version: 9, tracks };
    let all = told(eventfull_core::TouchedTracks::All);
    assert!(cat.structural(std::slice::from_ref(&all)), "any track may be");
    assert!(!cat.structural(&[told(eventfull_core::TouchedTracks::NONE)]), "only the version moved");
    assert!(!cat.refresh(&store, &[all]).expect("refresh"), "nothing new");
    assert_eq!(cat.tracks().version(), 1);

    let mut w = begin(&store, 2, &[rx("a")]);
    w.push(1, Tick(0), Tick(0), 0, b"x").expect("push");
    let rerun = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(rerun).expect("current");
    assert!(cat.refresh(&store, &sub.take()).expect("refresh"));
    let tracks = cat.tracks();
    assert_eq!(tracks.get(track_def_id(&rx("a"))).expect("rx").run, rerun, "the newest layer");
    assert_eq!(tracks.get(track_def_id(&decoded())).expect("decoded").run, id, "not in the rerun");
}

crate::common::on_both_layouts! {
fn a_closed_run_shows_its_series_in_chains_of_their_own() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let mut w = begin(&store, 1, &[rx("a")]);
    w.chain = crate::common::own_series();
    let v = crate::series::voltage();
    w.add_series_track(&v, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("series");
    w.push_samples(v.number.get(), &crate::series::wave_i32(100, 1)).expect("samples");
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(id).expect("current");
    let mut cat = Catalogue::new();
    assert!(cat.refresh(&store, &store.subscribe().take()).expect("refresh"));
    let f = cat.tracks().get(track_def_id(&v)).expect("the series is listed");
    assert_eq!(f.kind, TrackShape::Series { channels: 1 });
    let values = f.values.as_ref().expect("a series of numbers has a value type");
    assert_eq!(values.element, ww_tape::ElementDesc::of(ww_tape::Element::I32));
    assert!(!f.live);
}
}

crate::common::on_both_layouts! {
/// Track numbers are each file's own: a series in its stream file under the number an events track has in the project
/// file is listed beside that track, not over it.
fn a_series_in_its_own_chain_and_an_events_track_of_its_number_are_both_listed() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    // the series is number 10: one of these has that number in the project file, whatever the mux's first number
    let events: Vec<TrackDefOwned> = (1..=9).map(|n| common::track(n, 1, &format!("ev.{n}"), "a", EventsDef::INSTANTS)).collect();
    let mut w = begin(&store, 1, &events);
    for n in 1..=9 {
        w.push(n, Tick(0), Tick(0), 0, b"x").expect("push");
    }
    w.chain = crate::common::own_series();
    let v = crate::series::voltage();
    w.add_series_track(&v, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("series");
    w.push_samples(v.number.get(), &crate::series::wave_i32(100, 1)).expect("samples");
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(id).expect("current");
    let mut cat = Catalogue::new();
    assert!(cat.refresh(&store, &store.subscribe().take()).expect("refresh"));
    let mut want: Vec<TrackId> = events.iter().chain([&v]).map(track_def_id).collect();
    want.sort();
    let ids: Vec<TrackId> = cat.tracks().facts().map(|f| f.id).collect();
    assert_eq!(ids, want);
}
}

crate::common::on_both_layouts! {
/// A closed run of a series in a chain of its own and nothing else lists the series: its clock is defined in that
/// chain alone.
fn a_closed_run_of_one_series_shows_it() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let mut w = begin(&store, 1, &[]);
    w.chain = crate::common::own_series();
    let v = crate::series::voltage();
    w.add_series_track(&v, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("series");
    w.push_samples(v.number.get(), &crate::series::wave_i32(100, 1)).expect("samples");
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(id).expect("current");
    let mut cat = Catalogue::new();
    assert!(cat.refresh(&store, &store.subscribe().take()).expect("refresh"));
    let f = cat.tracks().get(track_def_id(&v)).expect("the series is listed");
    assert_eq!((f.kind, f.clock), (TrackShape::Series { channels: 1 }, HOST));
}
}

crate::common::on_both_layouts! {
/// Hints given before their track is added: in the catalogue at the track's first sighting, live and from the files,
/// in a series' own chain and in the backfill run's copy of a track. Once per track, never after its add.
fn a_producers_hints_come_with_its_tracks() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let mut sub = store.subscribe();
    let mut cat = Catalogue::new();
    let mut w = begin(&store, 1, &[]);
    let hidden = TrackHints { shown: ShownHint::Hidden, ..TrackHints::default() };
    let over = TrackHints {
        place: PlaceHint::Over(track_def_id(&rx("a"))),
        shown: ShownHint::Shown,
        size: SizeClass::Small,
        colour: Some(eventfull_core::ColourHint::named(eventfull_core::ColourFamily::Sensors, "front_left")),
    };
    let large = TrackHints { size: SizeClass::Large, ..TrackHints::default() };
    let v = crate::series::voltage();
    w.hint(track_def_id(&rx("a")), hidden).expect("hint");
    w.hint(track_def_id(&decoded()), over).expect("hint");
    w.hint(track_def_id(&v), large).expect("hint");
    let again = w.hint(track_def_id(&decoded()), hidden).expect_err("once per track");
    assert!(matches!(again, StoreError::Refused(Refused::HintedBefore { .. })), "{again:?}");
    for t in [rx("a"), rx("b"), decoded()] {
        w.add_events_track(&t).expect("track");
    }
    w.add_series_track(&v, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("series");
    let late = w.hint(track_def_id(&rx("b")), hidden).expect_err("after the add");
    assert!(matches!(late, StoreError::Refused(Refused::HintAfterAdd { .. })), "{late:?}");

    let want = |tracks: &Tracks| {
        let hints = |t: &TrackDefOwned| tracks.get(track_def_id(t)).expect("listed").hints;
        assert_eq!(hints(&rx("a")), hidden);
        assert_eq!(hints(&rx("b")), TrackHints::default(), "none given");
        assert_eq!(hints(&decoded()), over);
        assert_eq!(hints(&v), large, "a series in a chain of its own");
    };
    assert!(cat.refresh(&store, &sub.take()).expect("refresh"));
    want(cat.tracks());

    // a late item takes the track to the backfill run, hints and all
    w.push(1, Tick(10), Tick(10), 0, b"x").expect("push");
    w.push(1, Tick(5), Tick(5), 0, b"late").expect("push");
    w.push_samples(v.number.get(), &crate::series::wave_i32(100, 1)).expect("samples");
    let id = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.as_ref().expect("a backfill run").id;
    assert_eq!(store.described(backfill).expect("backfill").hints.get(&track_def_id(&rx("a"))), Some(&hidden));
    store.set_current(id).expect("current");
    drop(store);

    let store = Store::open(&common::project_path(root.path()), session(2)).expect("open");
    let mut cat = Catalogue::new();
    assert!(cat.refresh(&store, &store.subscribe().take()).expect("refresh"));
    assert!(cat.tracks().facts().all(|f| !f.live));
    want(cat.tracks());
}
}

/// Where a track's items come from (CORE-200): given before or after its add, a later origin replacing an earlier
/// one, in the catalogue live and from the files; each run keeps its own, the track's identity the same. Rows past
/// the limits are refused.
#[test]
fn a_tracks_origin_is_kept_per_run_beside_its_identity() {
    let rows = |pairs: &[(&str, &str)]| pairs.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect::<Vec<_>>();
    let first = rows(&[("serial", "0042"), ("firmware", "portwright 0.5.0")]);
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let mut cat = Catalogue::new();
    let mut w = begin(&store, 1, &[]);
    let (a, b) = (track_def_id(&rx("a")), track_def_id(&rx("b")));
    w.origin(a, &rows(&[("serial", "0001")])).expect("before the add");
    w.add_events_track(&rx("a")).expect("track");
    w.add_events_track(&rx("b")).expect("track");
    w.origin(a, &first).expect("a later origin");
    w.origin(b, &rows(&[("file", "b.csv")])).expect("after the add");
    let refused = |pairs: Vec<(String, String)>| {
        let e = w.origin(b, &pairs).expect_err("past the limits");
        assert!(matches!(e, StoreError::Refused(Refused::BadOrigin { .. })), "{e:?}");
    };
    refused(rows(&[("", "x")]));
    refused(rows(&[("serial", "1"), ("serial", "2")]));
    refused(rows(&[("serial", &"9".repeat(eventfull_core::TRACK_ORIGIN_VALUE_MAX + 1))]));
    refused((0..=eventfull_core::TRACK_ORIGIN_ROWS_MAX).map(|i| (format!("n{i}"), String::new())).collect());

    let want = |tracks: &Tracks| {
        assert_eq!(tracks.get(a).expect("listed").origin, first, "the later origin, rows in order");
        assert_eq!(tracks.get(b).expect("listed").origin, rows(&[("file", "b.csv")]));
    };
    assert!(cat.refresh(&store, &store.subscribe().take()).expect("refresh"));
    want(cat.tracks());
    let one = w.id();
    w.close(CloseAs::Closed).expect("close");

    let w = begin(&store, 2, &[rx("a")]);
    w.origin(a, &rows(&[("serial", "0043")])).expect("another device");
    let two = w.id();
    w.close(CloseAs::Closed).expect("close");
    let origin = |run| store.described(run).expect("described").track_origins.get(&a).cloned();
    assert_eq!(origin(one), Some(first.clone()), "the first run keeps its device");
    assert_eq!(origin(two), Some(rows(&[("serial", "0043")])), "the second run its own, on the same track");
    store.set_current(one).expect("current");
    drop(store);

    let store = Store::open(&common::project_path(root.path()), session(2)).expect("open");
    let mut cat = Catalogue::new();
    assert!(cat.refresh(&store, &store.subscribe().take()).expect("refresh"));
    let origin = |run| store.described(run).expect("described").track_origins.get(&a).cloned();
    assert_eq!(origin(one), Some(first), "from the files");
    let facts = cat.tracks().get(a).expect("listed");
    assert_eq!(Some(facts.origin.clone()), origin(facts.run), "the origin of the run the facts are of");
}

/// The last of many origins and notes of a track counts, read from the files and after a reopen that gives one more
/// (CORE-200, AX-30), also one given before with others between.
#[test]
fn the_last_origin_and_note_count_after_a_close_and_a_reopen() {
    let row = |n: i64| vec![("serial".to_owned(), n.to_string())];
    let give = |w: &common::W<StoreWriter>, id: TrackId, n: i64| {
        w.origin(id, &row(n)).expect("origin");
        w.note(id, TickSpan::instant(Tick(n)), &format!("note {n}")).expect("note");
    };
    let root = tempfile::tempdir().expect("scratch");
    let a = track_def_id(&rx("a"));
    let want = |run: RunId, n: i64| {
        let store = Store::open(&common::project_path(root.path()), session(2)).expect("open");
        let d = store.described(run).expect("described");
        assert_eq!(d.track_origins.get(&a), Some(&row(n)));
        assert_eq!(d.track_notes.get(&a).map(|note| note.text.clone()), Some(format!("note {n}")));
    };
    let store = Store::open(&common::project_path(root.path()), session(1)).expect("open");
    let w = begin(&store, 1, &[rx("a")]);
    let run = w.id();
    (0..8).for_each(|n| give(&w, a, n));
    w.close(CloseAs::Closed).expect("close");
    drop(store);
    want(run, 7);
    // the first again, then a new one: each above what the file holds
    for n in [0, 8] {
        let store = Store::open(&common::project_path(root.path()), session(3)).expect("open");
        let w = common::W::new(store.reopen(run, options(4, 0)).expect("reopen"));
        give(&w, a, n);
        w.close(CloseAs::Closed).expect("close");
        drop(store);
        want(run, n);
    }
}

/// A bank of signals is told of in each run that has it, with its label, its clock and whether it is being written.
#[test]
fn banks_are_listed_in_each_run_that_has_them() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    let begin = |seed| {
        let mut w = store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin");
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        let bank = w.add_bank_track(&banks::def(2), Tick(0), BankOptions::default()).expect("a bank");
        (w, bank)
    };
    let (mut cat, mut sub) = (Catalogue::new(), store.subscribe());
    cat.refresh(&store, &sub.take()).expect("refresh");
    assert_eq!(cat.tracks().banks(), []);
    let (mut older, bank) = begin(7);
    let first = older.id();
    store.set_current(first).expect("current");
    let id = bank.id();
    let mut listed = || -> Vec<_> {
        cat.refresh(&store, &sub.take()).expect("refresh");
        let banks = cat.tracks().banks();
        banks.iter().map(|b| (b.id, b.run, b.live, b.is_newest, b.clock)).collect()
    };
    assert_eq!(listed(), [(id, first, true, true, HOST)], "told while it is written");
    drop(bank);
    older.close(CloseAs::Closed).expect("closed");
    let (mut newer, bank) = begin(8);
    let second = newer.id();
    // over some ticks only: the older run shows at the others
    let some = ClockSpan {
        clock: HOST,
        span: TickSpan::new(Tick(0), Tick(10)).expect("ordered"),
    };
    store.put(second, &[id], Some(some), Aborted::Refuse).expect("put");
    assert_eq!(
        listed(),
        [(id, second, true, true, HOST), (id, first, false, false, HOST)],
        "the newest run's first"
    );
    drop(bank);
    newer.close(CloseAs::Closed).expect("closed");
    assert!(listed().iter().all(|b| !b.2), "none is written any more");
}
