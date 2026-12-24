//! A stored 60000/1001 fps proxy lined up with a host's sensor by its media clock's map (TL-38, CORE-28): the map
//! fitted to the packets' arrival on the host, kept as a map track, routed by the store's clock graph.

use std::num::NonZeroUsize;

use eventfull_core::EventsDef;
use eventfull_packets::synth::{self, Stream};
use eventfull_packets::{KEYS, Keys, PACKETS, PacketWriter, TrackFile, find_frame};
use eventfull_picture::FrameIndex;
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, Store};
use eventfull_time::{At, Clock, ClockKey, ClockOrigin, MapFit, Rate, Ratio64, Rounding, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::common::{self, MEDIA};

const HOST: ClockKey = ClockKey(0x4057);
/// Host ticks where the camera's media clock starts.
const AT_NS: i64 = 4_000_000_000;
/// The capture's latency, from a frame's decode time to its packet's arrival on the host.
const LATENCY_NS: i64 = 2_500_000;
/// Arrivals jitter by up to this much past the latency.
const JITTER_NS: i64 = 300_000;
/// Pairs stay within this much of the fitted map.
const FIT_ERROR_NS: u64 = 400_000;
/// The frame the scene flashes in, 15 s into the proxy.
const FLASH: u64 = 899;
/// The photodiode lights this long after the flash frame starts showing.
const SENSOR_LAG_NS: i64 = 400_000;

/// Host ticks of media tick `t`: the camera's clock runs 80 ppm slow against the host's.
fn true_host(t: i64) -> i64 {
    AT_NS + t + t / 12_500
}

fn host_clock() -> Clock {
    Clock::with_tick_resolution(HOST, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

/// The photodiode's track: an instant where it lights, on the host clock (number 2).
fn photodiode() -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(3),
        key: ww_tape::track_key(ww_tape::api_root_id("eventfull_packets_tests"), &[ww_tape::Segment::Name("photodiode")]),
        clock: ww_tape::ClockNum::new(2),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "lit".into() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(3)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: "photodiode".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(EventsDef::INSTANTS),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// 1200 frames at 60000/1001 fps on a 60 kHz time base, two B-frames between references, an IDR picture a second.
fn proxy() -> Stream {
    Stream {
        rate: eventfull_ffmpeg::Ratio { num: 60_000, den: 1_001 },
        time_base: eventfull_ffmpeg::Ratio { num: 1, den: 60_000 },
        b_frames: 2,
        seed: 3,
        ..Stream::at_fps(1_200, 60, 60)
    }
}

/// A closed, current run: the proxy's packets as they came from the camera, the map from the media clock to the host's
/// fitted to their arrival, and the photodiode lighting at the flash frame.
fn recorded(store: &Store) -> eventfull_core::RunId {
    let (video, _) = common::defs();
    let mut w = common::begin(store, common::options(64, 4));
    w.add_clock(&host_clock()).expect("the host clock");
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = video.keys.as_ref().map(|k| w.add_events_track_with(k, KEYS).expect("the keys track"));
    let mut pw = PacketWriter::new(w.id(), packets, keys);
    let mut lit = w.add_events_track(&photodiode()).expect("the photodiode");
    let mut map = w.add_map_track(&common::media_clock(), HOST, false).expect("the map track");
    let mut fit = MapFit::new(FIT_ERROR_NS, Ratio64::ONE);
    let stream = proxy();
    let params = stream.params();
    let data = [0x5a_u8; 32];
    let mut x: u64 = 11;
    let mut flash_at = None;
    for p in stream.packets() {
        let packet = synth::packet_in(&params, &p, &data);
        pw.push(&packet).expect("a packet");
        let decode = packet.decode_at.expect("a decode tick").0;
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let jitter = i64::try_from(x >> 33).expect("small") % JITTER_NS;
        let arrived = true_host(decode) + LATENCY_NS + jitter;
        if let Some(s) = fit.push(Tick(decode), Tick(arrived)).expect("arrivals in decode order") {
            map.push(&s).expect("a segment");
        }
        if packet.frame.is_some_and(|f| f.0 == frame_start(FLASH)) {
            flash_at = packet.frame;
        }
    }
    let flash = flash_at.expect("the flash frame was written").0;
    let sensor = true_host(flash) + LATENCY_NS + SENSOR_LAG_NS;
    lit.push(Tick(sensor), Tick(sensor), 0, b"lit").expect("the flash");
    map.push(&fit.current().expect("fits").expect("pairs taken")).expect("the open segment");
    pw.finish().expect("finish");
    drop((pw, lit, map));
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    store.set_current(run).expect("current");
    run
}

/// Frame `k`'s start on the media clock: the nanoseconds of `k · 1001` units of 1/60000 s, rounded down.
fn frame_start(k: u64) -> i64 {
    i64::try_from(k * 1_001 * 1_000_000_000 / 60_000).expect("small")
}

#[test]
fn a_stored_59_94_fps_proxy_lines_up_with_a_host_sensor_by_its_fitted_map() {
    let root = tempfile::tempdir().expect("scratch");
    let store = common::store(root.path());
    let run = recorded(&store);
    let (video, _) = common::defs();
    let index = eventfull_packets::TapeFrames::open(std::sync::Arc::clone(&store), run, common::ids(&video)).expect("the index");
    assert_eq!(index.len(), 1_200);
    let graph = store.clock_graph().expect("the clock graph");
    let forth = graph.route(MEDIA, HOST).expect("media to host");
    let back = graph.route(HOST, MEDIA).expect("host to media, through the inverse");
    assert!(
        forth.used.len() == 1 && !forth.used.iter().any(|u| u.manual || u.backward),
        "the map track: {:?}",
        forth.used
    );
    // every frame lands on the host within the fit's bound and the jitter of the arrival it was fitted to
    let bound = i64::try_from(FIT_ERROR_NS).expect("small") + JITTER_NS + 2;
    for o in 0..index.len() {
        let f = index.frame(o).expect("a frame");
        assert_eq!(f.span.start().0, frame_start(o), "frame {o} on the 60 kHz time base, floored to 1 ns");
        let c = forth.convert(At::new(MEDIA, f.span.start()), Rounding::NearestEven).expect("mapped");
        let off = c.mapped.at.tick.0 - (true_host(f.span.start().0) + LATENCY_NS);
        assert!(off.abs() <= bound, "frame {o} {off} ns off its arrival line");
        assert!(c.mapped.error <= FIT_ERROR_NS + 1, "frame {o}: error bound {}", c.mapped.error);
    }
    // the photodiode's flash, taken back to the media clock, is in the flash frame
    let timeline = store.timeline().expect("timeline");
    let mut cursor = timeline.track(track_def_id(&photodiode())).expect("the photodiode").cursor(None).expect("a cursor");
    let batch = cursor.next_batch(NonZeroUsize::new(4).expect("not zero")).expect("read").expect("an item");
    let lit = batch.items.first().expect("the flash").start;
    let on_media = back.convert(At::new(HOST, Tick(lit)), Rounding::Floor).expect("mapped back").mapped.at.tick;
    assert_eq!(index.ordinal_at(on_media), Some(FLASH), "the sensor lit at media tick {}", on_media.0);
    // and the flash frame's packet is found from its id through the keys: a seek to it
    let keys = Keys::read(&store, run, video.keys_id().expect("a keys track")).expect("the keys");
    let mut file = TrackFile::open(&store, run, video.packets_id()).expect("the track");
    for o in [0, 1, 59, 60, 61, FLASH, 1_199] {
        let item = find_frame(&mut file, &keys, Tick(frame_start(o))).expect("read").expect("found");
        let held = file.item(item).expect("read").expect("an item");
        let packet = held.packet().expect("a packet");
        assert_eq!(packet.frame, Some(Tick(frame_start(o))), "frame {o} at item {item}");
    }
}
