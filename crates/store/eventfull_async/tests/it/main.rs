//! eventfull_async's futures, polled by hand with a counting waker: each test fixes the order of polls, pushes and
//! drops and asserts which poll is Ready and how many wakes came, with no runtime and no real time deciding it. One
//! tokio test per future then checks a wake from another thread while the task waits.

mod changed;
mod items;
mod runtime;

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Wake, Waker};

use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_store::{EventsOptions, EventsWriter, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// A waker that counts its wakes.
#[derive(Default)]
struct Counter(AtomicUsize);

impl Wake for Counter {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A counting waker and the count.
struct Poller {
    count: Arc<Counter>,
    waker: Waker,
}

impl Poller {
    fn new() -> Self {
        let count = Arc::new(Counter::default());
        Self { waker: Waker::from(Arc::clone(&count)), count }
    }

    fn wakes(&self) -> usize {
        self.count.0.load(Ordering::SeqCst)
    }

    fn poll<F: Future + Unpin>(&self, f: &mut F) -> Poll<F::Output> {
        Pin::new(f).poll(&mut Context::from_waker(&self.waker))
    }
}

/// A store in a scratch folder with one live run and one events track of reorder window 0 (every item final at once).
struct Live {
    _dir: tempfile::TempDir,
    store: Store,
    writer: StoreWriter,
    track: EventsWriter,
}

impl Live {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("scratch");
        let store = Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
        let record = RunRecordOwned {
            producer: ProducerOwned {
                id: "async-test".into(),
                version: FullVersionOwned::new("eventfull_async".into(), VersionOwned::new(0, 1, 0)),
                git_sha: "0".into(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let mut writer = store.begin_run(&record, RunOptions::deterministic()).expect("run");
        writer
            .add_clock(
                &Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("clock"),
            )
            .expect("clock added");
        let def = TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(0xa5c, &[ww_tape::Segment::Name("rx")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: vec![DimensionOwned { name: "input".into(), value: "1".into() }],
            items: ww_tape::ItemsOwned::WireWeaver {
                api: FullVersionOwned::new("async-test".into(), VersionOwned::new(1, 0, 0)),
                bundle: vec![],
                path: vec![UNib32(1)],
                keys: vec![],
                item: None,
                wire: Some(ww_tape::WireVersion::new(1, 0)),
            },
            label: "rx".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        };
        let track = writer
            .add_events_track_with(&def, EventsOptions { window: Some(0), ..Default::default() })
            .expect("track");
        Self { _dir: dir, store, writer, track }
    }

    fn push(&mut self, tick: i64) {
        self.track.push(Tick(tick), Tick(tick), 0, &[1, 2, 3]).expect("pushed");
    }
}
