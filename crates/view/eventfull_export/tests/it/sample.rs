//! The sample project: a closed run with a track of text items on the host's clock, and a view of its threads.

use std::convert::Infallible;

use eventfull_core::{
    Actor, ActorDefOwned, ActorId, ActorKind, AnchorOwned, CallOwned, ClockKey, CommentOwned, Ends, EntryRef, EventsDef, ItemRef,
    ProducerOwned, RunId, RunRecordOwned, ThreadState, Tick, TickSpan, TrackId, UserItemOwned,
};
use eventfull_export::Export;
use eventfull_store::{CloseAs, RunOptions, Store, StoreOptions, ThreadFilter};
use eventfull_time::{Clock, ClockOrigin, Rate};
use eventfull_view::comments::{AnchorEnv, CommentFilter, CommentView};
use eventfull_view::typed;
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

pub const HOST: ClockKey = ClockKey(0x4057);
pub const DEV: ClockKey = ClockKey(0xde7);
pub const ANA: Actor = Actor { id: ActorId(1), session: 1 };
pub const BO: Actor = Actor { id: ActorId(2), session: 2 };
pub const INA: Actor = Actor { id: ActorId(3), session: 3 };

/// The 1 GHz host clock, counted from boot.
pub fn host_clock() -> Clock {
    clock(ClockOrigin::Boot)
}

pub fn clock(origin: ClockOrigin) -> Clock {
    Clock::with_tick_resolution(HOST, origin, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

/// A new project with the three actors defined.
pub fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()).expect("a store");
    for (actor, name) in [(ANA, "Ana"), (BO, "Bo"), (INA, "Ina")] {
        let def = ActorDefOwned { id: actor.id, name: name.into(), kind: ActorKind::Person };
        store.call_as(actor, CallOwned::DefineActor(def)).expect("defined");
    }
    (dir, store)
}

/// A closed, current run of track `rx.frames` holding a text item every second.
pub fn run(store: &Store) -> (RunId, TrackId) {
    let items = [(0, "boot"), (1, "arm"), (2, "frame `7` late"), (3, "reset")];
    run_of(store, RunOptions::deterministic(), &items)
}

/// As [run], but "late one" at 2 s comes after the items around it were sealed: the backfill run holds it. Its name is
/// given last, as an item of that run.
pub fn late_run(store: &Store) -> (RunId, TrackId, ItemRef) {
    let mut options = RunOptions::deterministic();
    options.chunk_items = 2;
    options.window = 0;
    let items = [(0, "boot"), (1, "arm"), (3, "send"), (4, "reset"), (2, "late one")];
    let (run, track) = run_of(store, options, &items);
    let joined = store.read_joined(run).expect("the run");
    let reads = joined.events(track).expect("reads");
    let (backfill, ordinal) = reads.item(2).expect("reads").expect("the late item");
    assert_ne!(backfill, run, "the item at 2 s came late");
    (run, track, ItemRef { run: backfill, track, ordinal })
}

/// A closed, current run of track `rx.frames` of `items`, each at its second, pushed in the order given.
fn run_of(store: &Store, options: RunOptions, items: &[(i64, &str)]) -> (RunId, TrackId) {
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "test".into(),
            version: FullVersionOwned::new("eventfull_export".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut w = store.begin_run(&record, options).expect("begun");
    let number = w.add_clock(&host_clock()).expect("a clock");
    let def = TrackDefOwned {
        number: ww_tape::TrackNum::MIN,
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx.frames")]),
        clock: ww_tape::ClockNum::new(number),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "a".into() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(1)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: "rx.frames".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    };
    let mut track = w.add_events_track(&def).expect("a track");
    for &(second, text) in items {
        let at = Tick(second * 1_000_000_000);
        track.push(at, at, 0, text.as_bytes()).expect("pushed");
    }
    let track_id = track.id();
    drop(track);
    let id = w.id();
    w.close(CloseAs::Closed).expect("closed");
    store.set_current(id).expect("current");
    (id, track_id)
}

/// A comment of `text` posted by `actor`: a thread on `anchors`, or a reply to `parent`.
pub fn post(
    store: &Store,
    actor: Actor,
    anchors: Vec<AnchorOwned>,
    parent: Option<EntryRef>,
    text: &str,
    tags: &[&str],
    state: Option<ThreadState>,
) -> EntryRef {
    let comment = CommentOwned {
        text: text.into(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        state,
    };
    let payload = typed("Comment", &comment).expect("encodes");
    store
        .call_made_as(actor, |_, id| {
            Ok::<_, Infallible>(CallOwned::PutItem(UserItemOwned {
                id,
                anchors,
                parent,
                payload,
                based_on: None,
                attachments: Vec::new(),
            }))
        })
        .expect("put")
}

pub fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

/// A host whose tracks count [HOST] and whose clocks have no map.
struct Env;

impl AnchorEnv for Env {
    fn track_clock(&self, _: TrackId) -> Option<ClockKey> {
        Some(HOST)
    }

    fn map(&self, _: TickSpan, _: ClockKey, _: ClockKey) -> Option<TickSpan> {
        None
    }

    fn item_span(&self, item: &ItemRef) -> Option<TickSpan> {
        let at = i64::try_from(item.ordinal).ok()? * 1_000_000_000;
        Some(span(at, at))
    }
}

/// A view on [HOST] refreshed against `store`, holding the threads `filter` passes.
pub fn view(store: &Store, filter: ThreadFilter) -> CommentView {
    let mut view = CommentView::new(HOST);
    view.set_filter(CommentFilter { threads: filter, ..CommentFilter::default() });
    view.refresh(store, None, &Env).expect("read");
    view
}

/// The CSV of the threads of `store` that `filter` passes.
pub fn csv_of(store: &Store, filter: ThreadFilter) -> String {
    let view = view(store, filter);
    eventfull_export::csv(&Export { view: &view, clock: &host_clock() }).expect("exported")
}
