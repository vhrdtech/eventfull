//! A project with two recordings, and what must hold of them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_feed_api::{Input, RunId as FeedRun};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, EventsOptions, MemoryBound, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{At, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Mapped, Rate, Rounding, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::samples::Scalar;
use ww_tape::{
    ClockNum, ElementDesc, Ends, EventsDef, GridDefOwned, ItemNum, ItemsOwned, Magnitude, Ratio64, Segment, TrackDefOwned, TrackKindOwned,
    TrackNum, TrackRepeat, track_key,
};
use ww_version::{FullVersionOwned, VersionOwned};

use super::steps::{Kind, Recording};

/// The bytes a store in memory holds: more than every run of a module may write together. Past them it refuses, and drops nothing.
const MEMORY_MAX: u64 = 160 << 20;

/// Items and bytes of a chunk: few, so a short run has sealed chunks and an open one.
const CHUNK_ITEMS: u32 = 8;
const CHUNK_BYTES: usize = 1000;

/// How far device 2 is ahead of device 1, as recording 2 says.
const AHEAD: Tick = Tick(1000);

/// Items of each recording.
const RECORDED: i64 = 20;

pub(super) const DEVICES: [ClockKey; 2] = [ClockKey(11), ClockKey(12)];

/// Where the conversions between the devices are looked at.
const LOOKED_AT: [i64; 9] = [i64::MIN, i64::MIN + 1, -1, 0, 1, 5000, 777_000, i64::MAX - 1, i64::MAX];

/// The name of the track of recording 1.
pub(super) const RECORDED_NAME: &str = "recorded 1";

pub(super) fn clock(key: ClockKey, label: &str, hertz_exponent: i8) -> Clock {
    let rate = Rate::new(Magnitude::pow10(hertz_exponent));
    Clock::with_tick_resolution(key, ClockOrigin::Boot, rate, label.into()).expect("a clock")
}

/// The clock of device `key`, as the recordings have it.
pub(super) fn device(key: ClockKey) -> Clock {
    clock(key, &format!("device {}", key.0), 9)
}

/// A signal of a byte, and one that no step says anything of.
fn bank() -> LevelsDefOwned {
    let signal = |width| SignalDefOwned {
        width: UNib32(width),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    LevelsDefOwned {
        signals: [8, 1].map(signal).to_vec(),
        scopes: vec![],
        names: vec![],
        value_names: vec![],
        early: 0,
    }
}

pub(super) fn track_def(number: u8, name: &str, clock: u8, kind: Kind) -> TrackDefOwned {
    let (scalar, track_kind) = match kind {
        Kind::Events => (Scalar::U8, TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags: true })),
        Kind::Series => {
            let grid = GridDefOwned {
                channels: UNib32(1),
                period: Ratio64::ONE,
                scale: Magnitude::ONE,
                summaries: None,
                media: None,
                axes: vec![],
            };
            (Scalar::I16, TrackKindOwned::Series(grid))
        }
        Kind::Bank => (Scalar::U8, TrackKindOwned::Levels(bank())),
    };
    let items = match kind {
        Kind::Bank => ItemsOwned::RawBytes,
        _ => ItemsOwned::Numbers { element: ElementDesc::of_scalar(scalar, 1), unit: None },
    };
    TrackDefOwned {
        number: TrackNum::new(u32::from(number)),
        key: track_key(0xfeed, &[Segment::Name(name)]),
        clock: ClockNum::new(u32::from(clock)),
        dimensions: vec![],
        items,
        label: name.into(),
        repeat: TrackRepeat::Stream,
        kind: track_kind,
        owner: [0; 32],
        relations: vec![],
        defined_twice: false,
    }
}

/// Times of one device, each with what a project says of it on the clock of the other; None where it says nothing.
type Conversions = Vec<(At, Option<Mapped>)>;

/// What a project says that no module wrote into, without and with recording 1 hidden, each without and with recording 2.
type Untouched = [[Conversions; 2]; 2];

type Held = Vec<(i64, i64, u32, Vec<u8>)>;

struct Recorded {
    run: RunId,
    track: TrackId,
    items: Held,
    hidden: bool,
}

