//! A store with a run and its packet tracks.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_packets::{KEYS, PACKETS, PacketTrackDefs, PacketTrackSpec, PacketWriter, Recovered, TrackIds};
use eventfull_store::{RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
use exact_units::Magnitude;
use ww_version::{FullVersionOwned, VersionOwned};

pub const MEDIA: ClockKey = ClockKey(0x3ed1a);

pub fn run_record(seed: u64) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "packets".into(),
            version: FullVersionOwned::new("eventfull_packets".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// The video track's definitions, numbers 1 and 2, and the sound's, 3, on clock 1.
pub fn defs() -> (PacketTrackDefs, PacketTrackDefs) {
    defs_on(1)
}

/// [defs] on clock `clock`.
pub fn defs_on(clock: u32) -> (PacketTrackDefs, PacketTrackDefs) {
    let spec = |number, keys_number, label: &str| PacketTrackSpec {
        number,
        keys_number,
        clock,
        key: ww_tape::track_key(ww_tape::api_root_id("eventfull_packets_tests"), &[ww_tape::Segment::Name(label)]),
        label: label.to_owned(),
        dimensions: Vec::new(),
    };
    (
        PacketTrackDefs::new(&spec(1, Some(2), "src.video")),
        PacketTrackDefs::new(&spec(3, None, "src.audio")),
    )
}

pub fn ids(defs: &PacketTrackDefs) -> TrackIds {
    TrackIds { packets: defs.packets_id(), keys: defs.keys_id() }
}

/// Chunks of `items` packets, a piece cut every `cut` chunks.
pub fn options(items: u32, cut: u64) -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = items;
    o.window = 0;
    o.cut.chunks = exact_units::Count::new(cut);
    o
}

/// The store of the project under `root`.
pub fn store(root: &Path) -> Arc<Store> {
    std::fs::create_dir_all(root).expect("the project's folder");
    Arc::new(Store::open(&root.join("project.wwp"), StoreOptions::deterministic()).expect("open the store"))
}

/// The clock of the packets' ticks, number 1 of a run.
pub fn media_clock() -> Clock {
    Clock::with_tick_resolution(MEDIA, ClockOrigin::MediaStart, Rate::new(Magnitude::pow10(9)), "media".into()).expect("a clock")
}

/// A run of `store` with the media clock.
pub fn begin(store: &Store, o: RunOptions) -> StoreWriter {
    let mut w = store.begin_run(&run_record(124), o).expect("begin");
    w.add_clock(&media_clock()).expect("clock");
    w
}

/// The writer that goes on with tracks `defs` of reopened run `w` after `recovered`: a track the run lost is added
/// again.
pub fn resumed(w: &mut StoreWriter, defs: &PacketTrackDefs, recovered: &Recovered) -> PacketWriter {
    // a reopened run numbers its clocks anew, and keeps those its tracks are on: the producer takes the media
    // clock's number, or adds the clock again where its tracks were all lost
    let clock = match w.clock_number(&media_clock()) {
        Some(n) => n,
        None => w.add_clock(&media_clock()).expect("the clock again"),
    };
    let (video, audio) = defs_on(clock);
    let defs = if defs.packets_id() == video.packets_id() { &video } else { &audio };
    let mut track = |def: &ww_tape::TrackDefOwned, id: eventfull_core::TrackId, options| match w.track_number(id) {
        Some(n) => w.events(n).expect("its handle"),
        None => w.add_events_track_with(def, options).expect("the track again"),
    };
    let packets = track(&defs.packets, defs.packets_id(), PACKETS);
    let keys = defs.keys.as_ref().map(|k| track(k, defs.keys_id().expect("a keys track"), KEYS));
    PacketWriter::resume(w.id(), packets, keys, recovered).expect("resume")
}

/// The longest a test waits for a writer before it fails.
pub const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(60);
