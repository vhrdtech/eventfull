//! A small made-up project in memory.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{
    AnchorOwned, CallOwned, DeleteItem, Ends, EntryRef, EventsDef, OnOwned, Place, ProducerOwned, RunId, RunRecordOwned, TrackId,
    UserItemOwned,
};
use eventfull_marks_api::LaneKey;
use eventfull_store::{Aborted, CloseAs, EventsWriter, MemoryBound, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockMap, ClockOrigin, ClockSpan, MapSegment, Rate, Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned, TypedItemOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// The clock of every track but those of [DEVICE].
pub const HOST: ClockKey = ClockKey(0x40);
/// The clock of [World::on_device], mapped to [HOST].
pub const DEVICE: ClockKey = ClockKey(0xde);

const BYTES_MAX: u64 = 256 << 20;

/// A project in memory and what was written into it.
pub struct World {
    /// The store.
    pub store: Arc<Store>,
}

impl std::fmt::Debug for World {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("World").finish_non_exhaustive()
    }
}

fn clock(key: ClockKey, label: &str) -> Clock {
    Clock::with_tick_resolution(key, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), label.into()).expect("a clock")
}

fn track_def(n: u32, clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(n),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: n.to_string() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("made_up".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(n)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: format!("rx[{n}]"),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Track `n` of every run.
pub fn track(n: u32) -> TrackId {
    eventfull_store::describe::track_def_id(&track_def(n, 1))
}

/// The lane of track `n`.
pub fn lane(n: u32) -> LaneKey {
    track(n).into()
}

fn record(seed: u64, pad: usize) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "made_up".into(),
            version: FullVersionOwned::new("made_up".into(), VersionOwned::new(1, 0, 0)),
            git_sha: format!("{seed:x}{}", "0".repeat(pad)),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// A run being written.
pub struct Writing {
    writer: StoreWriter,
    /// By the number of their track
    events: BTreeMap<u32, EventsWriter>,
}

impl std::fmt::Debug for Writing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Writing").finish_non_exhaustive()
    }
}

impl Writing {
    /// The run.
    pub fn id(&self) -> RunId {
        self.writer.id()
    }

    /// An item of `payload` at each of `starts` on track `n`.
    pub fn push(&mut self, n: u32, starts: Range<i64>, payload: &[u8]) {
        let events = self.events.get_mut(&n).expect("a track of the run");
        for t in starts {
            events.push(Tick(t), Tick(t), 0, payload).expect("pushed");
        }
    }

    /// Closes it.
    pub fn close(mut self) -> RunId {
        let id = self.id();
        self.events.clear();
        self.writer.close(CloseAs::Closed).expect("closed");
        id
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    /// A project with nothing in it.
    pub fn new() -> Self {
        let bound = MemoryBound::keeping(BYTES_MAX, BYTES_MAX);
        Self {
            store: Arc::new(Store::memory(StoreOptions::deterministic(), bound).expect("a store in memory")),
        }
    }

    /// Begins run `seed` with tracks 1 and up to `tracks` on [HOST], its record `pad` bytes longer.
    pub fn begin(&self, seed: u64, tracks: u32, pad: usize) -> Writing {
        let options = RunOptions {
            chunk_items: 64,
            embed_bundles: false,
            ..RunOptions::deterministic()
        };
        let mut writer = self.store.begin_run(&record(seed, pad), options).expect("begun");
        writer.add_clock(&clock(HOST, "host")).expect("a clock");
        let events = (1..=tracks).map(|n| (n, writer.add_events_track(&track_def(n, 1)).expect("a track"))).collect();
        Writing { writer, events }
    }

    /// Shows every track of `run`.
    pub fn show(&self, run: RunId) {
        self.store.set_current(run).expect("put");
    }

    /// Shows track `n` of `run` alone.
    pub fn show_one(&self, run: RunId, n: u32) {
        self.store.put(run, &[track(n)], None, Aborted::Refuse).expect("put");
    }

    /// Shows track `n` of `run` within `range` of [HOST] alone.
    pub fn show_within(&self, run: RunId, n: u32, range: Range<i64>) {
        let span = TickSpan::new(Tick(range.start), Tick(range.end)).expect("ordered");
        self.store
            .put(run, &[track(n)], Some(ClockSpan { clock: HOST, span }), Aborted::Refuse)
            .expect("put");
    }

    /// Run `seed` closed and shown, with an item of 8 bytes at each of `starts` on each of its `tracks`.
    pub fn closed(&self, seed: u64, tracks: u32, starts: Range<i64>) -> RunId {
        let id = self.unshown(seed, tracks, starts);
        self.show(id);
        id
    }

    /// As [closed](Self::closed), but no lane shows it yet.
    pub fn unshown(&self, seed: u64, tracks: u32, starts: Range<i64>) -> RunId {
        let mut run = self.begin(seed, tracks, 0);
        for n in 1..=tracks {
            for t in starts.clone() {
                run.push(n, t..t + 1, &t.to_le_bytes());
            }
        }
        run.close()
    }

    /// A run closed and shown with track `n` alone, on [DEVICE], and the map from there to [HOST].
    pub fn on_device(&self, seed: u64, n: u32, starts: Range<i64>) -> RunId {
        let options = RunOptions { embed_bundles: false, ..RunOptions::deterministic() };
        let mut writer = self.store.begin_run(&record(seed, 0), options).expect("begun");
        writer.add_clock(&clock(HOST, "host")).expect("a clock");
        writer.add_clock(&clock(DEVICE, "device")).expect("a clock");
        let same = MapSegment {
            a0: Tick(0),
            a1: Some(Tick(1000)),
            b0: Tick(0),
            slope: Ratio64::ONE,
            error: 0,
        };
        writer.add_map(&ClockMap::new(DEVICE, HOST, vec![same]).expect("a map")).expect("a map");
        let events = [(n, writer.add_events_track(&track_def(n, 2)).expect("a track"))].into();
        let mut run = Writing { writer, events };
        run.push(n, starts, b"device");
        let id = run.close();
        self.show(id);
        id
    }

    /// The id that user item `n` is written by.
    pub fn item_id(&self, n: u64) -> EntryRef {
        EntryRef::Project(eventfull_core::ProjectRef { project: self.store.project().id(), ordinal: (1 << 40) + n })
    }

    /// Writes `item`. Answers from now on have it.
    pub fn write(&self, item: UserItemOwned) {
        self.store.call(CallOwned::PutItem(item)).expect("written");
    }

    /// Takes item `id` away.
    pub fn delete(&self, id: EntryRef) {
        self.store.call(CallOwned::DeleteItem(DeleteItem { id })).expect("deleted");
    }
}

/// A marker that says `text`, at `at` on [HOST]: on track `n`, or on time alone.
pub fn marker(id: EntryRef, n: Option<u32>, at: i64, text: &str) -> UserItemOwned {
    let on = n.map_or(OnOwned::Time, |n| OnOwned::Track(track(n)));
    UserItemOwned {
        id,
        anchors: vec![AnchorOwned { clock: HOST, place: Place::At(Tick(at)), on, run: None }],
        parent: None,
        payload: TypedItemOwned {
            ty: eventfull_core::type_ref_owned("Marker"),
            value: text.as_bytes().to_vec(),
        },
        based_on: None,
        attachments: Vec::new(),
    }
}

/// What answers `to` with `text`.
pub fn reply(id: EntryRef, to: EntryRef, text: &str) -> UserItemOwned {
    UserItemOwned {
        anchors: Vec::new(),
        parent: Some(to),
        ..marker(id, None, 0, text)
    }
}