/// A store with two recordings.
///
/// Recording 1 has the clock of device 1. Recording 2 has both clocks and the map between them, and its track is on the
/// clock of device 2.
pub(super) struct Project {
    pub store: Arc<Store>,
    /// None in memory
    file: Option<PathBuf>,
    recorded: [Recorded; 2],
}

impl Project {
    /// A project in the file `project.wwt` of `folder`, in memory without one.
    pub fn new(folder: Option<&Path>) -> Self {
        let file = folder.map(|f| f.join("project.wwt"));
        let store = match &file {
            Some(file) => open(file),
            None => Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(MEMORY_MAX, MEMORY_MAX)).expect("a memory store"),
        };
        let recorded = [record(&store, RECORDED_NAME, &DEVICES[..1]), record(&store, "recorded 2", &DEVICES)];
        Self { store: Arc::new(store), file, recorded }
    }

    /// Closes the store and opens it again, where it is a file.
    pub fn reopen(&mut self) {
        if let Some(file) = &self.file {
            self.close();
            self.store = Arc::new(open(file));
        }
    }

    pub fn close(&self) {
        self.store.close().expect("the store closes");
    }

    pub fn begin(&self, name: &str) -> StoreWriter {
        begin(&self.store, name)
    }

    /// A track of each recording, as a module is given them.
    pub fn inputs(&self) -> Vec<Input> {
        let inputs = (1..).zip(&self.recorded).map(|(number, r)| Input {
            track: TrackNum::new(number),
            run: feed_run(r.run),
            first_item: ItemNum::ZERO,
            by_module: false,
        });
        inputs.collect()
    }

    fn of(&self, which: Recording) -> &Recorded {
        let [one, two] = &self.recorded;
        match which {
            Recording::One => one,
            Recording::Two => two,
        }
    }

    pub fn run_of(&self, which: Recording) -> RunId {
        self.of(which).run
    }

    pub fn hide(&mut self, which: Recording) {
        let [one, two] = &mut self.recorded;
        let recorded = match which {
            Recording::One => one,
            Recording::Two => two,
        };
        if !recorded.hidden {
            self.store.delete_run(recorded.run).expect("a recording that nothing shows can be hidden");
            recorded.hidden = true;
        }
    }

    pub fn show_all(&mut self) {
        for recorded in self.recorded.iter_mut().filter(|r| r.hidden) {
            self.store.restore_run(recorded.run).expect("a hidden recording can be shown again");
            recorded.hidden = false;
        }
    }

    /// What a project with these recordings says where no module wrote into it: made with the first call, never changed after it.
    fn untouched() -> &'static Untouched {
        static UNTOUCHED: OnceLock<Untouched> = OnceLock::new();
        UNTOUCHED.get_or_init(Self::untouched_anew)
    }

    fn untouched_anew() -> Untouched {
        [false, true].map(|one| {
            [false, true].map(|two| {
                let mut project = Self::new(None);
                for (which, hidden) in [(Recording::One, one), (Recording::Two, two)] {
                    if hidden {
                        project.hide(which);
                    }
                }
                project.conversions()
            })
        })
    }

    /// Panics unless a new project that no module wrote into says what the kept answers do.
    pub fn check_untouched() {
        assert_eq!(*Self::untouched(), Self::untouched_anew(), "two projects with the same recordings say the same");
    }

    /// Hides here what is hidden in `other`.
    pub fn hide_as(&mut self, other: &Self) {
        for which in [Recording::One, Recording::Two] {
            if other.of(which).hidden {
                self.hide(which);
            }
        }
    }

    fn conversions(&self) -> Conversions {
        let graph = self.store.clock_graph().expect("the project has a clock graph");
        let [one, two] = DEVICES;
        let mut all = Vec::new();
        for (from, to) in [(one, two), (two, one)] {
            for tick in LOOKED_AT {
                let at = At::new(from, Tick(tick));
                all.push((at, graph.convert(at, to, Rounding::Floor).ok().map(|c| c.mapped)));
            }
        }
        all
    }

    /// Panics unless the recordings say what they do in a project that no module wrote into, with the same recordings hidden.
    pub fn check_recordings(&self, who: &str) {
        let [one, two] = &self.recorded;
        let [[none_hidden, two_hidden], [one_hidden, both_hidden]] = Self::untouched();
        let untouched = match (one.hidden, two.hidden) {
            (false, false) => none_hidden,
            (false, true) => two_hidden,
            (true, false) => one_hidden,
            (true, true) => both_hidden,
        };
        for ((at, got), (_, want)) in self.conversions().iter().zip(untouched) {
            assert_eq!(got, want, "{who}: {at:?} on the clock of the other device");
        }
        for recorded in self.recorded.iter().filter(|r| !r.hidden) {
            let items = items(&self.store, recorded.run, recorded.track);
            assert_eq!(items, recorded.items, "{who}: the items of a recording");
        }
    }

    /// Panics unless the definitions of `run` name no source beside it and `sources`, and no device otherwise than the
    /// recordings do.
    pub fn check_definitions(&self, who: &str, run: RunId, sources: &[Input]) {
        let described = self.store.described(run).expect("the run has definitions");
        assert!(described.by_module(), "{who}: the run is not marked as made by a module");
        for def in described.tracks.values() {
            let own = def.owner == [0; 32] || def.owner == run.to_tape().0;
            let known = own || sources.iter().any(|i| run_of(i.run).to_tape().0 == def.owner);
            assert!(known, "{who}: track {} says that its items are of another run: {:?}", def.label, def.owner);
        }
        for clock in described.clocks.values().filter(|c| DEVICES.contains(&c.key())) {
            assert_eq!(*clock, device(clock.key()), "{who}: the clock of a device is defined another way");
        }
    }
}

pub(super) fn feed_run(run: RunId) -> FeedRun {
    FeedRun { record: run.record, nonce: run.nonce }
}

pub(super) fn run_of(run: FeedRun) -> RunId {
    RunId { record: run.record, nonce: run.nonce }
}

fn open(file: &Path) -> Store {
    Store::open(file, StoreOptions::deterministic()).expect("the project file opens")
}

fn begin(store: &Store, name: &str) -> StoreWriter {
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("eventfull_module_trial".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: vec![],
        covers_parts: vec![],
    };
    let options = RunOptions {
        chunk_items: CHUNK_ITEMS,
        chunk_bytes: CHUNK_BYTES,
        ..RunOptions::deterministic()
    };
    store.begin_run(&record, options).expect("a run begins")
}

/// A recording with `clocks`, the first one mapped to the second, and events on the last one.
fn record(store: &Store, name: &str, clocks: &[ClockKey]) -> Recorded {
    let mut writer = begin(store, name);
    let mut last = 0;
    for key in clocks {
        last = writer.add_clock(&device(*key)).expect("a clock");
    }
    if let [from, to] = clocks {
        let map = ClockMap::new(*from, *to, vec![MapSegment::offset(Tick(0), AHEAD)]).expect("a map");
        writer.add_map(&map).expect("the map");
    }
    let def = track_def(1, name, u8::try_from(last).expect("a clock or two"), Kind::Events);
    let options = EventsOptions { window: Some(0), ..EventsOptions::default() };
    let mut events = writer.add_events_track_with(&def, options).expect("a track");
    for i in 0..RECORDED {
        events.push(Tick(i * 10), Tick(i * 10 + 3), 1, &i.to_le_bytes()).expect("an event");
    }
    drop(events);
    let run = writer.id();
    writer.close(CloseAs::Closed).expect("the recording closes");
    let track = track_def_id(&def);
    let items = items(store, run, track);
    assert_eq!(items.len(), usize::try_from(RECORDED).expect("a few"), "the recording holds what was written");
    Recorded { run, track, items, hidden: false }
}

fn items(store: &Store, run: RunId, track: TrackId) -> Held {
    let reader = store.read_run(run).expect("the recording reads");
    let read = reader.chain_of(track).items(track, None).expect("its items read");
    assert!(read.stopped.is_none(), "its items read to the end");
    read.items.into_iter().map(|i| (i.start, i.end, i.flags, i.payload)).collect()
}
